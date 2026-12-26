use crate::world::World;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::Event;
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when an item is put into a composter by a block, such as a hopper.
#[derive(Event, Clone)]
pub struct CompostItemEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub item: ItemStack,
    pub will_raise_level: bool,
}

impl CompostItemEvent {
    #[must_use]
    pub const fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        item: ItemStack,
        will_raise_level: bool,
    ) -> Self {
        Self {
            block_pos,
            world,
            item,
            will_raise_level,
        }
    }
}
