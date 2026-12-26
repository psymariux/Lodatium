use crate::world::World;
use lodatium_macros::Event;
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a beacon loses its beam or is broken.
#[derive(Event, Clone)]
pub struct BeaconDeactivatedEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
}

impl BeaconDeactivatedEvent {
    #[must_use]
    pub const fn new(block_pos: BlockPos, world: Arc<World>) -> Self {
        Self { block_pos, world }
    }
}
