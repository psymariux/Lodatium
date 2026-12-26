use super::PlayerEvent;
use crate::entity::player::Player;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a player left-clicks an entity, before the attack is applied.
#[cancellable]
#[derive(Event, Clone)]
pub struct PrePlayerAttackEntityEvent {
    pub player: Arc<Player>,
    pub entity_id: i32,
    /// Whether the target can be attacked.
    pub will_attack: bool,
}

impl PrePlayerAttackEntityEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, entity_id: i32, will_attack: bool) -> Self {
        Self {
            player,
            entity_id,
            will_attack,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PrePlayerAttackEntityEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
