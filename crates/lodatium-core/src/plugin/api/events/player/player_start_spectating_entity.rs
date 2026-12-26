use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a spectator starts watching through an entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerStartSpectatingEntityEvent {
    pub player: Arc<Player>,
    pub current_target_id: i32,
    pub new_target_id: i32,
}

impl PlayerStartSpectatingEntityEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, current_target_id: i32, new_target_id: i32) -> Self {
        Self {
            player,
            current_target_id,
            new_target_id,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerStartSpectatingEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
