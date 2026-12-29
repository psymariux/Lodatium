use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use lodatium_core::{
    entity::{
        Entity, EntityBase, breath::MAX_AIR, decoration::armor_stand::ArmorStandEntity,
        experience_orb::ExperienceOrbEntity, player::Player, tnt::TNTEntity,
        vehicle::boat::BoatEntity,
    },
    server::Server,
    world::World,
};
use lodatium_data::{
    Block, BlockDirection,
    data_component_impl::EquipmentSlot,
    effect::StatusEffect,
    entity::{EntityStatus, EntityType},
    item::Item,
    item_stack::ItemStack,
    packet::CURRENT_MC_VERSION,
};
use lodatium_inventory::Inventory;
use lodatium_protocol::{
    RawPacket, ServerPacket,
    codec::var_int::VarInt,
    java::{
        client::play::{
            CEntityStatus, CSetContainerSlot, CSetEntityMetadata, CSetEquipment, CSetPassengers,
            CSpawnEntity, CSystemChatMessage, CUpdateMobEffect,
        },
        server::play::{ActionType, SChatCommand, SInteract, SUseItemOn},
    },
    packet::MultiVersionJavaPacket,
    ser::NetworkReadExt,
};
use lodatium_util::{
    GameMode, Hand, PermissionLvl,
    math::{position::BlockPos, vector3::Vector3},
};
use lodatium_world::world::BlockFlags;
use tokio::sync::mpsc;

use crate::bot::{HeadlessBot, MAX_POLL_TICKS};

const POLL_WAIT: Duration = Duration::from_millis(20);

struct BotClient {
    writer: lodatium_protocol::java::packet_encoder::TCPNetworkEncoder<
        tokio::io::BufWriter<lodatium_core::net::java::JavaWriteHalf>,
    >,
    rx: mpsc::UnboundedReceiver<Result<RawPacket, String>>,
    reader_task: tokio::task::JoinHandle<()>,
}

impl BotClient {
    fn from_bot(bot: HeadlessBot) -> Self {
        let mut reader = bot.reader;
        let (tx, rx) = mpsc::unbounded_channel();
        let reader_task = tokio::spawn(async move {
            loop {
                match reader.get_raw_packet().await {
                    Ok(pkt) => {
                        if tx.send(Ok(pkt)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err.to_string()));
                        break;
                    }
                }
            }
        });
        Self {
            writer: bot.writer,
            rx,
            reader_task,
        }
    }

    async fn send_packet<P: lodatium_protocol::ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        crate::bot::send_framed_packet(&mut self.writer, packet).await
    }
}

