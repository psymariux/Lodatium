use core::f32;
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

use lodatium_data::{damage::DamageType, entity::EntityType, tracked_data};
use lodatium_nbt::compound::NbtCompound;
use lodatium_protocol::codec::var_int::VarInt;
use lodatium_util::math::{
    boundingbox::BoundingBox,
    position::BlockPos,
    vector3::{Axis, Vector3},
};
use rand::RngExt;

use crate::{
    block::blocks::bubble_column::SURFACE_UPWARD_ACCELERATION,
    plugin::api::events::entity::experience_orb_merge::ExperienceOrbMergeEvent,
    plugin::api::events::player::player_pickup_experience::PlayerPickupExperienceEvent,
    plugin::player::player_exp_cooldown_change::PlayerExpCooldownChangeEvent,
    server::Server,
    world::{
        World,
        entity_islands::{self, AuditedReach},
    },
};

use super::{Entity, EntityBase, living::LivingEntity, player::Player, weak_slot::WeakSlot};

pub struct ExperienceOrbEntity {
    entity: Entity,
    value: AtomicI32,
    /// How many orbs of `value` this one stands for.
    count: AtomicI32,
    health: AtomicI32,
    orb_age: AtomicI32,
    following_player: WeakSlot<Player>,
}

impl ExperienceOrbEntity {
    #[cfg(test)]
    pub(crate) fn experience_amount(&self) -> u32 {
        let total = self
            .value
            .load(Ordering::Relaxed)
            .saturating_mul(self.count.load(Ordering::Relaxed));
        u32::try_from(total).unwrap_or(0)
    }

    const AIR_DRAG: f32 = 0.98;
    const DEFAULT_HEALTH: i32 = 5;
    const LIFETIME: i32 = 6000;
    const ENTITY_SCAN_PERIOD: i32 = 20;
    const ORB_GROUPS_PER_AREA: i32 = 40;
    const ORB_MERGE_DISTANCE: f64 = 0.5;

    pub fn new(entity: Entity, amount: u32) -> Self {
        entity.yaw.store(rand::random::<f32>() * 360.0);
        let orb = Self {
            entity,
            value: AtomicI32::new(0),
            count: AtomicI32::new(1),
            health: AtomicI32::new(Self::DEFAULT_HEALTH),
            orb_age: AtomicI32::new(0),
            following_player: WeakSlot::new(),
        };
        orb.set_value(i32::try_from(amount).unwrap_or(i32::MAX));
        orb
    }

    fn set_value(&self, value: i32) {
        self.value.store(value, Ordering::Relaxed);
        self.entity
            .set_synced_data(tracked_data::experience_orb::DATA_VALUE, VarInt(value));
    }

    fn can_merge(&self, group: i32, value: i32) -> bool {
        !self.entity.is_removed()
            && self.entity.entity_id.wrapping_sub(group) % Self::ORB_GROUPS_PER_AREA == 0
            && self.value.load(Ordering::Relaxed) == value
    }

