use crossbeam::atomic::AtomicCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use crate::entity::living::is_allowed_by_team_rules;
use crate::entity::player::Player;
use crate::entity::vehicle::boat::BoatEntity;
use crate::entity::vehicle::minecart::AbstractMinecart;
use crate::entity::{Entity, EntityBase};
use crate::plugin::api::events::vehicle::{
    vehicle_block_collision::VehicleBlockCollisionEvent, vehicle_collision::VehicleCollisionEvent,
    vehicle_create::VehicleCreateEvent, vehicle_entity_collision::VehicleEntityCollisionEvent,
    vehicle_move::VehicleMoveEvent,
};
use crate::world::World;
use crate::world::game_event::GameEventContext;
use crate::world::scoreboard::Team;
use lodatium_data::entity::EntityPose;
use lodatium_data::game_event::GameEvent;
use lodatium_data::tracked_data;
use lodatium_protocol::codec::var_int::VarInt;
use lodatium_util::math::vector3::Vector3;

/// Below this, the part of a move a block took away is rounding.
const COLLISION_EPSILON: f64 = 1.0e-7;

/// Marks a vehicle read back from storage or moved between worlds, so it is not created again.
pub fn mark_existing(entity: &dyn EntityBase) {
    let entity = entity.cast_any();
    let vehicle = entity
        .downcast_ref::<BoatEntity>()
        .map(|boat| &boat.vehicle)
        .or_else(|| {
            entity
                .downcast_ref::<AbstractMinecart>()
                .map(|minecart| &minecart.vehicle)
        });
    if let Some(vehicle) = vehicle {
        vehicle.created.store(true, Ordering::Relaxed);
    }
}

/// Vanilla `EntitySelector.pushableBy`.
pub(super) fn pushable_by(own_id: i32, own_team: Option<&Team>, other: &dyn EntityBase) -> bool {
    other.get_entity().entity_id != own_id
        && !other.is_spectator()
        && other.is_pushable()
        && is_allowed_by_team_rules(own_team, other.get_team().as_ref())
}

/// Vanilla `Entity.startRiding` (and `Mob.startRiding`) for what a vehicle picks up, `true`
/// when it boarded.
#[expect(
    clippy::needless_pass_by_value,
    reason = "callers pass the owned Arc from their entity query"
)]
pub(super) fn start_riding(entity: &Entity, world: &World, passenger: Arc<dyn EntityBase>) -> bool {
    let rider = passenger.get_entity();
    if rider.is_sneaking() || rider.riding_cooldown.load(Ordering::Relaxed) > 0 {
        return false;
    }
    // Vanilla refuses a mount that would make a riding loop.
    if entity.rides_through(rider.entity_id) {
        return false;
    }
    let Some(vehicle) = world.get_entity_by_id(entity.entity_id) else {
        return false;
    };
    // Plugins may cancel the mount, so the rest only follows a boarding.
    if !entity.add_passenger(vehicle, passenger.clone()) {
        return false;
    }
    rider.set_pose(EntityPose::Standing);
    world.emit_game_event_with_context(
        GameEvent::EntityMount.name(),
        entity.pos.load(),
        &GameEventContext::new(Some(passenger.as_ref()), None),
    );
    if passenger.get_mob().is_some() {
        rider.drop_leash();
    }
    true
}

pub struct VehicleEntity {
    pub entity: Entity,
    pub hurt_time: AtomicI32,
    pub hurt_dir: AtomicI32,
    pub damage: AtomicCell<f32>,
    /// Set once the vehicle counts as created, see [`Self::create`].
    created: AtomicBool,
}

impl VehicleEntity {
    pub const fn new(entity: Entity) -> Self {
        Self {
            entity,
            hurt_time: AtomicI32::new(0),
            hurt_dir: AtomicI32::new(1),
            damage: AtomicCell::new(0.0),
            created: AtomicBool::new(false),
        }
    }

    /// Vanilla `AbstractMinecart`/`AbstractBoat.tick` start: wobble fades, plugins see the tick.
    pub fn tick(&self) {
        let hurt_time = self.get_hurt_time();
        if hurt_time > 0 {
            self.set_hurt_time(hurt_time - 1);
        }
        let damage = self.get_damage();
        if damage > 0.0 {
            self.set_damage(damage - 1.0);
        }

        let update_event =
            crate::plugin::api::events::vehicle::vehicle_update::VehicleUpdateEvent::new(
                self.entity.entity_id,
            );
        if let Some(server) = self.entity.world.load().server.upgrade() {
            server.plugin_manager.fire_blocking(&server, update_event);
        }
    }

