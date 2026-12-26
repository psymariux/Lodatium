use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when a player stops receiving an entity.
#[derive(Event, Clone)]
pub struct PlayerUntrackEntityEvent {
    pub player: Arc<Player>,
    pub entity_id: i32,
}

impl PlayerUntrackEntityEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, entity_id: i32) -> Self {
        Self { player, entity_id }
    }
}

impl PlayerEvent for PlayerUntrackEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
