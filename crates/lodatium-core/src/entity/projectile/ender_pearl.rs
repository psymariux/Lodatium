use crate::block::blocks::bubble_column;
use crate::entity::mob::spawn::{EntitySpawnReason, finalize_spawn};
use crate::entity::player::Player;
use crate::entity::projectile::owner::ProjectileOwner;
use crate::plugin::api::events::player::player_teleport::TeleportCause;
use lodatium_util::math::position::BlockPos;

use crate::entity::projectile::ProjectileHit;
use crate::entity::projectile::{read_item_nbt, write_item_nbt};
use crate::world::World;
use crate::{
    entity::{
        Entity, EntityBase, EntityType, RemovalReason, Teleported, mob::endermite::EndermiteEntity,
        player_changing_world, projectile::ThrownItemEntity,
    },
    server::Server,
};
use lodatium_data::damage::DamageType;
use lodatium_data::entity::{EntityPose, EntityStatus};
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::particle::Particle;
use lodatium_data::sound::{Sound, SoundCategory};
use lodatium_nbt::compound::NbtCompound;
use lodatium_protocol::bedrock::server::actor_event::ActorEventID;
use lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use lodatium_util::math::vector3::Vector3;
use std::sync::Arc;
use std::sync::RwLock;
use std::sync::atomic::{AtomicI64, Ordering};

const GRAVITY: f64 = 0.03;
const PARTICLE_COUNT: i32 = 32;
const ENDERMITE_SPAWN_CHANCE: f32 = 0.05;

pub struct EnderPearlEntity {
    pub thrown: ThrownItemEntity,
    item_stack: RwLock<ItemStack>,
    /// Ticks until the thrower's chunk ticket is renewed.
    ticket_timer: AtomicI64,
}

impl EnderPearlEntity {
    pub fn new(entity: Entity) -> Self {
        entity.set_velocity(Vector3::new(0.0, 0.1, 0.0));

        let thrown = ThrownItemEntity {
            entity,
            owner: ProjectileOwner::none(),
            gravity: GRAVITY,
        };

        Self {
            thrown,
            item_stack: RwLock::new(ItemStack::new(1, &Item::ENDER_PEARL)),
            ticket_timer: AtomicI64::new(0),
        }
    }

    pub fn new_shot(entity: Entity, shooter: &Entity) -> Self {
        let thrown = ThrownItemEntity::new(entity, shooter, GRAVITY);
        thrown.entity.set_velocity(Vector3::new(0.0, 0.1, 0.0));
        Self {
            thrown,
            item_stack: RwLock::new(ItemStack::new(1, &Item::ENDER_PEARL)),
            ticket_timer: AtomicI64::new(0),
        }
    }

    /// The online player who keeps this pearl in their data.
    pub(crate) fn holder(&self) -> Option<Arc<Player>> {
        let entity = self.get_entity();
        self.thrown
            .owner
            .get_player(&entity.world.load())
            .filter(|player| {
                player.client.should_persist_player_data()
                    && player.holds_ender_pearl(entity.entity_uuid)
            })
    }

    /// Vanilla `ServerPlayer.registerAndUpdateEnderPearlTicket`.
    fn register_and_update_ticket(&self, owner: &Player) {
        let entity = self.get_entity();
        owner.register_ender_pearl(entity.entity_uuid);
        entity
            .world
            .load()
            .place_ender_pearl_ticket(entity.chunk_pos.load());
        self.ticket_timer
            .store(World::ENDER_PEARL_TICKET_TIMEOUT - 1, Ordering::Relaxed);
    }
}

fn vanishes_with(owner: &Player) -> bool {
    owner.living_entity.health.load() <= 0.0
        && !owner.won_game.load(Ordering::Relaxed)
        && owner
            .world()
            .level_info
            .load()
            .game_rules
            .ender_pearls_vanish_on_death
}