    /// Fires `VehicleCreateEvent`, once, for a vehicle that did not exist before.
    pub fn create(&self) {
        if self.created.swap(true, Ordering::Relaxed) {
            return;
        }
        let entity_id = self.entity.entity_id;
        let world = self.entity.world.load();
        if world.cancelled_by_plugin(|| VehicleCreateEvent::new(entity_id)) {
            // The world refuses to add an entity that is already removed.
            self.entity.removed.store(true, Ordering::Release);
        }
    }

    /// Fires `VehicleMoveEvent` when the vehicle left `from`. A cancel puts it back and stops it.
    pub fn report_move(&self, from: Vector3<f64>) {
        let to = self.entity.pos.load();
        if to == from {
            return;
        }
        let entity_id = self.entity.entity_id;
        let Some(event) = self
            .entity
            .world
            .load()
            .plugin_event(|| VehicleMoveEvent::new(entity_id, from, to))
        else {
            return;
        };
        if event.cancelled {
            self.entity.set_pos(from);
            self.entity.velocity.store(Vector3::default());
        } else if event.to != to
            && event.to.x.is_finite()
            && event.to.y.is_finite()
            && event.to.z.is_finite()
        {
            self.entity.set_pos(event.to);
        } else {
            return;
        }
        self.entity.velocity_dirty.store(true, Ordering::SeqCst);
    }

    /// Fires the collision events before a push or pickup. `false`: a plugin cancelled.
    pub fn collide_entity(&self, collided_entity_id: i32) -> bool {
        let entity_id = self.entity.entity_id;
        let world = self.entity.world.load();
        !world.cancelled_by_plugin(|| VehicleCollisionEvent::new(entity_id))
            && !world.cancelled_by_plugin(|| {
                VehicleEntityCollisionEvent::new(entity_id, collided_entity_id)
            })
    }

    /// Fires the collision events when the move of `intended` from `from` ran into a block.
    /// The move is over by then, so a cancel changes nothing.
    pub fn collide_block(&self, from: Vector3<f64>, intended: Vector3<f64>) {
        if !self.entity.horizontal_collision.load(Ordering::Relaxed) {
            return;
        }
        let moved = self.entity.pos.load() - from;
        let pos = self.entity.block_pos.load();
        let pos = if intended.x - moved.x > COLLISION_EPSILON {
            pos.east()
        } else if moved.x - intended.x > COLLISION_EPSILON {
            pos.west()
        } else if intended.z - moved.z > COLLISION_EPSILON {
            pos.south()
        } else {
            pos.north()
        };
        let world = self.entity.world.load();
        if world.get_block_state(&pos).is_air() {
            return;
        }
        let entity_id = self.entity.entity_id;
        world.plugin_event(|| VehicleCollisionEvent::new(entity_id));
        world.plugin_event(|| VehicleBlockCollisionEvent::new(entity_id, pos));
    }

    pub fn set_damage(&self, damage: f32) {
        self.damage.store(damage);
        self.entity
            .set_synced_data(tracked_data::boat::ID_DAMAGE, damage);
    }

    pub fn get_damage(&self) -> f32 {
        self.damage.load()
    }

    pub fn set_hurt_time(&self, hurt_time: i32) {
        self.hurt_time.store(hurt_time, Ordering::Relaxed);
        self.entity
            .set_synced_data(tracked_data::boat::ID_HURT, VarInt(hurt_time));
    }

    pub fn get_hurt_time(&self) -> i32 {
        self.hurt_time.load(Ordering::Relaxed)
    }

    pub fn set_hurt_dir(&self, hurt_dir: i32) {
        self.hurt_dir.store(hurt_dir, Ordering::Relaxed);
        self.entity
            .set_synced_data(tracked_data::boat::ID_HURTDIR, VarInt(hurt_dir));
    }

    pub fn get_hurt_dir(&self) -> i32 {
        self.hurt_dir.load(Ordering::Relaxed)
    }

    /// Vanilla `hurtServer`/`activateMinecart` wobble: flips the side, restarts the shake.
    pub fn wobble(&self, damage: f32) {
        self.set_hurt_dir(-self.get_hurt_dir());
        self.set_hurt_time(10);
        self.set_damage(damage);
        self.entity.mark_hurt();
    }

