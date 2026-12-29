use std::sync::{Arc, PoisonError};

use lodatium_protocol::java::client::play::{
    CInitializeWorldBorder, CSetBorderCenter, CSetBorderLerpSize, CSetBorderSize,
    CSetBorderWarningDelay, CSetBorderWarningDistance,
};
use lodatium_util::math::boundingbox::BoundingBox;
use lodatium_util::math::vector3::Vector3;

use crate::entity::Entity;
use crate::net::java::JavaClient;
use crate::plugin::api::events::world::world_border_bounds_change::WorldBorderBoundsChangeEvent;
use crate::plugin::api::events::world::world_border_center_change::WorldBorderCenterChangeEvent;

use super::World;

/// Vanilla `WorldBorder.MAX_SIZE`.
pub const MAX_SIZE: f64 = 5.999_997e7;
/// Vanilla `WorldBorder.MAX_CENTER_COORDINATE`.
pub const MAX_CENTER_COORDINATE: f64 = 2.999_998_4e7;

impl World {
    /// Returns the configured maximum world border radius in blocks.
    #[must_use]
    pub fn max_world_size(&self) -> f64 {
        self.server
            .upgrade()
            .map_or(MAX_CENTER_COORDINATE, |server| {
                f64::from(
                    server
                        .advanced_config
                        .world
                        .max_world_size
                        .clamp(1, 29_999_984),
                )
            })
    }

    /// Moves the world border unless a plugin cancels it, and returns the center it ends up with.
    pub fn set_border_center(self: &Arc<Self>, mut x: f64, mut z: f64) -> (f64, f64) {
        let (old_x, old_z) = {
            let border = self
                .worldborder
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            (border.center_x, border.center_z)
        };
        if let Some(server) = self.server.upgrade() {
            let event = server.plugin_manager.fire_blocking(
                &server,
                WorldBorderCenterChangeEvent::new(self.clone(), old_x, old_z, x, z),
            );
            // A value changed by a plugin must be one the command accepts.
            let max_center = self.max_world_size();
            let accepted =
                |new: f64, asked: f64| new.to_bits() == asked.to_bits() || new.abs() <= max_center;
            if event.cancelled || !accepted(event.new_x, x) || !accepted(event.new_z, z) {
                return (old_x, old_z);
            }
            (x, z) = (event.new_x, event.new_z);
        }
        self.worldborder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_center(self, x, z);
        (x, z)
    }

    /// Resizes the world border over `ticks` unless a plugin cancels it, and returns what was
    /// applied.
    pub fn set_border_size(
        self: &Arc<Self>,
        mut size: f64,
        mut ticks: Option<i64>,
    ) -> Option<(f64, Option<i64>)> {
        let old_size = self
            .worldborder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .new_diameter;
        if let Some(server) = self.server.upgrade() {
            let duration_ms = u64::try_from(ticks.unwrap_or(0))
                .unwrap_or(0)
                .saturating_mul(50);
            let event = server.plugin_manager.fire_blocking(
                &server,
                WorldBorderBoundsChangeEvent::new(self.clone(), old_size, size, duration_ms),
            );
            let max_size = (self.max_world_size() * 2.0).min(MAX_SIZE);
            if event.cancelled
                || !(event.new_size.to_bits() == size.to_bits()
                    || (1.0..=max_size).contains(&event.new_size))
            {
                return None;
            }
            size = event.new_size;
            if event.duration_ms != duration_ms {
                let new_ticks = i32::try_from(event.duration_ms / 50).unwrap_or(i32::MAX);
                ticks = (new_ticks > 0).then(|| i64::from(new_ticks));
            }
        }
        self.worldborder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_diameter(self, size, ticks);
        Some((size, ticks))
    }
}

pub struct Worldborder {
    pub center_x: f64,
    pub center_z: f64,
    pub old_diameter: f64,
    pub new_diameter: f64,
    pub speed: i64,
    pub portal_teleport_boundary: i32,
    pub warning_blocks: i32,
    pub warning_time: i32,
    pub damage_per_block: f32,
    pub buffer: f32,
}

