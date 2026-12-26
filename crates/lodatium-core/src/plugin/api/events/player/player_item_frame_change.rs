use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player changes the content of an item frame.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerItemFrameChangeEvent {
    pub player: Arc<Player>,
    pub frame_id: i32,
    pub item: ItemStack,
    /// One of `place`, `remove` or `rotate`.
    pub action: String,
}

impl PlayerItemFrameChangeEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, frame_id: i32, item: ItemStack, action: String) -> Self {
        Self {
            player,
            frame_id,
            item,
            action,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerItemFrameChangeEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
