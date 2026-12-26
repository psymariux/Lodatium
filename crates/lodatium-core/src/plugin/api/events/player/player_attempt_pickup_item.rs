use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player touches a dropped item, whether or not it fits in the inventory.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerAttemptPickupItemEvent {
    pub player: Arc<Player>,
    pub item_entity_id: i32,
    /// How many items of the stack would stay on the ground.
    pub remaining: i32,
}

impl PlayerAttemptPickupItemEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, item_entity_id: i32, remaining: i32) -> Self {
        Self {
            player,
            item_entity_id,
            remaining,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerAttemptPickupItemEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