impl Worldborder {
    #[must_use]
    pub const fn new(
        x: f64,
        z: f64,
        diameter: f64,
        speed: i64,
        warning_blocks: i32,
        warning_time: i32,
    ) -> Self {
        Self {
            center_x: x,
            center_z: z,
            old_diameter: diameter,
            new_diameter: diameter,
            speed,
            portal_teleport_boundary: 29_999_984,
            warning_blocks,
            warning_time,
            damage_per_block: 0.2,
            buffer: 5.0,
        }
    }

    pub fn init_client(&self, client: &JavaClient) {
        if let Ok(data) = client.serialize_packet(&CInitializeWorldBorder::new(
            self.center_x,
            self.center_z,
            self.old_diameter,
            self.new_diameter,
            self.speed.into(),
            self.portal_teleport_boundary.into(),
            self.warning_blocks.into(),
            self.warning_time.into(),
        )) {
            client.try_enqueue_packet(data);
        }
    }

    pub fn set_center(&mut self, world: &World, x: f64, z: f64) {
        self.center_x = x;
        self.center_z = z;

        world.broadcast_packet_all(&CSetBorderCenter::new(self.center_x, self.center_z));
    }

    pub fn set_diameter(&mut self, world: &World, diameter: f64, speed: Option<i64>) {
        self.old_diameter = self.new_diameter;
        self.new_diameter = diameter;

        match speed {
            Some(speed) => {
                world.broadcast_packet_all(&CSetBorderLerpSize::new(
                    self.old_diameter,
                    self.new_diameter,
                    speed.into(),
                ));
            }
            None => {
                world.broadcast_packet_all(&CSetBorderSize::new(self.new_diameter));
            }
        }
    }

    pub fn add_diameter(&mut self, world: &World, offset: f64, speed: Option<i64>) {
        self.set_diameter(world, self.new_diameter + offset, speed);
    }

    pub fn set_warning_delay(&mut self, world: &World, delay: i32) {
        self.warning_time = delay;

        world.broadcast_packet_all(&CSetBorderWarningDelay::new(self.warning_time.into()));
    }

    pub fn set_warning_distance(&mut self, world: &World, distance: i32) {
        self.warning_blocks = distance;

        world.broadcast_packet_all(&CSetBorderWarningDistance::new(self.warning_blocks.into()));
    }

    pub const fn set_damage_buffer(&mut self, buffer: f32) {
        self.buffer = buffer;
    }

    pub const fn set_damage_per_block(&mut self, damage: f32) {
        self.damage_per_block = damage;
    }

    pub fn reset(&mut self, world: &World) {
        self.center_x = 0.0;
        self.center_z = 0.0;
        self.old_diameter = 29_999_984.0;
        self.new_diameter = 29_999_984.0;
        self.speed = 0;
        self.portal_teleport_boundary = 29_999_984;
        self.warning_blocks = 5;
        self.warning_time = 15;
        self.damage_per_block = 0.2;
        self.buffer = 5.0;

        world.broadcast_packet_all(&CInitializeWorldBorder::new(
            self.center_x,
            self.center_z,
            self.old_diameter,
            self.new_diameter,
            self.speed.into(),
            self.portal_teleport_boundary.into(),
            self.warning_blocks.into(),
            self.warning_time.into(),
        ));
    }

    #[must_use]
    pub fn get_distance_to_border(&self, x: f64, z: f64) -> f64 {
        let half = self.new_diameter / 2.0;
        let from_west = x - (self.center_x - half);
        let from_east = self.center_x + half - x;
        let from_north = z - (self.center_z - half);
        let from_south = self.center_z + half - z;
        from_west.min(from_east).min(from_north).min(from_south)
    }

    #[must_use]
    pub fn outside_border_damage(&self, pos: Vector3<f64>, bounds: &BoundingBox) -> Option<f32> {
        if self.is_within_bounds_aabb(bounds) {
            return None;
        }
        let dist = self.get_distance_to_border(pos.x, pos.z) + f64::from(self.buffer);
        if dist >= 0.0 || self.damage_per_block <= 0.0 {
            return None;
        }
        Some(((-dist * f64::from(self.damage_per_block)).floor() as i32).max(1) as f32)
    }

