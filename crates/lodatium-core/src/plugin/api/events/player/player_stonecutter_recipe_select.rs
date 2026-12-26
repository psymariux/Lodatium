use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player selects a recipe in a stonecutter.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerStonecutterRecipeSelectEvent {
    pub player: Arc<Player>,
    pub recipe: String,
}

impl PlayerStonecutterRecipeSelectEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, recipe: String) -> Self {
        Self {
            player,
            recipe,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerStonecutterRecipeSelectEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
