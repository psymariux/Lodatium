use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when the client reports that the world has loaded.
#[derive(Event, Clone)]
pub struct PlayerClientLoadedWorldEvent {
    pub player: Arc<Player>,
    /// The server stopped waiting instead.
    pub timeout: bool,
}

impl PlayerClientLoadedWorldEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, timeout: bool) -> Self {
        Self { player, timeout }
    }
}

impl PlayerEvent for PlayerClientLoadedWorldEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
