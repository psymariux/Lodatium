use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when an attack is about to disable a player's shield.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerShieldDisableEvent {
    pub player: Arc<Player>,
    pub damager_id: i32,
    pub cooldown_ticks: i32,
}

impl PlayerShieldDisableEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, damager_id: i32, cooldown_ticks: i32) -> Self {
        Self {
            player,
            damager_id,
            cooldown_ticks,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerShieldDisableEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
