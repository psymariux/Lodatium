use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player selects a pattern in a loom.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerLoomPatternSelectEvent {
    pub player: Arc<Player>,
    pub pattern: String,
}

impl PlayerLoomPatternSelectEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, pattern: String) -> Self {
        Self {
            player,
            pattern,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerLoomPatternSelectEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
