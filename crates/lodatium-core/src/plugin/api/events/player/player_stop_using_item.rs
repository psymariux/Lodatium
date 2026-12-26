use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when a player releases an item in use.
#[derive(Event, Clone)]
pub struct PlayerStopUsingItemEvent {
    pub player: Arc<Player>,
    pub item: ItemStack,
    pub ticks_held: i32,
}

impl PlayerStopUsingItemEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, item: ItemStack, ticks_held: i32) -> Self {
        Self {
            player,
            item,
            ticks_held,
        }
    }
}

impl PlayerEvent for PlayerStopUsingItemEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
