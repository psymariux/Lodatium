use crate::world::World;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when an entity puts an item into a composter.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityCompostItemEvent {
    pub entity_id: i32,
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub item: ItemStack,
    pub will_raise_level: bool,
}

impl EntityCompostItemEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        block_pos: BlockPos,
        world: Arc<World>,
        item: ItemStack,
        will_raise_level: bool,
    ) -> Self {
        Self {
            entity_id,
            block_pos,
            world,
            item,
            will_raise_level,
            cancelled: false,
        }
    }
}