    /// Pulls `x` and `z` just inside the border.
    #[must_use]
    pub fn clamp_to_bounds(&self, position: Vector3<f64>) -> Vector3<f64> {
        let half = self.new_diameter / 2.0;
        let inset = f64::from(1.0e-5f32);
        Vector3::new(
            position
                .x
                .clamp(self.center_x - half, self.center_x + half - inset),
            position.y,
            position
                .z
                .clamp(self.center_z - half, self.center_z + half - inset),
        )
    }

    #[must_use]
    pub fn is_within_bounds(&self, x: f64, z: f64, margin: f64) -> bool {
        let half = self.new_diameter / 2.0;
        x >= self.center_x - half - margin
            && x < self.center_x + half + margin
            && z >= self.center_z - half - margin
            && z < self.center_z + half + margin
    }

    #[must_use]
    pub fn is_inside_close_to_border(&self, entity: &Entity, bounding_box: &BoundingBox) -> bool {
        let size = (bounding_box.max.x - bounding_box.min.x)
            .abs()
            .max((bounding_box.max.z - bounding_box.min.z).abs())
            .max(1.0);
        let pos = entity.pos.load();
        self.get_distance_to_border(pos.x, pos.z) < size * 2.0
            && self.is_within_bounds(pos.x, pos.z, size)
    }

    #[must_use]
    pub fn collision_shape_contains(&self, bounding_box: &BoundingBox) -> bool {
        let half = self.new_diameter / 2.0;
        let min_x = (self.center_x - half).floor();
        let max_x = (self.center_x + half).ceil();
        let min_z = (self.center_z - half).floor();
        let max_z = (self.center_z + half).ceil();
        bounding_box.min.x >= min_x
            && bounding_box.max.x <= max_x
            && bounding_box.min.z >= min_z
            && bounding_box.max.z <= max_z
    }

    #[must_use]
    pub fn contains(&self, x: f64, z: f64) -> bool {
        self.is_within_bounds(x, z, 0.0)
    }

    #[must_use]
    pub fn distance_to_border(&self, x: f64, z: f64) -> f64 {
        let half = self.new_diameter / 2.0;
        let from_west = x - (self.center_x - half);
        let from_east = (self.center_x + half) - x;
        let from_north = z - (self.center_z - half);
        let from_south = (self.center_z + half) - z;
        from_west.min(from_east).min(from_north).min(from_south)
    }

    #[must_use]
    pub fn no_border_collision(&self, x: f64, z: f64, bounding_box: &BoundingBox) -> bool {
        let half = self.new_diameter / 2.0;
        let x_size = bounding_box.max.x - bounding_box.min.x;
        let z_size = bounding_box.max.z - bounding_box.min.z;
        let margin = x_size.abs().max(z_size.abs()).max(1.0);
        let is_inside_close_to_border = self.distance_to_border(x, z) < margin * 2.0
            && x >= self.center_x - half - margin
            && x < self.center_x + half + margin
            && z >= self.center_z - half - margin
            && z < self.center_z + half + margin;
        !is_inside_close_to_border
            || (bounding_box.min.x >= self.center_x - half
                && bounding_box.max.x <= self.center_x + half
                && bounding_box.min.z >= self.center_z - half
                && bounding_box.max.z <= self.center_z + half)
    }

    /// Vanilla `WorldBorder.isWithinBounds(AABB)`: checks half-open `[min, max)` border bounds.
    #[must_use]
    pub fn is_within_bounds_aabb(&self, bounding_box: &BoundingBox) -> bool {
        let inset = f64::from(1.0e-5f32);
        self.is_within_bounds(bounding_box.min.x, bounding_box.min.z, 0.0)
            && self.is_within_bounds(bounding_box.max.x - inset, bounding_box.max.z - inset, 0.0)
    }

