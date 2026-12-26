use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when an entity is about to be shown to a player.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerTrackEntityEvent {
    pub player: Arc<Player>,
    pub entity_id: i32,
}

impl PlayerTrackEntityEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, entity_id: i32) -> Self {
        Self {
            player,
            entity_id,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerTrackEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
