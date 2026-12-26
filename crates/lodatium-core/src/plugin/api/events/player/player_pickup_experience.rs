use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player is about to collect an experience orb.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerPickupExperienceEvent {
    pub player: Arc<Player>,
    pub orb_id: i32,
    pub amount: i32,
}

impl PlayerPickupExperienceEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, orb_id: i32, amount: i32) -> Self {
        Self {
            player,
            orb_id,
            amount,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerPickupExperienceEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
