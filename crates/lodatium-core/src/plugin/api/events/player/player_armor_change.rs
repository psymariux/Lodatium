use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when the item in one of a player's armor slots changes.
#[derive(Event, Clone)]
pub struct PlayerArmorChangeEvent {
    pub player: Arc<Player>,
    pub slot: String,
    pub old_item: ItemStack,
    pub new_item: ItemStack,
}

impl PlayerArmorChangeEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        slot: String,
        old_item: ItemStack,
        new_item: ItemStack,
    ) -> Self {
        Self {
            player,
            slot,
            old_item,
            new_item,
        }
    }
}

impl PlayerEvent for PlayerArmorChangeEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
