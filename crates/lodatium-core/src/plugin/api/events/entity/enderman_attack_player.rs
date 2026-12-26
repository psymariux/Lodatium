use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when an enderman is about to become angry at a player.
#[cancellable]
#[derive(Event, Clone)]
pub struct EndermanAttackPlayerEvent {
    pub entity_id: i32,
    pub player: Arc<Player>,
}

impl EndermanAttackPlayerEvent {
    #[must_use]
    pub const fn new(entity_id: i32, player: Arc<Player>) -> Self {
        Self {
            entity_id,
            player,
            cancelled: false,
        }
    }
}