impl EntityBase for EnderPearlEntity {
    fn clear_motion_on_chunk_load(&self) {}

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_item_nbt(nbt, "Item", &stack);
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        *self
            .item_stack
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            read_item_nbt(nbt, "Item", &Item::ENDER_PEARL).copy_with_count(1);
        self.init_data_tracker();
    }

    /// Pearls take the regular entity push, not the projectile one.
    fn on_above_bubble_column(&self, drag_down: bool, pos: &BlockPos) {
        let entity = self.get_entity();
        bubble_column::push_entity(entity, drag_down, true);
        bubble_column::send_bubble_column_particles(&entity.world.load(), pos);
    }

    fn on_inside_bubble_column(&self, drag_down: bool) {
        bubble_column::push_entity(self.get_entity(), drag_down, false);
    }

    fn init_data_tracker(&self) {
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.get_entity().set_synced_data(
            lodatium_data::tracked_data::ender_pearl::ITEM_STACK,
            ItemStackSerializer::from(stack.clone()),
        );
    }

    fn get_projectile_owner(&self) -> Option<&ProjectileOwner> {
        Some(&self.thrown.owner)
    }

    fn tick(&self, caller: &dyn EntityBase, server: &Server) {
        let entity = self.get_entity();
        let previous_chunk = entity.chunk_pos.load();
        // A dead thrower still counts.
        let owner = self.thrown.owner.get_player(&entity.world.load());
        if owner.as_deref().is_some_and(vanishes_with) {
            entity.remove();
        } else {
            self.thrown.process_tick(caller, server);
        }

        if !entity.is_removed()
            && let Some(owner) = owner
            && (self.ticket_timer.fetch_sub(1, Ordering::Relaxed) <= 1
                || previous_chunk != entity.chunk_pos.load())
        {
            self.register_and_update_ticket(&owner);
        }
    }

    fn on_remove(&self, reason: RemovalReason) {
        // A pearl leaving with its thrower stays theirs, and a copy in another world keeps the UUID.
        if matches!(
            reason,
            RemovalReason::UnloadedWithPlayer | RemovalReason::ChangedDimension
        ) {
            return;
        }
        let entity = self.get_entity();
        if let Some(owner) = self.thrown.owner.get_player(&entity.world.load()) {
            owner.deregister_ender_pearl(entity.entity_uuid);
        }
    }

    fn get_entity(&self) -> &Entity {
        self.thrown.get_entity()
    }

    fn get_living_entity(&self) -> Option<&crate::entity::living::LivingEntity> {
        None
    }
    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }

    fn on_hit(&self, hit: ProjectileHit) {
        let entity = self.get_entity();
        let world = entity.world.load();

        let attacker = self.get_owner_entity();

        // Spawn portal particles at hit position
        let hit_pos = hit.hit_pos();
        for _ in 0..PARTICLE_COUNT {
            let offset = Vector3::new(
                rand::random::<f32>() as f64 - 0.5,
                rand::random::<f32>() as f64 * 2.0,
                rand::random::<f32>() as f64 - 0.5,
            );
            let speed = Vector3::new(
                rand::random::<f64>() - 0.5,
                0.0,
                rand::random::<f64>() - 0.5,
            );

            world.spawn_particle(
                hit_pos.add(&offset),
                Vector3::new(speed.x as f32, speed.y as f32, speed.z as f32),
                1.0,
                1,
                Particle::Portal,
            );
        }

        let teleport_pos = entity.last_pos.load();

        // Like vanilla, a zero hit from the pearl, credited to its thrower if any.
        if let ProjectileHit::Entity {
            entity: hit_entity,
            hit_pos,
            ..
        } = &hit
        {
            hit_entity.damage_with_context(
                &**hit_entity,
                0.0,
                DamageType::THROWN,
                Some(*hit_pos),
                Some(self),
                attacker.as_deref(),
            );
        }

        if let Some(owner) = attacker
            && owner.get_entity().is_alive()
            && owner.get_living_entity().is_none_or(|living| {
                living.health.load() > 0.0 && owner.get_entity().pose.load() != EntityPose::Sleeping
            })
        {
            let is_player = owner.get_player().is_some();
            if is_player {
                let should_spawn_endermite = rand::random::<f32>() < ENDERMITE_SPAWN_CHANCE;
                if world.should_spawn_monsters() && should_spawn_endermite {
                    let entity = Entity::new(
                        world.clone(),
                        owner.get_entity().pos.load(),
                        &EntityType::ENDERMITE,
                    );
                    entity.set_rotation(
                        owner.get_entity().yaw.load(),
                        owner.get_entity().pitch.load(),
                    );
                    let endermite = EndermiteEntity::new(entity);
                    finalize_spawn(
                        &(endermite.clone() as std::sync::Arc<dyn EntityBase>),
                        &world,
                        EntitySpawnReason::Triggered,
                        None,
                    );
                    world.spawn_entity(endermite);
                }
                // Vanilla: a pearl still on portal cooldown passes it on to the thrower.
                if entity.portal_cooldown.load(Ordering::Relaxed) > 0 {
                    let owner_entity = owner.get_entity();
                    owner_entity
                        .portal_cooldown
                        .store(owner_entity.default_portal_cooldown(), Ordering::Relaxed);
                }
            }

            teleport_owner(&owner, &world, teleport_pos);

            world.play_sound(
                Sound::EntityPlayerTeleport,
                SoundCategory::Players,
                &teleport_pos,
            );
        }

        world.send_entity_status(entity, EntityStatus::Death, ActorEventID::Death);
    }
}

