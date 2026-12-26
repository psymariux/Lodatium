use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player completes a trade with a villager.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerTradeEvent {
    pub player: Arc<Player>,
    pub villager_id: i32,
    pub recipe_index: i32,
    pub reward_exp: bool,
    pub increase_uses: bool,
}

impl PlayerTradeEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        villager_id: i32,
        recipe_index: i32,
        reward_exp: bool,
        increase_uses: bool,
    ) -> Self {
        Self {
            player,
            villager_id,
            recipe_index,
            reward_exp,
            increase_uses,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerTradeEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