    fn add_count(&self, count: i32) {
        let _ = self
            .count
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                Some(current.saturating_add(count))
            });
    }

    fn orbs_in(world: &World, area: &BoundingBox) -> Vec<Arc<dyn EntityBase>> {
        world.get_entities_of_type_at_box(area, |kind| kind == &EntityType::EXPERIENCE_ORB)
    }

    /// Adds an orb of `value` to one already at `position` instead of spawning it.
    fn try_merge_to_existing(world: &World, position: Vector3<f64>, value: u32) -> bool {
        let area = BoundingBox::new(position, position).expand_all(Self::ORB_MERGE_DISTANCE);
        let group = rand::rng().random_range(0..Self::ORB_GROUPS_PER_AREA);
        let value = i32::try_from(value).unwrap_or(i32::MAX);
        let orbs = Self::orbs_in(world, &area);
        let Some(orb) = orbs
            .iter()
            .filter_map(|orb| orb.cast_any().downcast_ref::<Self>())
            .find(|orb| orb.can_merge(group, value))
        else {
            return false;
        };
        orb.add_count(1);
        orb.orb_age.store(0, Ordering::Relaxed);
        true
    }

    fn scan_for_merges(&self) {
        let world = self.entity.world.load();
        let area = self
            .entity
            .bounding_box
            .load()
            .expand_all(Self::ORB_MERGE_DISTANCE);
        let id = self.entity.entity_id;
        let value = self.value.load(Ordering::Relaxed);
        for other in Self::orbs_in(&world, &area) {
            let Some(other) = other.cast_any().downcast_ref::<Self>() else {
                continue;
            };
            if other.entity.entity_id == id || !other.can_merge(id, value) {
                continue;
            }
            if world
                .cancelled_by_plugin(|| ExperienceOrbMergeEvent::new(id, other.entity.entity_id))
            {
                continue;
            }
            // A handler may have removed either orb.
            if self.entity.is_removed() || other.entity.is_removed() {
                continue;
            }
            self.add_count(other.count.load(Ordering::Relaxed));
            self.orb_age
                .fetch_min(other.orb_age.load(Ordering::Relaxed), Ordering::Relaxed);
            other.entity.remove();
        }
    }

    pub fn spawn(world: &Arc<World>, position: Vector3<f64>, amount: u32) {
        Self::spawn_with_direction(world, position, Vector3::new(0.0, 0.0, 0.0), amount);
    }

    /// Spawns a single orb with `amount`, like vanilla `new ExperienceOrb(level, pos, Vec3.ZERO, amount)`.
    pub fn spawn_single(world: &Arc<World>, position: Vector3<f64>, amount: u32) {
        if amount == 0 {
            return;
        }
        let orb = Arc::new(Self::new_with_direction(
            world,
            position,
            Vector3::new(0.0, 0.0, 0.0),
            amount,
        ));
        world.spawn_entity(orb);
    }

    fn new_with_direction(
        world: &Arc<World>,
        position: Vector3<f64>,
        direction: Vector3<f64>,
        amount: u32,
    ) -> Self {
        let entity = Entity::new(world.clone(), position, &EntityType::EXPERIENCE_ORB);
        let orb = Self::new(entity, amount);
        let mut velocity = Vector3::new(
            (rand::random::<f64>() * 0.2 - 0.1) * 2.0,
            rand::random::<f64>() * 0.2 * 2.0,
            (rand::random::<f64>() * 0.2 - 0.1) * 2.0,
        );
        if direction.length_squared() > 0.0 && direction.dot(&velocity) < 0.0 {
            velocity = velocity.multiply(-1.0, -1.0, -1.0);
        }
        let size = orb.entity.bounding_box.load().get_average_side_length();
        let offset = direction.normalize() * (size * 0.5);
        orb.entity.set_pos(position.add(&offset));
        orb.entity.set_velocity(velocity);
        if !world.is_space_empty(orb.entity.bounding_box.load()) {
            orb.unstuck_if_possible(size);
        }
        orb
    }

    fn unstuck_if_possible(&self, max_distance: f64) {
        let bounding_box = self.entity.bounding_box.load();
        let size = bounding_box.max - bounding_box.min;
        let center = (bounding_box.min + bounding_box.max) * 0.5;
        let half_distance = Vector3::new(max_distance, max_distance, max_distance) * 0.5;
        let allowed_centers = BoundingBox {
            min: center - half_distance,
            max: center + half_distance,
        };
        let world = self.entity.world.load();
        let (mut collisions, _) =
            world.get_block_collisions(allowed_centers.expand(size.x, size.y, size.z), self);
        {
            let border = world
                .worldborder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let half = border.new_diameter * 0.5;
            let epsilon = f64::from(1.0e-5f32);
            collisions.retain(|shape| {
                shape.min.x >= border.center_x - half
                    && shape.max.x - epsilon < border.center_x + half
                    && shape.min.z >= border.center_z - half
                    && shape.max.z - epsilon < border.center_z + half
            });
        };
        let expanded_collisions = collisions
            .into_iter()
            .map(|shape| shape.expand(size.x * 0.5, size.y * 0.5, size.z * 0.5));
        if let Some(position) = closest_free_center(allowed_centers, center, expanded_collisions) {
            self.entity
                .set_pos(position.add_raw(0.0, -size.y * 0.5, 0.0));
        }
    }

    pub fn spawn_with_direction(
        world: &Arc<World>,
        position: Vector3<f64>,
        direction: Vector3<f64>,
        amount: u32,
    ) {
        let mut amount = amount;
        while amount > 0 {
            let i = Self::round_to_orb_size(amount);
            amount -= i;
            if !Self::try_merge_to_existing(world, position, i) {
                let orb = Arc::new(Self::new_with_direction(world, position, direction, i));
                world.spawn_entity(orb);
            }
        }
    }

    /// Vanilla `ExperienceOrb.followNearbyPlayer`
    /// accelerate towards a player within 8 blocks.
    fn follow_nearby_player(&self) {
        let entity = &self.entity;
        let pos = entity.pos.load();
        let lost = self.following_player.get().is_none_or(|player| {
            player.get_entity().is_removed()
                || player.is_spectator()
                || player.get_entity().pos.load().squared_distance_to_vec(&pos) > 64.0
        });
        if lost {
            let nearest = entity.world.load().get_nearest_player(pos, 8.0, |player| {
                !player.is_spectator() && !player.living_entity.is_dead_or_dying()
            });
            match nearest {
                Some(player) => self.following_player.set(&player),
                None => self.following_player.clear(),
            }
        }
        let Some(player) = self.following_player.get() else {
            return;
        };

        let target = player.get_entity();
        let target_pos = target
            .pos
            .load()
            .add_raw(0.0, target.get_eye_height() / 2.0, 0.0);
        let delta = target_pos.sub(&pos);
        let power = 1.0 - delta.length() / 8.0;
        entity
            .velocity
            .store(entity.velocity.load() + delta.normalize() * (power * power * 0.1));
        entity.velocity_dirty.store(true, Ordering::SeqCst);
    }

    const fn round_to_orb_size(value: u32) -> u32 {
        if value >= 2477 {
            2477
        } else if value >= 1237 {
            1237
        } else if value >= 617 {
            617
        } else if value >= 307 {
            307
        } else if value >= 149 {
            149
        } else if value >= 73 {
            73
        } else if value >= 37 {
            37
        } else if value >= 17 {
            17
        } else if value >= 7 {
            7
        } else if value >= 3 {
            3
        } else {
            1
        }
    }
}

