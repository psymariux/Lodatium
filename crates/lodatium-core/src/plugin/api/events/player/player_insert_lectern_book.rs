use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a player puts a book on a lectern.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerInsertLecternBookEvent {
    pub player: Arc<Player>,
    pub block_pos: BlockPos,
    pub book: ItemStack,
}

impl PlayerInsertLecternBookEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, block_pos: BlockPos, book: ItemStack) -> Self {
        Self {
            player,
            block_pos,
            book,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerInsertLecternBookEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
