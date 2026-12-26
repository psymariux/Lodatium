use crate::world::World;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when the center of a world border is about to move.
#[cancellable]
#[derive(Event, Clone)]
pub struct WorldBorderCenterChangeEvent {
    pub world: Arc<World>,
    pub old_x: f64,
    pub old_z: f64,
    pub new_x: f64,
    pub new_z: f64,
}

impl WorldBorderCenterChangeEvent {
    #[must_use]
    pub const fn new(world: Arc<World>, old_x: f64, old_z: f64, new_x: f64, new_z: f64) -> Self {
        Self {
            world,
            old_x,
            old_z,
            new_x,
            new_z,
            cancelled: false,
        }
    }
}