    #[must_use]
    pub fn contains_block(&self, x: i32, z: i32) -> bool {
        self.contains(f64::from(x), f64::from(z))
            && self.contains(f64::from(x + 1), f64::from(z + 1))
    }

    #[must_use]
    pub fn contains_chunk(&self, chunk_x: i32, chunk_z: i32) -> bool {
        let min_x = f64::from(chunk_x << 4);
        let min_z = f64::from(chunk_z << 4);
        let max_x = f64::from((chunk_x << 4) + 15);
        let max_z = f64::from((chunk_z << 4) + 15);
        self.contains(min_x, min_z) && self.contains(max_x, max_z)
    }

    #[must_use]
    pub fn clamp_block(&self, x: i32, z: i32) -> (i32, i32) {
        let half = self.new_diameter / 2.0;
        // A border narrower than one block spans no block boundary, leaving `max`
        // below `min`. `Ord::clamp` panics on an inverted range, so collapse the
        // range onto the single block that holds the centre instead.
        let min_x = (self.center_x - half).floor() as i32;
        let max_x = ((self.center_x + half).floor() as i32 - 1).max(min_x);
        let min_z = (self.center_z - half).floor() as i32;
        let max_z = ((self.center_z + half).floor() as i32 - 1).max(min_z);
        (x.clamp(min_x, max_x), z.clamp(min_z, max_z))
    }

    /// Clamps a position into the border on the horizontal axes.
    #[must_use]
    pub fn clamp_to_bound(&self, x: f64, z: f64) -> (f64, f64) {
        // Unlike `f64::clamp`, an inverted range does not panic.
        let clamp = |value: f64, min: f64, max: f64| if value < min { min } else { value.min(max) };
        let half = self.new_diameter / 2.0;
        let margin = f64::from(1.0E-5f32);
        (
            clamp(x, self.center_x - half, self.center_x + half - margin),
            clamp(z, self.center_z - half, self.center_z + half - margin),
        )
    }
}

#[cfg(test)]
mod tests {
    use lodatium_util::math::boundingbox::BoundingBox;
    use lodatium_util::math::vector3::Vector3;

    use super::Worldborder;

    fn centered_border(diameter: f64) -> Worldborder {
        Worldborder::new(0.0, 0.0, diameter, 0, 5, 300)
    }

    /// `find_safe_location` only falls through to the `clamp_block` fallback
    /// because a zero-width border rejects every candidate it scans: `contains`
    /// reduces to `x >= center && x < center`, which no coordinate satisfies.
    #[test]
    fn a_zero_width_border_contains_no_block() {
        let border = centered_border(0.0);

        assert!(!border.contains_block(0, 0));
        assert!(
            (-32..=32).all(|x| (-32..=32).all(|z| !border.contains_block(x, z))),
            "a zero-width border should contain no block in the portal search area"
        );
    }

    /// `/worldborder set 0` is accepted, because the command's consumer is
    /// `BoundedNumArgumentConsumer::new().min(0.0)` and that bound is inclusive.
    #[test]
    fn clamp_block_handles_a_zero_width_border() {
        let border = centered_border(0.0);

        assert_eq!(border.clamp_block(0, 0), (0, 0));
        assert_eq!(border.clamp_block(100, -100), (0, 0));
    }

    /// A centre off the block grid puts both edges inside the same block, so the
    /// border spans no block boundary even though its diameter is not zero.
    #[test]
    fn clamp_block_handles_a_border_narrower_than_one_block() {
        let border = Worldborder::new(0.5, 0.5, 0.5, 0, 5, 300);

        assert_eq!(border.clamp_block(100, -100), (0, 0));
    }

    #[test]
    fn clamp_block_still_clamps_a_normal_border() {
        let border = centered_border(10.0);

        assert_eq!(border.clamp_block(100, 100), (4, 4));
        assert_eq!(border.clamp_block(-100, -100), (-5, -5));
        assert_eq!(border.clamp_block(2, -3), (2, -3));
    }

