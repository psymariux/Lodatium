use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a player puts a plant in a flower pot or takes it out.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerFlowerPotManipulateEvent {
    pub player: Arc<Player>,
    pub block_pos: BlockPos,
    pub item: ItemStack,
    pub placing: bool,
}

impl PlayerFlowerPotManipulateEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        block_pos: BlockPos,
        item: ItemStack,
        placing: bool,
    ) -> Self {
        Self {
            player,
            block_pos,
            item,
            placing,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerFlowerPotManipulateEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
