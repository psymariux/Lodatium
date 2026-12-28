use std::{path::PathBuf, sync::Arc};

use lodatium_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
use lodatium_data::{dimension::Dimension, entity::EntityType, item::Item, item_stack::ItemStack};
use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
use lodatium_util::{GameMode, Hand, math::vector2::Vector2, math::vector3::Vector3};
use lodatium_world::{
    chunk::ChunkData, chunk_system::ChunkLoading, data::player_data::PlayerDataStorage,
};
use uuid::Uuid;

use crate::{
    data::VanillaData,
    entity::{
        Entity, EntityBase, player::simulated_player::SimulatedPlayer,
        projectile::ender_pearl::EnderPearlEntity, r#type::from_type,
    },
    item::{ItemBehaviour, items::ender_pearl::EnderPearlItem},
    server::Server,
    test_support::TestServer,
    world::World,
};

const PEARL_TICKET_LEVEL: i8 = ChunkLoading::FULL_CHUNK_LEVEL - 2;

fn server_with_nether() -> TestServer {
    TestServer::start(async |folder| {
        let basic = BasicConfiguration {
            default_level_name: folder.path().to_string_lossy().into_owned(),
            allow_end: false,
            allow_chat_reports: false,
            ..Default::default()
        };
        let mut advanced = AdvancedConfiguration::default();
        advanced.update_checker.enabled = false;
        advanced.networking.java.online_mode = false;
        advanced.networking.bedrock.enabled = false;
        advanced.networking.bedrock.authentication.enabled = false;
        Server::new(
            basic,
            advanced,
            TelemetryConfig::default(),
            VanillaData::default(),
            Vec::new(),
        )
        .await
    })
    .expect("test server")
}

async fn join(server: &Arc<Server>) -> Result<Arc<SimulatedPlayer>, String> {
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    server
        .spawn_simulated_player_with_persistence(
            &world,
            "Thrower",
            Vector3::new(0.5, 64.0, 0.5),
            GameMode::Survival,
            true,
        )
        .await
}

fn pearls(world: &World) -> Vec<Arc<dyn EntityBase>> {
    world
        .entities
        .load()
        .iter()
        .filter(|entity| entity.get_entity().entity_type == &EntityType::ENDER_PEARL)
        .cloned()
        .collect()
}

fn spawn_pearl(world: &Arc<World>, thrower: &Entity, pos: Vector3<f64>) -> Arc<dyn EntityBase> {
    let pearl = EnderPearlEntity::new_shot(
        Entity::new(world.clone(), pos, &EntityType::ENDER_PEARL),
        thrower,
    );
    pearl.thrown.entity.set_pos(pos);
    pearl.thrown.entity.velocity.store(Vector3::default());
    let pearl: Arc<dyn EntityBase> = Arc::new(pearl);
    assert!(world.spawn_entity(pearl.clone()));
    pearl
}

async fn chunk_record_ids(world: &World, pos: Vector2<i32>) -> Vec<String> {
    let chunk = world.level.get_entity_chunk(pos).await;
    let data = chunk
        .data
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    data.iter()
        .filter_map(|record| record.get_string("id").map(str::to_owned))
        .collect()
}

fn data_path(server: &Server) -> PathBuf {
    PathBuf::from(&server.basic_config.default_level_name).join("players/data")
}

fn saved_pearls(server: &Server, player: Uuid) -> Vec<NbtCompound> {
    let data = server
        .player_data_storage
        .load_data(&player)
        .expect("player data")
        .expect("saved player");
    data.get_list("ender_pearls")
        .unwrap_or_default()
        .iter()
        .filter_map(NbtTag::extract_compound)
        .cloned()
        .collect()
}

fn ticket_levels(world: &World, pos: Vector2<i32>) -> Vec<i8> {
    world
        .level
        .chunk_loading
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ticket
        .get(&pos)
        .cloned()
        .unwrap_or_default()
}

fn advance_world_age(world: &Arc<World>, ticks: i64) {
    world
        .level_time
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .world_age += ticks;
    world.update_active_chunks();
}

