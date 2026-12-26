use super::PlayerEvent;
use crate::entity::player::Player;
use crate::world::World;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a player uses shears on a block.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerShearBlockEvent {
    pub player: Arc<Player>,
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub item: ItemStack,
    pub drops: Vec<ItemStack>,
}

impl PlayerShearBlockEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        block_pos: BlockPos,
        world: Arc<World>,
        item: ItemStack,
        drops: Vec<ItemStack>,
    ) -> Self {
        Self {
            player,
            block_pos,
            world,
            item,
            drops,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerShearBlockEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
