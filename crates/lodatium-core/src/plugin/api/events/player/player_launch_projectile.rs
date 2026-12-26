use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player throws or shoots a projectile from an item.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerLaunchProjectileEvent {
    pub player: Arc<Player>,
    pub item: ItemStack,
    pub projectile_id: i32,
}

impl PlayerLaunchProjectileEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, item: ItemStack, projectile_id: i32) -> Self {
        Self {
            player,
            item,
            projectile_id,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerLaunchProjectileEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
