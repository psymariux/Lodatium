use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::vector3::Vector3;
use std::sync::Arc;

/// An event that occurs when a creature is about to be created.
#[cancellable]
#[derive(Event, Clone)]
pub struct PreCreatureSpawnEvent {
    pub world: Arc<World>,
    pub position: Vector3<f64>,
    pub entity_type: String,
    pub reason: String,
}

impl PreCreatureSpawnEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        position: Vector3<f64>,
        entity_type: String,
        reason: String,
    ) -> Self {
        Self {
            world,
            position,
            entity_type,
            reason,
            cancelled: false,
        }
    }
}
