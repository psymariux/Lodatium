use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when the dragon egg appears after the Ender Dragon dies.
#[cancellable]
#[derive(Event, Clone)]
pub struct DragonEggFormEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
}

impl DragonEggFormEvent {
    #[must_use]
    pub const fn new(block_pos: BlockPos, world: Arc<World>) -> Self {
        Self {
            block_pos,
            world,
            cancelled: false,
        }
    }
}
