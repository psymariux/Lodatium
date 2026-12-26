use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a spectator stops watching through an entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerStopSpectatingEntityEvent {
    pub player: Arc<Player>,
    pub target_id: i32,
}

impl PlayerStopSpectatingEntityEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, target_id: i32) -> Self {
        Self {
            player,
            target_id,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerStopSpectatingEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