    #[test]
    fn is_within_bounds_aabb_checks_unrounded_border_edges() {
        let border = centered_border(3.0); // [-1.5, 1.5)
        let inside = BoundingBox::new(Vector3::new(-1.5, 0.0, -1.5), Vector3::new(1.5, 2.0, 1.5));
        let crossing_max =
            BoundingBox::new(Vector3::new(1.0, 0.0, 0.0), Vector3::new(1.51, 2.0, 1.0));
        let outside_min =
            BoundingBox::new(Vector3::new(-1.51, 0.0, 0.0), Vector3::new(0.0, 2.0, 1.0));

        assert!(border.is_within_bounds_aabb(&inside));
        assert!(!border.is_within_bounds_aabb(&crossing_max));
        assert!(!border.is_within_bounds_aabb(&outside_min));
    }

    #[test]
    fn contains_chunk_matches_chunk_edges() {
        let border = centered_border(32.0); // [-16.0, 16.0): chunks (-1..=0, -1..=0)
        assert!(border.contains_chunk(0, 0));
        assert!(border.contains_chunk(-1, -1));
        assert!(!border.contains_chunk(1, 0));
        assert!(!border.contains_chunk(-2, 0));

        let border = centered_border(200.0); // [-100, 100)
        assert!(border.contains_chunk(5, -6));
        assert!(!border.contains_chunk(6, 0)); // X = 96..=111
        assert!(!border.contains_chunk(0, -7)); // Z = -112..=-97
    }

    #[test]
    fn outside_border_damage_respects_buffer_and_damage_rate() {
        let mut border = centered_border(20.0); // [-10, 10)
        border.set_damage_buffer(5.0);
        border.set_damage_per_block(0.5);

        let box_at = |x: f64| {
            BoundingBox::new(
                Vector3::new(x - 0.3, 0.0, -0.3),
                Vector3::new(x + 0.3, 1.8, 0.3),
            )
        };
        assert_eq!(
            border.outside_border_damage(Vector3::new(0.0, 0.0, 0.0), &box_at(0.0)),
            None
        );
        // Outside edge (12.0 > 10.0) but still inside safe zone buffer (12.0 <= 15.0).
        assert_eq!(
            border.outside_border_damage(Vector3::new(12.0, 0.0, 0.0), &box_at(12.0)),
            None
        );
        // 1 block past buffer: max(1, floor(1.0 * 0.5)) = 1.
        assert_eq!(
            border.outside_border_damage(Vector3::new(16.0, 0.0, 0.0), &box_at(16.0)),
            Some(1.0)
        );
        // 6 blocks past buffer: max(1, floor(6.0 * 0.5)) = 3.
        assert_eq!(
            border.outside_border_damage(Vector3::new(21.0, 0.0, 0.0), &box_at(21.0)),
            Some(3.0)
        );
        border.set_damage_per_block(0.0);
        assert_eq!(
            border.outside_border_damage(Vector3::new(21.0, 0.0, 0.0), &box_at(21.0)),
            None
        );
    }

    #[tokio::test]
    async fn max_world_size_limits_worldborder_set_and_center()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::command::CommandSender;
        use crate::entity::ai::test_support;
        use lodatium_data::dimension::Dimension;

        let folder = tempfile::tempdir()?;
        let server = test_support::server_with(&folder, |cfg| {
            cfg.world.max_world_size = 500;
        })
        .await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        assert_eq!(world.worldborder.lock().unwrap().new_diameter, 1000.0);

        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        assert!(
            dispatcher
                .execute_input("worldborder set 1001", &source)
                .is_err()
        );
        dispatcher
            .execute_input("worldborder set 900", &source)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(world.worldborder.lock().unwrap().new_diameter, 900.0);
        dispatcher
            .execute_input("worldborder set 1000", &source)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(world.worldborder.lock().unwrap().new_diameter, 1000.0);
        assert!(
            dispatcher
                .execute_input("worldborder center 501 0", &source)
                .is_err()
        );
        dispatcher
            .execute_input("worldborder center 500.0 0", &source)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(world.worldborder.lock().unwrap().center_x, 500.0);
        Ok(())
    }
}