fn closest_free_center(
    allowed_centers: BoundingBox,
    center: Vector3<f64>,
    collisions: impl Iterator<Item = BoundingBox>,
) -> Option<Vector3<f64>> {
    // Subtract expanded collision boxes, matching vanilla's ONLY_FIRST shape operation.
    let mut free_boxes = vec![allowed_centers];
    for collision in collisions {
        let mut remaining = Vec::new();
        for mut free in free_boxes {
            if !free.intersects(&collision) {
                remaining.push(free);
                continue;
            }
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                if free.min.get_axis(axis) < collision.min.get_axis(axis) {
                    let mut piece = free;
                    piece.max.set_axis(axis, collision.min.get_axis(axis));
                    remaining.push(piece);
                    free.min.set_axis(axis, collision.min.get_axis(axis));
                }
                if free.max.get_axis(axis) > collision.max.get_axis(axis) {
                    let mut piece = free;
                    piece.min.set_axis(axis, collision.max.get_axis(axis));
                    remaining.push(piece);
                    free.max.set_axis(axis, collision.max.get_axis(axis));
                }
            }
        }
        free_boxes = remaining;
    }
    free_boxes
        .into_iter()
        .map(|free| {
            Vector3::new(
                center.x.clamp(free.min.x, free.max.x),
                center.y.clamp(free.min.y, free.max.y),
                center.z.clamp(free.min.z, free.max.z),
            )
        })
        .min_by(|a, b| {
            a.squared_distance_to_vec(&center)
                .total_cmp(&b.squared_distance_to_vec(&center))
        })
}