#[tokio::test]
async fn a_pearl_is_in_the_player_file_or_in_its_chunk_never_both()
-> Result<(), Box<dyn std::error::Error>> {
    let server = server_with_nether();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let thrower = join(&server).await?;
    let id = thrower.player().gameprofile.id;

    thrower
        .player()
        .inventory
        .set_held_item(ItemStack::new(1, &Item::ENDER_PEARL));
    EnderPearlItem.normal_use_with_hand(
        &Item::ENDER_PEARL,
        thrower.player(),
        0.0,
        -45.0,
        Hand::Right,
    );
    let pearl = pearls(&world).pop().ok_or("no pearl was thrown")?;
    let uuid = pearl.get_entity().entity_uuid;
    let chunk = pearl.get_entity().chunk_pos.load();

    world.save().await?;
    assert!(chunk_record_ids(&world, chunk).await.is_empty());

    thrower.disconnect().await?;
    assert!(pearls(&world).is_empty());
    let saved = saved_pearls(&server, id);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].get_uuid("UUID"), Some(uuid));
    assert_eq!(
        saved[0].get_string("ender_pearl_dimension"),
        Some("minecraft:overworld")
    );
    world.save().await?;
    assert!(chunk_record_ids(&world, chunk).await.is_empty());

    let thrower = join(&server).await?;
    let back = pearls(&world);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].get_entity().entity_uuid, uuid);
    assert_eq!(ticket_levels(&world, chunk), [PEARL_TICKET_LEVEL]);

    // Its chunk unloading hands the pearl over to the chunk.
    world
        .level
        .chunk_loading
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove_ticket(chunk, PEARL_TICKET_LEVEL);
    world.remove_entities_in_chunks([chunk]).await;
    assert_eq!(
        chunk_record_ids(&world, chunk).await,
        ["minecraft:ender_pearl"]
    );
    thrower.disconnect().await?;
    assert!(saved_pearls(&server, id).is_empty());
    Ok(())
}

#[tokio::test]
async fn a_vanilla_pearl_list_loads_into_its_dimension_and_saves_back()
-> Result<(), Box<dyn std::error::Error>> {
    let server = server_with_nether();
    let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let nether = server
        .get_loaded_world(&Dimension::THE_NETHER)
        .ok_or("no nether")?;
    let thrower = join(&server).await?;
    let id = thrower.player().gameprofile.id;
    thrower.disconnect().await?;

    let uuid = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
    let mut item = NbtCompound::new();
    item.put_string("id", "minecraft:ender_pearl".to_string());
    item.put_int("count", 1);
    let mut pearl = NbtCompound::new();
    pearl.put_string("id", "minecraft:ender_pearl".to_string());
    pearl.put_list("Pos", vec![1601.5.into(), 70.0.into(), (-8.5).into()]);
    pearl.put_list("Motion", vec![0.25.into(), 0.5.into(), (-0.125).into()]);
    pearl.put_list("Rotation", vec![NbtTag::Float(90.0), NbtTag::Float(-30.0)]);
    pearl.put_uuid("UUID", uuid);
    pearl.put_uuid("Owner", id);
    pearl.put_bool("LeftOwner", true);
    pearl.put_bool("HasBeenShot", true);
    pearl.put_compound("Item", item);
    pearl.put_string("ender_pearl_dimension", "minecraft:the_nether".to_string());

    let mut no_dimension = pearl.clone();
    no_dimension.child_tags.remove("ender_pearl_dimension");
    let mut unknown_dimension = pearl.clone();
    unknown_dimension.put_string("ender_pearl_dimension", "minecraft:nowhere".to_string());
    let mut unknown_type = pearl.clone();
    unknown_type.put_string("id", "minecraft:not_an_entity".to_string());

    let mut data = NbtCompound::new();
    data.put_int("XpLevel", 7);
    data.put_list(
        "ender_pearls",
        [no_dimension, unknown_dimension, unknown_type, pearl.clone()]
            .into_iter()
            .map(NbtTag::Compound)
            .collect(),
    );
    PlayerDataStorage::new(data_path(&server), true).save_player_data(&id, data)?;

    let thrower = join(&server).await?;
    assert_eq!(
        thrower
            .player()
            .experience_level
            .load(std::sync::atomic::Ordering::Relaxed),
        7
    );
    assert!(pearls(&overworld).is_empty());
    let loaded = pearls(&nether);
    assert_eq!(loaded.len(), 1);
    assert_eq!(
        ticket_levels(&nether, Vector2::new(100, -1)),
        [PEARL_TICKET_LEVEL]
    );

    thrower.disconnect().await?;
    let mut saved = saved_pearls(&server, id);
    assert_eq!(saved.len(), 1);
    // Every item stack is written with a `components` compound, empty here.
    if let Some(NbtTag::Compound(item)) = saved[0].child_tags.get_mut("Item") {
        item.child_tags.remove("components");
    }
    for (key, value) in &pearl.child_tags {
        assert_eq!(saved[0].get(key), Some(value), "{key}");
    }
    Ok(())
}

