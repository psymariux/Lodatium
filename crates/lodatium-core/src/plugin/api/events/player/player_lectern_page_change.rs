use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a player turns a page of a lectern book.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerLecternPageChangeEvent {
    pub player: Arc<Player>,
    pub block_pos: BlockPos,
    pub old_page: i32,
    pub new_page: i32,
}

impl PlayerLecternPageChangeEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        block_pos: BlockPos,
        old_page: i32,
        new_page: i32,
    ) -> Self {
        Self {
            player,
            block_pos,
            old_page,
            new_page,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerLecternPageChangeEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
