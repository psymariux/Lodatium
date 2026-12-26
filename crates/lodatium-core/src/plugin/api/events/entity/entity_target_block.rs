use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;

/// An event that occurs when an entity targets a block.
///
/// Fired when a goal picks a block to walk to. Cancelling drops it until the goal
/// searches again. `block_pos` may be changed.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityTargetBlockEvent {
    /// Entity ID.
    pub entity_id: i32,
    /// Targeted block position.
    pub block_pos: BlockPos,
}

impl EntityTargetBlockEvent {
    #[must_use]
    pub const fn new(entity_id: i32, block_pos: BlockPos) -> Self {
        Self {
            entity_id,
            block_pos,
            cancelled: false,
        }
    }
}
