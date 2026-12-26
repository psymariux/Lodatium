use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::Event;
use lodatium_util::math::vector3::Vector3;
use std::sync::Arc;

/// An event that occurs when the server rejects a player's movement.
#[derive(Event, Clone)]
pub struct PlayerFailMoveEvent {
    pub player: Arc<Player>,
    pub from: Vector3<f64>,
    pub to: Vector3<f64>,
    pub reason: String,
}

impl PlayerFailMoveEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        from: Vector3<f64>,
        to: Vector3<f64>,
        reason: String,
    ) -> Self {
        Self {
            player,
            from,
            to,
            reason,
        }
    }
}

impl PlayerEvent for PlayerFailMoveEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
