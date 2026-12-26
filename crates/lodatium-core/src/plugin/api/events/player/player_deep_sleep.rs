use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a sleeping player has slept long enough to count towards skipping the night.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerDeepSleepEvent {
    pub player: Arc<Player>,
}

impl PlayerDeepSleepEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>) -> Self {
        Self {
            player,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerDeepSleepEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
