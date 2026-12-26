use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when a player is told to forget a chunk.
#[derive(Event, Clone)]
pub struct PlayerChunkUnloadEvent {
    pub player: Arc<Player>,
    pub chunk_x: i32,
    pub chunk_z: i32,
}

impl PlayerChunkUnloadEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, chunk_x: i32, chunk_z: i32) -> Self {
        Self {
            player,
            chunk_x,
            chunk_z,
        }
    }
}

impl PlayerEvent for PlayerChunkUnloadEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
