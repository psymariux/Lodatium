use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a command stored on a sign is about to run.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerSignCommandPreprocessEvent {
    pub player: Arc<Player>,
    pub block_pos: BlockPos,
    pub command: String,
}

impl PlayerSignCommandPreprocessEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, block_pos: BlockPos, command: String) -> Self {
        Self {
            player,
            block_pos,
            command,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerSignCommandPreprocessEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
