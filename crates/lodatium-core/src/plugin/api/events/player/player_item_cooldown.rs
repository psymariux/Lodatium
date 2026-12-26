use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when an item cooldown is about to start for a player.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerItemCooldownEvent {
    pub player: Arc<Player>,
    /// Registry name of the item or cooldown group.
    pub item: String,
    pub cooldown_ticks: i32,
}

impl PlayerItemCooldownEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, item: String, cooldown_ticks: i32) -> Self {
        Self {
            player,
            item,
            cooldown_ticks,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerItemCooldownEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
