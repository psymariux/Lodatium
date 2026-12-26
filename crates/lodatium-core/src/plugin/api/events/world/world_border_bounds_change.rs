use crate::world::World;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when the size of a world border is about to change.
#[cancellable]
#[derive(Event, Clone)]
pub struct WorldBorderBoundsChangeEvent {
    pub world: Arc<World>,
    pub old_size: f64,
    pub new_size: f64,
    pub duration_ms: u64,
}

impl WorldBorderBoundsChangeEvent {
    #[must_use]
    pub const fn new(world: Arc<World>, old_size: f64, new_size: f64, duration_ms: u64) -> Self {
        Self {
            world,
            old_size,
            new_size,
            duration_ms,
            cancelled: false,
        }
    }
}
