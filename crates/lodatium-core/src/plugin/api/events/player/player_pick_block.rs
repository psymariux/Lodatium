use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a player uses pick block on a block.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerPickBlockEvent {
    pub player: Arc<Player>,
    pub block_pos: BlockPos,
    pub include_data: bool,
    pub target_slot: i32,
    pub source_slot: i32,
}

impl PlayerPickBlockEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        block_pos: BlockPos,
        include_data: bool,
        target_slot: i32,
        source_slot: i32,
    ) -> Self {
        Self {
            player,
            block_pos,
            include_data,
            target_slot,
            source_slot,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerPickBlockEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
