use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player uses pick block on an entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerPickEntityEvent {
    pub player: Arc<Player>,
    pub entity_id: i32,
    pub include_data: bool,
    pub target_slot: i32,
    pub source_slot: i32,
}

impl PlayerPickEntityEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        entity_id: i32,
        include_data: bool,
        target_slot: i32,
        source_slot: i32,
    ) -> Self {
        Self {
            player,
            entity_id,
            include_data,
            target_slot,
            source_slot,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerPickEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