/// Teleports the pearl's owner and applies vanilla's effects if that succeeded.
fn teleport_owner(owner: &Arc<dyn EntityBase>, world: &Arc<World>, teleport_pos: Vector3<f64>) {
    // A player moves to another world in a task, so the effects wait for it.
    if let Some(player) = player_changing_world(owner.as_ref(), world) {
        let destination = world.clone();
        player.clone().spawn_task(async move {
            if player
                .teleport_world_with_cause(
                    destination,
                    teleport_pos,
                    None,
                    None,
                    TeleportCause::EnderPearl,
                )
                .await
            {
                after_owner_teleport(player.as_ref());
            }
        });
    } else if owner.get_player().is_some() {
        // Vanilla `Relative.ROTATION` with no turn: the player keeps looking where it looks.
        if owner
            .teleport_with_cause(
                teleport_pos,
                None,
                None,
                world.clone(),
                TeleportCause::EnderPearl,
            )
            .is_some()
        {
            after_owner_teleport(owner.as_ref());
        }
    } else if let Some(teleport_pos) = owner.get_entity().fire_teleport_event(teleport_pos) {
        // Vanilla teleports it with its own rotation and no velocity. A non-player
        // changing world is replaced by a copy there, which gets the effects.
        let entity = owner.get_entity();
        entity.velocity.store(Vector3::default());
        match entity.teleport_and_return(
            teleport_pos,
            Some(entity.yaw.load()),
            Some(entity.pitch.load()),
            world,
            TeleportCause::EnderPearl,
        ) {
            Some(Teleported::WithinWorld) => after_owner_teleport(owner.as_ref()),
            Some(Teleported::ToWorld(owner_after)) => after_owner_teleport(owner_after.as_ref()),
            None => {}
        }
    }
}

/// Vanilla `ThrownEnderpearl.onHit`, applied only when `teleport` returned the owner.
/// The owner was teleported on its own, not as a passenger, so it leaves its vehicle
/// (vanilla `stopRiding` / `removeVehicle`).
fn after_owner_teleport(owner: &dyn EntityBase) {
    let entity = owner.get_entity();
    if let Some(vehicle) = entity.get_vehicle() {
        vehicle
            .get_entity()
            .remove_passenger_before_teleport(entity.entity_id);
    }
    owner.get_entity().fall_distance.store(0.0);
    if let Some(living) = owner.get_living_entity() {
        living.reset_current_impulse_context();
    }
    if owner.get_player().is_some() {
        owner.damage(owner, 5.0, DamageType::ENDER_PEARL);
    }
}
