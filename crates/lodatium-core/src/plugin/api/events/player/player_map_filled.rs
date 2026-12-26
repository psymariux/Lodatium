use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when a player turns an empty map into a filled one.
#[derive(Event, Clone)]
pub struct PlayerMapFilledEvent {
    pub player: Arc<Player>,
    pub original_item: ItemStack,
    pub created_map: ItemStack,
}

impl PlayerMapFilledEvent {
    #[must_use]
    pub const fn new(
        player: Arc<Player>,
        original_item: ItemStack,
        created_map: ItemStack,
    ) -> Self {
        Self {
            player,
            original_item,
            created_map,
        }
    }
}

impl PlayerEvent for PlayerMapFilledEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