impl EntityBase for ExperienceOrbEntity {
    /// Vanilla `ExperienceOrb.doWaterSplashEffect` does nothing.
    fn do_water_splash_effect(&self, _caller: &dyn EntityBase) {}

    fn audited_reach(&self) -> Option<AuditedReach> {
        let entity = &self.entity;
        let world = entity.world.load();
        let fluid_push = super::max_fluid_push_speed(world.dimension.fast_lava);
        let velocity = entity.velocity.load();
        let mut reach = AuditedReach {
            bounding_box: entity.bounding_box.load(),
            motion: (
                velocity.x.hypot(velocity.z) + fluid_push,
                velocity.y.abs() + self.get_gravity() + SURFACE_UPWARD_ACCELERATION + fluid_push,
            ),
            entities: Self::ORB_MERGE_DISTANCE,
            players: 0.0,
            block_reads: 1.0,
            route: None,
            changes_blocks: false,
            global: false,
            links: entity_islands::links_of(self),
        };
        reach.scan_contact_blocks(&world);
        Some(reach)
    }

    fn clear_motion_on_chunk_load(&self) {}

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        nbt.put_short("Health", self.health.load(Ordering::Relaxed) as i16);
        nbt.put_short("Age", self.orb_age.load(Ordering::Relaxed) as i16);
        nbt.put_short("Value", self.value.load(Ordering::Relaxed) as i16);
        nbt.put_int("Count", self.count.load(Ordering::Relaxed));
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        self.health.store(
            nbt.get_numeric_short("Health")
                .map_or(Self::DEFAULT_HEALTH, i32::from),
            Ordering::Relaxed,
        );
        self.orb_age.store(
            i32::from(nbt.get_numeric_short("Age").unwrap_or(0)),
            Ordering::Relaxed,
        );
        self.set_value(i32::from(nbt.get_numeric_short("Value").unwrap_or(0)));
        let count = nbt.get_numeric_int("Count").filter(|count| *count > 0);
        self.count.store(count.unwrap_or(1), Ordering::Relaxed);
    }

    fn tick(&self, caller: &dyn EntityBase, server: &Server) {
        let entity = &self.entity;
        entity.tick(caller, server);
        let bounding_box = entity.bounding_box.load();

        let original_velo = entity.velocity.load();

        let mut velo = original_velo;

        let world = self.entity.world.load();
        let no_physics = !world.is_space_empty(bounding_box.expand(-1.0e-7, -1.0e-7, -1.0e-7));
        self.entity.no_physics.store(no_physics, Ordering::Relaxed);
        if entity.is_submerged_in_water() {
            velo.x *= 0.99;
            velo.y = (velo.y + 5.0e-4).min(0.06);
            velo.z *= 0.99;
        } else if !no_physics && !entity.has_no_gravity() {
            velo.y -= self.get_gravity();
        }

        let block_pos = BlockPos::floored_v(entity.pos.load());
        if world.fluid_state_has_tag(&block_pos, &lodatium_data::tag::Fluid::MINECRAFT_LAVA) {
            let mut rng = rand::rng();
            velo = Vector3::new(
                f64::from(rng.random::<f32>() - rng.random::<f32>()) * 0.2,
                0.2,
                f64::from(rng.random::<f32>() - rng.random::<f32>()) * 0.2,
            );
        }

        entity.velocity.store(velo);
        if !world.is_space_empty(bounding_box) {
            let pos = entity.pos.load();
            entity.push_out_of_blocks(Vector3::new(
                pos.x,
                f64::midpoint(bounding_box.min.y, bounding_box.max.y),
                pos.z,
            ));
        }
        if entity.tick_count.load(Ordering::Relaxed) % Self::ENTITY_SCAN_PERIOD == 1 {
            self.scan_for_merges();
        }
        self.follow_nearby_player();
        let velo = entity.velocity.load();

        entity.move_entity(caller, velo);

        entity.apply_effects_from_blocks(caller);

        let on_ground = entity.on_ground.load(Ordering::Relaxed);
        let mut friction = Self::AIR_DRAG;
        if on_ground {
            let pos = entity.get_on_pos_with_offset(0.999_999);
            let block = entity.world.load().get_block(&pos);
            friction *= block.slipperiness;
        }
        let mut velocity = entity.velocity.load() * f64::from(friction);
        if on_ground && velo.y < -self.get_gravity() {
            velocity.y = -velo.y * 0.4;
        }
        entity.velocity.store(velocity);

        let age = self.orb_age.fetch_add(1, Ordering::Relaxed) + 1;
        if age >= Self::LIFETIME {
            entity.remove();
        }
    }

    fn get_entity(&self) -> &Entity {
        &self.entity
    }

    fn receives_player_touch(&self) -> bool {
        true
    }

    fn damage_with_context(
        &self,
        _caller: &dyn EntityBase,
        amount: f32,
        damage_type: DamageType,
        _position: Option<Vector3<f64>>,
        _source: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
    ) -> bool {
        if self.entity.is_invulnerable_to(&damage_type, cause) {
            return false;
        }

        let event_world = self.entity.world.load_full();
        let mut event = crate::plugin::api::events::entity::entity_damage::EntityDamageEvent::new(
            event_world.clone(),
            self.entity.entity_id,
            damage_type,
            amount,
        );
        if let Some(server) = event_world.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        if event.cancelled {
            return false;
        }
        if !event.damage.is_finite() || event.damage <= 0.0 {
            return false;
        }

        self.entity.velocity_dirty.store(true, Ordering::Relaxed);
        let mut health = self.health.load(Ordering::Relaxed);
        loop {
            let remaining = (health as f32 - event.damage) as i32;
            match self.health.compare_exchange_weak(
                health,
                remaining,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    if remaining <= 0 {
                        self.entity.remove();
                    }
                    return true;
                }
                Err(current) => health = current,
            }
        }
    }

    fn on_player_collision(&self, player: &Arc<Player>) {
        let can_pickup = if let Ok(mut delay) = player.experience_pick_up_delay.try_lock()
            && *delay == 0
        {
            *delay = 2;
            true
        } else {
            false
        };
        if can_pickup {
            let mut amount = self.value.load(Ordering::Relaxed);
            if let Some(event) = player.plugin_event(|player| {
                PlayerPickupExperienceEvent::new(player, self.entity.entity_id, amount)
            }) {
                if event.cancelled {
                    // Like vanilla, a refused orb does not hold back the next one.
                    *player
                        .experience_pick_up_delay
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = 0;
                    return;
                }
                amount = event.amount.max(0);
            }
            let world = self.entity.world.load();
            if let Some(server) = world.server.upgrade()
                && server
                    .plugin_manager
                    .has_handlers::<PlayerExpCooldownChangeEvent>()
            {
                let event = PlayerExpCooldownChangeEvent {
                    player: player.clone(),
                    new_cooldown: 2,
                    cancelled: false,
                };
                let event = server.plugin_manager.fire_blocking(&server, event);
                let cooldown = if event.cancelled {
                    0
                } else {
                    u32::try_from(event.new_cooldown).unwrap_or(0)
                };
                *player
                    .experience_pick_up_delay
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = cooldown;
            }
            player.living_entity.pickup(&self.entity, 1);
            let remaining = player.apply_mending_from_xp(amount);
            if remaining > 0 {
                player.add_experience_points(remaining);
            }
            if self.count.fetch_sub(1, Ordering::Relaxed) <= 1 {
                self.entity.remove();
            }
        }
    }

    fn get_living_entity(&self) -> Option<&LivingEntity> {
        None
    }
    fn get_gravity(&self) -> f64 {
        0.03
    }

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unstuck_selects_nearest_free_center_and_leaves_enclosed_orbs_in_place() {
        let allowed = BoundingBox {
            min: Vector3::new(0.0, 0.0, 0.0),
            max: Vector3::new(1.0, 1.0, 1.0),
        };
        let center = Vector3::new(0.5, 0.5, 0.5);
        let wall = BoundingBox {
            min: Vector3::new(-1.0, -1.0, -1.0),
            max: Vector3::new(0.75, 2.0, 2.0),
        };
        let floor = BoundingBox {
            min: Vector3::new(-1.0, -1.0, -1.0),
            max: Vector3::new(2.0, 0.625, 2.0),
        };
        assert_eq!(
            closest_free_center(allowed, center, [wall, floor].into_iter()),
            Some(Vector3::new(0.75, 0.625, 0.5))
        );
        assert_eq!(
            closest_free_center(allowed, center, [allowed].into_iter()),
            None
        );
    }

    use crate::entity::{ai::test_support, r#type::load_entity};
    use crate::plugin::api::events::{
        EventPriority, entity::experience_orb_merge::ExperienceOrbMergeEvent,
    };
    use crate::plugin::{BoxFuture, EventRwHandler};
    use lodatium_nbt::tag::NbtTag;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn load_orb(world: &Arc<World>, nbt: &NbtCompound) -> Arc<dyn EntityBase> {
        let position = Vector3::new(0.5, 64.0, 0.5);
        load_entity(&EntityType::EXPERIENCE_ORB, position, nbt, world)
    }

    fn orb_nbt(value: i16, count: i32, age: i16) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        nbt.put_short("Value", value);
        nbt.put_int("Count", count);
        nbt.put_short("Age", age);
        nbt
    }

    fn saved(orb: &dyn EntityBase) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        orb.write_nbt(&mut nbt);
        nbt
    }

    fn orbs_near(world: &World) -> Vec<Arc<dyn EntityBase>> {
        let center = Vector3::new(0.5, 64.0, 0.5);
        let area = BoundingBox::new(center, center).expand_all(2.0);
        world.get_entities_of_type_at_box(&area, |kind| kind == &EntityType::EXPERIENCE_ORB)
    }

    #[tokio::test]
    async fn orbs_keep_vanilla_save_data_and_sync_their_value() -> TestResult {
        let folder = tempfile::tempdir()?;
        let world = test_support::world(&folder);

        let mut nbt = orb_nbt(500, 4, 1200);
        nbt.put_short("Health", 3);
        let orb = load_orb(&world, &nbt);
        let written = saved(orb.as_ref());
        assert_eq!(written.get("Health"), Some(&NbtTag::Short(3)));
        assert_eq!(written.get("Age"), Some(&NbtTag::Short(1200)));
        assert_eq!(written.get("Value"), Some(&NbtTag::Short(500)));
        assert_eq!(written.get("Count"), Some(&NbtTag::Int(4)));

        // Metadata index 8, serializer INT, VarInt 500.
        let metadata = orb
            .get_entity()
            .synched_data
            .get_non_default_values_for_version(&lodatium_data::packet::CURRENT_MC_VERSION)
            .ok_or("no metadata")?;
        assert!(metadata.windows(4).any(|bytes| bytes == [8, 1, 0xF4, 0x03]));

        let mut malformed = NbtCompound::new();
        malformed.put_int("Value", 7);
        malformed.put_int("Count", 0);
        malformed.put_string("Age", "old".into());
        let written = saved(load_orb(&world, &malformed).as_ref());
        assert_eq!(written.get("Health"), Some(&NbtTag::Short(5)));
        assert_eq!(written.get("Age"), Some(&NbtTag::Short(0)));
        assert_eq!(written.get("Value"), Some(&NbtTag::Short(7)));
        assert_eq!(written.get("Count"), Some(&NbtTag::Int(1)));

        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn awarded_experience_joins_a_matching_orb() -> TestResult {
        let folder = tempfile::tempdir()?;
        let world = test_support::world(&folder);
        let position = Vector3::new(0.5, 64.0, 0.5);

        // One orb in every one of the 40 groups, so whichever is drawn has one.
        let mut groups = std::collections::HashSet::new();
        let mut spawned = 0;
        while groups.len() < 40 {
            let orb = load_orb(&world, &orb_nbt(7, 1, 0));
            groups.insert(orb.get_entity().entity_id.rem_euclid(40));
            world.spawn_entity(orb);
            spawned += 1;
        }

        ExperienceOrbEntity::spawn(&world, position, 7);

        let orbs = orbs_near(&world);
        assert_eq!(orbs.len(), spawned);
        let count: i32 = orbs
            .iter()
            .map(|orb| saved(orb.as_ref()).get_int("Count").unwrap_or(1))
            .sum();
        assert_eq!(count, i32::try_from(spawned)? + 1);

        world.level.shutdown().await;
        Ok(())
    }

    struct MergeCanceller;

    impl EventRwHandler<ExperienceOrbMergeEvent> for MergeCanceller {
        fn handle<'a>(
            &'a self,
            _server: &'a Arc<Server>,
            event: &'a mut ExperienceOrbMergeEvent,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async move { event.cancelled = true })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nearby_orbs_of_one_value_and_group_merge() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world =
            server.get_world_from_dimension(&lodatium_data::dimension::Dimension::OVERWORLD);

        let target = load_orb(&world, &orb_nbt(7, 1, 100));
        let target_id = target.get_entity().entity_id;
        world.spawn_entity(target.clone());
        let spawn = |value, count, age, same_group: bool| loop {
            let orb = load_orb(&world, &orb_nbt(value, count, age));
            if ((orb.get_entity().entity_id - target_id) % 40 == 0) == same_group {
                world.spawn_entity(orb.clone());
                break orb;
            }
        };
        let source = spawn(7, 2, 10, true);
        let other_value = spawn(3, 1, 0, true);
        let other_group = spawn(7, 1, 0, false);
        let scan = || {
            target.get_entity().set_pos(Vector3::new(0.5, 64.0, 0.5));
            target.get_entity().tick_count.store(1, Ordering::Relaxed);
            target.tick(target.as_ref(), &server);
        };

        server.plugin_manager.register_blocking(
            Arc::new(MergeCanceller),
            EventPriority::Normal,
            None,
        );
        scan();
        assert!(!source.get_entity().is_removed(), "a cancelled merge");

        // A second server without the handler runs the merge itself.
        let folder = tempfile::tempdir()?;
        let other_server = test_support::server(&folder).await?;
        let other_world =
            other_server.get_world_from_dimension(&lodatium_data::dimension::Dimension::OVERWORLD);
        let target = load_orb(&other_world, &orb_nbt(7, 1, 100));
        let target_id = target.get_entity().entity_id;
        other_world.spawn_entity(target.clone());
        let spawn = |value, count, age, same_group: bool| loop {
            let orb = load_orb(&other_world, &orb_nbt(value, count, age));
            if ((orb.get_entity().entity_id - target_id) % 40 == 0) == same_group {
                other_world.spawn_entity(orb.clone());
                break orb;
            }
        };
        let merged = spawn(7, 2, 10, true);
        let other_value_kept = spawn(3, 1, 0, true);
        let other_group_kept = spawn(7, 1, 0, false);
        target.get_entity().tick_count.store(1, Ordering::Relaxed);
        target.tick(target.as_ref(), &other_server);

        assert!(merged.get_entity().is_removed());
        assert_eq!(saved(target.as_ref()).get_int("Count"), Some(3));
        assert_eq!(saved(target.as_ref()).get_short("Age"), Some(11));
        for orb in [other_value, other_group, other_value_kept, other_group_kept] {
            assert!(!orb.get_entity().is_removed());
        }

        server.shutdown().await;
        other_server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn orb_drifts_in_water_bounces_on_lava_and_exits_blocks() -> TestResult {
        use lodatium_data::Block;
        use lodatium_util::math::vector2::Vector2;
        use lodatium_world::chunk::ChunkData;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world =
            server.get_world_from_dimension(&lodatium_data::dimension::Dimension::OVERWORLD);
        let chunk = ChunkData::empty_sync(0, 0);
        chunk.set_block_absolute_y(2, 64, 2, Block::WATER.default_state.id);
        chunk.set_block_absolute_y(2, 65, 2, Block::WATER.default_state.id);
        chunk.set_block_absolute_y(6, 64, 2, Block::LAVA.default_state.id);
        chunk.set_block_absolute_y(10, 64, 2, Block::STONE.default_state.id);
        chunk.set_block_absolute_y(10, 65, 2, Block::STONE.default_state.id);
        chunk.set_block_absolute_y(9, 64, 2, Block::STONE.default_state.id);
        chunk.set_block_absolute_y(10, 64, 1, Block::STONE.default_state.id);
        chunk.set_block_absolute_y(10, 64, 3, Block::STONE.default_state.id);
        world.level.loaded_chunks.insert(Vector2::new(0, 0), chunk);

        let water_orb = load_orb(&world, &orb_nbt(1, 1, 0));
        water_orb.get_entity().set_pos(Vector3::new(2.5, 64.2, 2.5));
        water_orb
            .get_entity()
            .set_velocity(Vector3::new(0.1, 0.0, -0.1));
        water_orb.tick(water_orb.as_ref(), &server);
        let water_vel = water_orb.get_entity().velocity.load();
        assert!(
            water_vel.y > 0.0,
            "expected upward drift, got {water_vel:?}"
        );
        assert!(
            water_vel.x < 0.1 * 0.98,
            "expected water drag, got {water_vel:?}"
        );

        let lava_orb = load_orb(&world, &orb_nbt(1, 1, 0));
        lava_orb.get_entity().set_pos(Vector3::new(6.5, 64.2, 2.5));
        lava_orb
            .get_entity()
            .set_velocity(Vector3::new(0.0, -0.5, 0.0));
        lava_orb.tick(lava_orb.as_ref(), &server);
        let lava_vel = lava_orb.get_entity().velocity.load();
        assert!(lava_vel.y > 0.15, "expected lava bounce, got {lava_vel:?}");

        let stuck_orb = load_orb(&world, &orb_nbt(1, 1, 0));
        stuck_orb
            .get_entity()
            .set_pos(Vector3::new(10.85, 64.2, 2.5));
        stuck_orb
            .get_entity()
            .set_velocity(Vector3::new(0.0, 0.0, 0.0));
        stuck_orb.tick(stuck_orb.as_ref(), &server);
        let stuck_vel = stuck_orb.get_entity().velocity.load();
        assert!(
            stuck_vel.x > 0.0,
            "expected push toward +X open block, got {stuck_vel:?}"
        );

        server.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn spawn_single_keeps_experience_in_one_orb() -> TestResult {
        let folder = tempfile::tempdir()?;
        let world = test_support::world(&folder);
        let position = Vector3::new(0.5, 64.0, 0.5);

        ExperienceOrbEntity::spawn_single(&world, position, 5);
        let single_orbs = orbs_near(&world);
        assert_eq!(single_orbs.len(), 1);
        assert_eq!(saved(single_orbs[0].as_ref()).get_short("Value"), Some(5));

        world.level.shutdown().await;
        Ok(())
    }
}
