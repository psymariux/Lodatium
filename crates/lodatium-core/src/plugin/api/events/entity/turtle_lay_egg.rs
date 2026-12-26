use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;

/// An event that occurs when a turtle is about to lay eggs.
#[cancellable]
#[derive(Event, Clone)]
pub struct TurtleLayEggEvent {
    pub entity_id: i32,
    pub block_pos: BlockPos,
    pub egg_count: i32,
}

impl TurtleLayEggEvent {
    #[must_use]
    pub const fn new(entity_id: i32, block_pos: BlockPos, egg_count: i32) -> Self {
        Self {
            entity_id,
            block_pos,
            egg_count,
            cancelled: false,
        }
    }
}
