use crate::world::World;
use lodatium_macros::Event;
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a beacon starts its beam.
#[derive(Event, Clone)]
pub struct BeaconActivatedEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
}

impl BeaconActivatedEvent {
    #[must_use]
    pub const fn new(block_pos: BlockPos, world: Arc<World>) -> Self {
        Self { block_pos, world }
    }
}