    /// Vanilla `Entity.kill`: removes the vehicle and lets listeners know it died.
    pub fn kill(&self) {
        self.entity.remove();
        self.entity.world.load().emit_game_event_with_context(
            GameEvent::EntityDie.name(),
            self.entity.pos.load(),
            &GameEventContext::new(Some(&self.entity), None),
        );
    }

    pub fn kill_and_drop_self(&self) {
        self.kill();
        let world = self.entity.world.load();
        let entity_drops = world.level_info.load().game_rules.entity_drops;

        if entity_drops {
            let resource_name = self.entity.entity_type.resource_name;
            let key = format!("minecraft:entities/{resource_name}");
            if let Some(loot_table) = world.get_loot_table(&key) {
                let pos = self.entity.block_pos.load();
                let seed: i64 = rand::random();
                for stack in crate::world::loot::generate_loot_from_handle(
                    &loot_table,
                    seed,
                    &crate::world::loot::LootContextParameters {
                        world: Some(&world),
                        this_entity: Some(&self.entity),
                        ..Default::default()
                    },
                ) {
                    world.drop_stack(&pos, stack);
                }
            }
        }
    }

    pub fn damage_with_context(&self, amount: f32, source: Option<&dyn EntityBase>) -> bool {
        if !self.entity.is_alive() {
            return true;
        }
        if !self.damage_event_allows(amount, source) {
            return false;
        }
        // TODO: vanilla also checks `isInvulnerableToBase` and reads the creative attacker from
        // `source.getEntity()`; boats don't pass the damage type or the cause yet.
        let cause = source;
        let destroys = self.hurt(amount, cause, false);
        if destroys || creative_attacker(cause) {
            if !self.destroy_event_allows(source) {
                return false;
            }
            if destroys {
                self.kill_and_drop_self();
            } else {
                self.entity.remove();
            }
        }
        true
    }

    /// Fires `VehicleDamageEvent`, `false` when a plugin cancelled the hit.
    pub fn damage_event_allows(&self, amount: f32, source: Option<&dyn EntityBase>) -> bool {
        let attacker_id = source.map(|s| s.get_entity().entity_id);
        let mut damage_event =
            crate::plugin::api::events::vehicle::vehicle_damage::VehicleDamageEvent::new(
                self.entity.entity_id,
                amount,
                attacker_id,
            );
        if let Some(server) = self.entity.world.load().server.upgrade() {
            damage_event = server.plugin_manager.fire_blocking(&server, damage_event);
        }
        !damage_event.cancelled
    }

    /// Fires `VehicleDestroyEvent`, `false` when a plugin kept the vehicle.
    pub fn destroy_event_allows(&self, source: Option<&dyn EntityBase>) -> bool {
        let attacker_id = source.map(|s| s.get_entity().entity_id);
        let mut destroy_event =
            crate::plugin::api::events::vehicle::vehicle_destroy::VehicleDestroyEvent::new(
                self.entity.entity_id,
                attacker_id,
            );
        if let Some(server) = self.entity.world.load().server.upgrade() {
            destroy_event = server.plugin_manager.fire_blocking(&server, destroy_event);
        }
        !destroy_event.cancelled
    }

    /// Vanilla `VehicleEntity.hurtServer` after the invulnerability check: the wobble, then
    /// `true` when the hit destroys the vehicle. A creative attacker that doesn't destroy it
    /// discards it instead.
    // TODO: vanilla `ignoreExplosion` spares vehicles from mob explosions without
    // `mobGriefing`; vehicles don't override `ignore_explosion` yet.
    pub fn hurt(
        &self,
        amount: f32,
        cause: Option<&dyn EntityBase>,
        should_source_destroy: bool,
    ) -> bool {
        let damage = self.apply_damage_wobble(amount, cause);
        should_source_destroy || (!creative_attacker(cause) && damage > 40.0)
    }

    /// Vanilla `VehicleEntity.hurtServer` wobble without destroying the vehicle.
    fn apply_damage_wobble(&self, amount: f32, cause: Option<&dyn EntityBase>) -> f32 {
        let new_strength = self.get_damage() + amount * 10.0;
        self.wobble(new_strength);
        self.entity.world.load().emit_game_event_with_context(
            GameEvent::EntityDamage.name(),
            self.entity.pos.load(),
            &GameEventContext::new(cause, None),
        );
        new_strength
    }
}

/// Vanilla `source.getEntity() instanceof Player player && player.getAbilities().instabuild`.
pub fn creative_attacker(cause: Option<&dyn EntityBase>) -> bool {
    cause
        .and_then(EntityBase::get_player)
        .is_some_and(Player::is_creative)
}