impl Drop for BotClient {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

async fn wait_for_packet<T, F>(
    server: &Arc<Server>,
    bot: &mut BotClient,
    label: &str,
    mut matcher: F,
) -> Result<T, String>
where
    F: FnMut(&RawPacket) -> Option<T>,
{
    for _ in 0..MAX_POLL_TICKS {
        server.tick();
        while let Ok(item) = bot.rx.try_recv() {
            let pkt = item.map_err(|e| format!("parity_gameplay ({label}): decode error: {e}"))?;
            if let Some(found) = matcher(&pkt) {
                return Ok(found);
            }
            if pkt.id
                == lodatium_data::packet::clientbound::play::DISCONNECT.to_id(CURRENT_MC_VERSION)
            {
                return Err(format!(
                    "parity_gameplay ({label}): server sent DISCONNECT: {:?}",
                    String::from_utf8_lossy(&pkt.payload)
                ));
            }
        }
        tokio::time::sleep(POLL_WAIT).await;
    }
    Err(format!("parity_gameplay: timed out waiting for {label}"))
}

fn drain_packets(bot: &mut BotClient) {
    while bot.rx.try_recv().is_ok() {}
}

fn parse_spawn_entity(pkt: &RawPacket) -> Option<(i32, i32)> {
    if pkt.id != CSpawnEntity::to_id(CURRENT_MC_VERSION) {
        return None;
    }
    let mut buf = pkt.payload.as_ref();
    let entity_id = buf.get_var_int().ok()?.0;
    buf.get_uuid().ok()?;
    let entity_type = buf.get_var_int().ok()?.0;
    Some((entity_id, entity_type))
}

fn parse_set_passengers(pkt: &RawPacket) -> Option<(i32, Vec<i32>)> {
    if pkt.id != CSetPassengers::to_id(CURRENT_MC_VERSION) {
        return None;
    }
    let mut buf = pkt.payload.as_ref();
    let vehicle_id = buf.get_var_int().ok()?.0;
    let count = buf.get_var_int().ok()?.0;
    if count < 0 {
        return None;
    }
    let mut passengers = Vec::with_capacity(count as usize);
    for _ in 0..count {
        passengers.push(buf.get_var_int().ok()?.0);
    }
    Some((vehicle_id, passengers))
}

fn parse_update_mob_effect(pkt: &RawPacket) -> Option<(i32, i32, i32)> {
    if pkt.id != CUpdateMobEffect::to_id(CURRENT_MC_VERSION) {
        return None;
    }
    let mut buf = pkt.payload.as_ref();
    let entity_id = buf.get_var_int().ok()?.0;
    let effect_id = buf.get_var_int().ok()?.0;
    let _amplifier = buf.get_var_int().ok()?.0;
    let duration = buf.get_var_int().ok()?.0;
    Some((entity_id, effect_id, duration))
}

fn parse_entity_metadata_id(pkt: &RawPacket) -> Option<i32> {
    if pkt.id != CSetEntityMetadata::to_id(CURRENT_MC_VERSION) {
        return None;
    }
    let mut buf = pkt.payload.as_ref();
    Some(buf.get_var_int().ok()?.0)
}

fn parse_entity_status(pkt: &RawPacket) -> Option<(i32, i8)> {
    if pkt.id != CEntityStatus::to_id(CURRENT_MC_VERSION) {
        return None;
    }
    let mut buf = pkt.payload.as_ref();
    let entity_id = buf.get_i32_be().ok()?;
    let status = buf.get_i8().ok()?;
    Some((entity_id, status))
}

fn parse_container_slot(pkt: &RawPacket) -> Option<(i32, i16)> {
    if pkt.id != CSetContainerSlot::to_id(CURRENT_MC_VERSION) {
        return None;
    }
    let mut buf = pkt.payload.as_ref();
    let window_id = buf.get_container_id(&CURRENT_MC_VERSION).ok()?.0;
    let _state_id = buf.get_var_int().ok()?;
    let slot = buf.get_i16_be().ok()?;
    Some((window_id, slot))
}

fn equipment_item(entity: &Arc<dyn EntityBase>, slot: &EquipmentSlot) -> ItemStack {
    entity.get_living_entity().map_or_else(
        || ItemStack::EMPTY.clone(),
        |living| {
            living
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(slot)
        },
    )
}

async fn interact_stand(bot: &mut BotClient, stand_id: i32) -> Result<(), String> {
    bot.send_packet(&SInteract {
        entity_id: VarInt(stand_id),
        r#type: VarInt(ActionType::InteractAt as i32),
        target_position: Some(Vector3::new(0.0, 1.2, 0.0)),
        hand: Some(VarInt(0)),
        sneaking: false,
    })
    .await
}

async fn run_armor_stand_test(
    server: &Arc<Server>,
    bot: &mut BotClient,
    player: &Arc<Player>,
    world: &Arc<World>,
    base: BlockPos,
    summary_lines: &mut Vec<String>,
) -> Result<(), String> {
    drain_packets(bot);
    player.gamemode.store(GameMode::Survival);

    let floor = base.add(0, -1, 2);
    world.set_block_state(
        &floor,
        Block::STONE.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    world.set_block_state(
        &floor.up(),
        Block::AIR.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    world.set_block_state(
        &floor.up().up(),
        Block::AIR.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    player
        .inventory()
        .set_stack_in_hand(Hand::Right, ItemStack::new(1, &Item::ARMOR_STAND));

    bot.send_packet(&SUseItemOn {
        hand: VarInt(0),
        position: floor,
        face: VarInt(i32::from(BlockDirection::Up.to_index())),
        cursor_pos: Vector3::new(0.5, 1.0, 0.5),
        inside_block: false,
        is_against_world_border: false,
        sequence: VarInt(1),
    })
    .await?;

    let stand_id = wait_for_packet(server, bot, "armor stand CSpawnEntity", |pkt| {
        let (id, entity_type) = parse_spawn_entity(pkt)?;
        (entity_type == i32::from(EntityType::ARMOR_STAND.id)).then_some(id)
    })
    .await?;

    let stand = world
        .get_entity_by_id(stand_id)
        .filter(|e| e.cast_any().is::<ArmorStandEntity>())
        .ok_or_else(|| format!("armor_stand: entity {stand_id} missing or wrong type"))?;

    // Dress the stand with a diamond chestplate via real Java SInteract (InteractAt).
    player
        .inventory()
        .set_stack_in_hand(Hand::Right, ItemStack::new(1, &Item::DIAMOND_CHESTPLATE));
    interact_stand(bot, stand_id).await?;

    let equipped_over_wire = wait_for_packet(server, bot, "armor stand CSetEquipment", |pkt| {
        if pkt.id != CSetEquipment::to_id(CURRENT_MC_VERSION) {
            return None;
        }
        let mut buf = pkt.payload.as_ref();
        let eq = CSetEquipment::read(&mut buf, &CURRENT_MC_VERSION).ok()?;
        if eq.entity_id.0 != stand_id {
            return None;
        }
        eq.equipment
            .iter()
            .find(|(slot, stack)| (*slot & 0x7F) == 4 && !stack.0.is_empty())
            .map(|_| true)
    })
    .await?;
    if !equipped_over_wire {
        return Err("armor_stand: missing chest equipment packet".into());
    }
    if equipment_item(&stand, &EquipmentSlot::CHEST).item.id != Item::DIAMOND_CHESTPLATE.id {
        return Err("armor_stand: chestplate not stored on stand".into());
    }
    if !player.inventory().get_stack_in_hand(Hand::Right).is_empty() {
        return Err("armor_stand: player hand was not cleared after dressing".into());
    }

    // Undress the stand with an empty hand.
    interact_stand(bot, stand_id).await?;

    for _ in 0..MAX_POLL_TICKS {
        server.tick();
        if player.inventory().get_stack_in_hand(Hand::Right).item.id == Item::DIAMOND_CHESTPLATE.id
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    if player.inventory().get_stack_in_hand(Hand::Right).item.id != Item::DIAMOND_CHESTPLATE.id {
        return Err("armor_stand: chestplate was not returned on empty-hand interact".into());
    }
    if !equipment_item(&stand, &EquipmentSlot::CHEST).is_empty() {
        return Err("armor_stand: stand still holds chestplate after undress".into());
    }

    player
        .inventory()
        .set_stack_in_hand(Hand::Right, ItemStack::EMPTY.clone());
    stand.get_entity().remove();
    summary_lines.push("[PASS] bot:armor_stand_place_dress_and_undress".to_string());
    Ok(())
}

async fn run_turtle_helmet_test(
    server: &Arc<Server>,
    bot: &mut BotClient,
    player: &Arc<Player>,
    world: &Arc<World>,
    summary_lines: &mut Vec<String>,
) -> Result<(), String> {
    drain_packets(bot);
    player.gamemode.store(GameMode::Survival);
    player.remove_effect(&StatusEffect::WATER_BREATHING);
    let eye_pos = BlockPos::floored_v(player.get_entity().get_eye_pos());
    world.set_block_state(
        &eye_pos,
        Block::AIR.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    player.breath_manager.reset(player);

    let head_slot = player
        .inventory()
        .equipment_slot_index(&EquipmentSlot::HEAD)
        .ok_or("turtle_helmet: missing head slot")?;
    player
        .inventory()
        .set_stack(head_slot, ItemStack::new(1, &Item::TURTLE_HELMET));

    let duration = wait_for_packet(server, bot, "turtle helmet CUpdateMobEffect", |pkt| {
        let (entity_id, effect_id, duration) = parse_update_mob_effect(pkt)?;
        (entity_id == player.entity_id()
            && effect_id == i32::from(StatusEffect::WATER_BREATHING.id))
        .then_some(duration)
    })
    .await?;
    if duration != 200 {
        return Err(format!(
            "turtle_helmet: expected Water Breathing duration 200, got {duration}"
        ));
    }

    // Submerge eyes: effect stops refreshing, bubbles (air_supply) stay full at MAX_AIR.
    world.set_block_state(
        &eye_pos,
        Block::WATER.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    for _ in 0..15 {
        server.tick();
    }
    let submerged_duration = player
        .get_effect(&StatusEffect::WATER_BREATHING)
        .ok_or("turtle_helmet: lost Water Breathing immediately after submerging")?
        .duration;
    if submerged_duration >= 200 {
        return Err(format!(
            "turtle_helmet: duration kept refreshing underwater ({submerged_duration})"
        ));
    }
    let air_with_effect = player.breath_manager.air_supply.load(Ordering::Relaxed);
    if air_with_effect != MAX_AIR {
        return Err(format!(
            "turtle_helmet: bubbles dropped while Water Breathing active ({air_with_effect} != {MAX_AIR})"
        ));
    }

    // Remove effect underwater: air depletes and server sends entity metadata for air supply.
    drain_packets(bot);
    player.remove_effect(&StatusEffect::WATER_BREATHING);
    let saw_air_meta = wait_for_packet(server, bot, "air supply CSetEntityMetadata", |pkt| {
        let id = parse_entity_metadata_id(pkt)?;
        (id == player.entity_id()
            && player.breath_manager.air_supply.load(Ordering::Relaxed) < MAX_AIR)
            .then_some(true)
    })
    .await?;
    if !saw_air_meta {
        return Err("turtle_helmet: missing air metadata update".into());
    }

    world.set_block_state(
        &eye_pos,
        Block::AIR.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    player
        .inventory()
        .set_stack(head_slot, ItemStack::EMPTY.clone());
    player.breath_manager.reset(player);
    summary_lines.push("[PASS] bot:turtle_helmet_water_breathing_and_bubbles".to_string());
    Ok(())
}

async fn run_boat_pickup_test(
    server: &Arc<Server>,
    bot: &mut BotClient,
    world: &Arc<World>,
    base: BlockPos,
    summary_lines: &mut Vec<String>,
) -> Result<(), String> {
    drain_packets(bot);
    let center = base.add(3, 0, 0);
    for dx in -1..=2 {
        for dz in -1..=1 {
            let floor = center.add(dx, -1, dz);
            world.set_block_state(
                &floor,
                Block::STONE.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
            world.set_block_state(
                &floor.up(),
                Block::AIR.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
            world.set_block_state(
                &floor.up().up(),
                Block::AIR.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
        }
    }

    let boat_pos = Vector3::new(
        f64::from(center.0.x) + 0.5,
        f64::from(center.0.y),
        f64::from(center.0.z) + 0.5,
    );
    let boat = Arc::new(BoatEntity::new(Entity::new(
        world.clone(),
        boat_pos,
        &EntityType::OAK_BOAT,
    )));
    let pig = lodatium_core::entity::r#type::from_type(
        &EntityType::PIG,
        boat_pos.add_raw(0.9, 0.0, 0.0),
        world,
        uuid::Uuid::new_v4(),
    );
    if let Some(mob) = pig.get_mob() {
        mob.get_mob_entity().set_no_ai(true);
    }
    let boat_id = boat.get_entity().entity_id;
    let pig_id = pig.get_entity().entity_id;
    if !world.spawn_entity(boat.clone()) || !world.spawn_entity(pig.clone()) {
        return Err("boat_pickup: failed to spawn boat or pig".into());
    }

    let boarded = wait_for_packet(server, bot, "boat CSetPassengers", |pkt| {
        let (vehicle_id, passengers) = parse_set_passengers(pkt)?;
        (vehicle_id == boat_id && passengers.contains(&pig_id)).then_some(true)
    })
    .await?;
    if !boarded || !boat.get_entity().has_passenger(pig_id) {
        return Err("boat_pickup: pig did not board boat over wire".into());
    }

    pig.get_entity().remove();
    boat.get_entity().remove();
    summary_lines.push("[PASS] bot:boat_picks_up_pig_over_wire".to_string());
    Ok(())
}

fn swap_invulnerable(player: &Player, value: bool) -> bool {
    let mut abilities = player
        .abilities
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::mem::replace(&mut abilities.invulnerable, value)
}

async fn run_tnt_xp_test(
    server: &Arc<Server>,
    bot: &mut BotClient,
    player: &Arc<Player>,
    world: &Arc<World>,
    base: BlockPos,
    summary_lines: &mut Vec<String>,
) -> Result<(), String> {
    drain_packets(bot);
    player.gamemode.store(GameMode::Survival);

    let tnt_pos = base.add(1, 0, 2);
    let ore_pos = base.add(2, 0, 2);
    for dx in 0..=3 {
        for dz in 1..=3 {
            world.set_block_state(
                &base.add(dx, -1, dz),
                Block::STONE.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
            world.set_block_state(
                &base.add(dx, 0, dz),
                Block::AIR.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
        }
    }
    world.set_block_state(
        &tnt_pos,
        Block::TNT.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    world.set_block_state(
        &ore_pos,
        Block::DIAMOND_ORE.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );
    player
        .inventory()
        .set_stack_in_hand(Hand::Right, ItemStack::new(1, &Item::FLINT_AND_STEEL));

    bot.send_packet(&SUseItemOn {
        hand: VarInt(0),
        position: tnt_pos,
        face: VarInt(i32::from(BlockDirection::Up.to_index())),
        cursor_pos: Vector3::new(0.5, 1.0, 0.5),
        inside_block: false,
        is_against_world_border: false,
        sequence: VarInt(2),
    })
    .await?;

    let tnt_id = wait_for_packet(server, bot, "primed TNT CSpawnEntity", |pkt| {
        let (id, entity_type) = parse_spawn_entity(pkt)?;
        (entity_type == i32::from(EntityType::TNT.id)).then_some(id)
    })
    .await?;
    let tnt_arc = world
        .get_entity_by_id(tnt_id)
        .ok_or("tnt_xp: primed TNT entity missing")?;
    let tnt = tnt_arc
        .cast_any()
        .downcast_ref::<TNTEntity>()
        .ok_or("tnt_xp: entity is not TNTEntity")?;
    if tnt.owner.uuid() != Some(player.gameprofile.id) {
        return Err("tnt_xp: primed TNT missing player owner UUID".into());
    }

    if let Some(java) = player.client.java() {
        java.reset_flying_ticks();
    }
    let was_invulnerable = swap_invulnerable(player, true);
    let orb_wait = wait_for_packet(server, bot, "experience orb CSpawnEntity", |pkt| {
        let (id, entity_type) = parse_spawn_entity(pkt)?;
        (entity_type == i32::from(EntityType::EXPERIENCE_ORB.id)).then_some(id)
    })
    .await;
    swap_invulnerable(player, was_invulnerable);
    let orb_id = orb_wait?;
    if world.get_block(&ore_pos) != &Block::AIR {
        return Err("tnt_xp: diamond ore was not destroyed by TNT".into());
    }
    let has_orb = world
        .entities
        .load()
        .iter()
        .any(|e| e.cast_any().is::<ExperienceOrbEntity>());
    if !has_orb {
        return Err(format!(
            "tnt_xp: experience orb {orb_id} not present in world"
        ));
    }

    for entity in world.entities.load().iter() {
        if entity.cast_any().is::<ExperienceOrbEntity>() {
            entity.get_entity().remove();
        }
    }
    player
        .inventory()
        .set_stack_in_hand(Hand::Right, ItemStack::EMPTY.clone());
    summary_lines.push("[PASS] bot:tnt_flint_and_steel_drops_diamond_ore_xp".to_string());
    Ok(())
}

async fn run_commands_test(
    server: &Arc<Server>,
    bot: &mut BotClient,
    player: &Arc<Player>,
    summary_lines: &mut Vec<String>,
) -> Result<(), String> {
    drain_packets(bot);
    player.permission_lvl.store(PermissionLvl::Four);
    for slot in 0..9 {
        player.inventory().set_stack(slot, ItemStack::EMPTY.clone());
    }

    bot.send_packet(&SChatCommand {
        command: "give @s minecraft:diamond 5",
    })
    .await?;
    let system_chat_id = CSystemChatMessage::to_id(CURRENT_MC_VERSION);
    wait_for_packet(server, bot, "give feedback", |pkt| {
        (pkt.id == system_chat_id
            && player.inventory().get_stack(0).item.id == Item::DIAMOND.id
            && player.inventory().get_stack(0).item_count == 5)
            .then_some(())
    })
    .await?;

    bot.send_packet(&SChatCommand {
        command: "execute if items entity @s hotbar.* minecraft:diamond",
    })
    .await?;
    wait_for_packet(server, bot, "execute if items feedback", |pkt| {
        (pkt.id == system_chat_id).then_some(())
    })
    .await?;

    bot.send_packet(&SChatCommand {
        command: "execute if slots entity @s hotbar.*",
    })
    .await?;
    wait_for_packet(server, bot, "execute if slots feedback", |pkt| {
        (pkt.id == system_chat_id).then_some(())
    })
    .await?;

    drain_packets(bot);
    bot.send_packet(&SChatCommand {
        command: "item replace entity @s hotbar.8 from entity @s hotbar.0",
    })
    .await?;
    let mut saw_raw_slot_8 = false;
    let saw_mapped_slot_44 =
        wait_for_packet(server, bot, "item replace CSetContainerSlot 44", |pkt| {
            let (window_id, slot) = parse_container_slot(pkt)?;
            if window_id == 0 && slot == 8 {
                saw_raw_slot_8 = true;
            }
            (window_id == 0 && slot == 44).then_some(true)
        })
        .await?;
    if !saw_mapped_slot_44 || saw_raw_slot_8 {
        return Err(format!(
            "commands: expected window 0 slot 44 without raw slot 8 (saw_8={saw_raw_slot_8})"
        ));
    }
    if player.inventory().get_stack(8).item.id != Item::DIAMOND.id
        || player.inventory().get_stack(8).item_count != 5
    {
        return Err("commands: hotbar.8 did not receive 5 diamonds".into());
    }

    drain_packets(bot);
    bot.send_packet(&SChatCommand {
        command: "gamerule reduced_debug_info true",
    })
    .await?;
    let reduced = wait_for_packet(server, bot, "reduced_debug_info true status", |pkt| {
        let (entity_id, status) = parse_entity_status(pkt)?;
        (entity_id == player.entity_id() && status == EntityStatus::ReducedDebugInfo as i8)
            .then_some(true)
    })
    .await?;
    if !reduced {
        return Err("commands: missing ReducedDebugInfo entity status".into());
    }

    bot.send_packet(&SChatCommand {
        command: "gamerule reduced_debug_info false",
    })
    .await?;
    let full = wait_for_packet(server, bot, "reduced_debug_info false status", |pkt| {
        let (entity_id, status) = parse_entity_status(pkt)?;
        (entity_id == player.entity_id() && status == EntityStatus::FullDebugInfo as i8)
            .then_some(true)
    })
    .await?;
    if !full {
        return Err("commands: missing FullDebugInfo entity status".into());
    }

    summary_lines.push("[PASS] bot:commands_item_replace_execute_and_gamerule".to_string());
    Ok(())
}

pub async fn run_parity_gameplay_tests(
    server: &Arc<Server>,
    bot: HeadlessBot,
    summary_lines: &mut Vec<String>,
) -> Result<(), String> {
    let player = server
        .get_player_by_name(&bot.name)
        .ok_or("Missing parity gameplay test player")?;
    player.permission_lvl.store(PermissionLvl::Four);
    let world = player.world();
    let base = BlockPos::floored_v(player.position());
    let chunk = base.chunk_position();
    for dx in -1..=1 {
        for dz in -1..=1 {
            world
                .level
                .get_or_fetch_chunk(chunk.add_raw(dx, dz), |_| ())
                .await;
        }
    }
    world.set_block_state(
        &base.down(),
        Block::STONE.default_state.id,
        BlockFlags::NOTIFY_ALL,
    );

    let mut client = BotClient::from_bot(bot);
    run_armor_stand_test(server, &mut client, &player, &world, base, summary_lines).await?;
    run_turtle_helmet_test(server, &mut client, &player, &world, summary_lines).await?;
    run_boat_pickup_test(server, &mut client, &world, base, summary_lines).await?;
    run_tnt_xp_test(server, &mut client, &player, &world, base, summary_lines).await?;
    run_commands_test(server, &mut client, &player, summary_lines).await?;

    Ok(())
}
