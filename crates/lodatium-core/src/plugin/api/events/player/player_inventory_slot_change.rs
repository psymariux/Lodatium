use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when the content of a player's inventory slot changes.
#[derive(Event, Clone)]
pub struct PlayerInventorySlotChangeEvent {
    pub player: Arc<Player>,
    pub slot: i32,
    pub old_item: ItemStack,
    pub new_item: ItemStack,
}

impl PlayerInventorySlotChangeEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        slot: i32,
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

impl PlayerEvent for PlayerInventorySlotChangeEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