#[tokio::test]
async fn a_pearl_ticket_lasts_forty_ticks_once_its_chunk_is_loaded()
-> Result<(), Box<dyn std::error::Error>> {
    let server = server_with_nether();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let thrower = join(&server).await?;
    let pearl = spawn_pearl(
        &world,
        thrower.player().get_entity(),
        Vector3::new(1600.5, 100.0, 1600.5),
    );
    let chunk = Vector2::new(100, 100);

    pearl.tick(pearl.as_ref(), &server);
    assert_eq!(ticket_levels(&world, chunk), [PEARL_TICKET_LEVEL]);

    advance_world_age(&world, 1000);
    assert_eq!(ticket_levels(&world, chunk), [PEARL_TICKET_LEVEL]);
    let active = world
        .active_chunks
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(active.contains(&chunk));
    assert!(!active.contains(&Vector2::new(101, 100)));

    world
        .level
        .loaded_chunks
        .insert(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
    advance_world_age(&world, 39);
    assert_eq!(ticket_levels(&world, chunk), [PEARL_TICKET_LEVEL]);
    advance_world_age(&world, 1);
    assert!(ticket_levels(&world, chunk).is_empty());
    Ok(())
}

#[tokio::test]
async fn a_dead_thrower_takes_the_pearl_unless_the_game_rule_is_off()
-> Result<(), Box<dyn std::error::Error>> {
    let server = server_with_nether();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let thrower = join(&server).await?;
    let pos = Vector3::new(1600.5, 100.0, 1600.5);
    let set_rule = |value| {
        let mut info = (**world.level_info.load()).clone();
        info.game_rules.ender_pearls_vanish_on_death = value;
        world.level_info.store(Arc::new(info));
    };
    thrower.player().living_entity.health.store(0.0);

    set_rule(false);
    let kept = spawn_pearl(&world, thrower.player().get_entity(), pos);
    kept.tick(kept.as_ref(), &server);
    assert!(!kept.get_entity().is_removed());

    set_rule(true);
    kept.tick(kept.as_ref(), &server);
    assert!(kept.get_entity().is_removed());
    assert!(pearls(&world).is_empty());
    Ok(())
}

#[tokio::test]
async fn types_vanilla_never_saves_stay_out_of_the_chunk() -> Result<(), Box<dyn std::error::Error>>
{
    let server = server_with_nether();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let pos = Vector3::new(8.5, 64.0, 8.5);
    let spawn = |entity_type: &'static EntityType| {
        let entity = from_type(entity_type, pos, &world, Uuid::new_v4());
        assert!(world.add_entity_silent(entity.clone()));
        entity
    };
    let pig = spawn(&EntityType::PIG);
    let riding = spawn(&EntityType::FISHING_BOBBER);
    pig.get_entity().add_passenger(pig.clone(), riding);
    let bobber = spawn(&EntityType::FISHING_BOBBER);
    let cow = spawn(&EntityType::COW);
    bobber.get_entity().add_passenger(bobber.clone(), cow);
    spawn(&EntityType::LIGHTNING_BOLT);

    world.save().await?;
    let chunk = world.level.get_entity_chunk(Vector2::new(0, 0)).await;
    let records = chunk
        .data
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut ids: Vec<_> = records
        .iter()
        .filter_map(|record| record.get_string("id"))
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["minecraft:cow", "minecraft:pig"]);
    assert!(records.iter().all(|record| !record.has("Passengers")));
    Ok(())
}
