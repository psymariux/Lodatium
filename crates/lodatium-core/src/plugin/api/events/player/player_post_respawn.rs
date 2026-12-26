use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::Event;
use lodatium_util::math::vector3::Vector3;
use std::sync::Arc;

/// An event that occurs when a player has finished respawning.
#[derive(Event, Clone)]
pub struct PlayerPostRespawnEvent {
    pub player: Arc<Player>,
    pub position: Vector3<f64>,
}

impl PlayerPostRespawnEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, position: Vector3<f64>) -> Self {
        Self { player, position }
    }
}

impl PlayerEvent for PlayerPostRespawnEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
