use crate::world::World;
use lodatium_macros::{Event, cancellable};
use std::sync::Arc;

/// An event that occurs when a game rule is about to change.
#[cancellable]
#[derive(Event, Clone)]
pub struct WorldGameRuleChangeEvent {
    pub world: Arc<World>,
    pub rule: String,
    pub value: String,
    pub sender_name: Option<String>,
}

impl WorldGameRuleChangeEvent {
    #[must_use]
    pub const fn new(
        world: Arc<World>,
        rule: String,
        value: String,
        sender_name: Option<String>,
    ) -> Self {
        Self {
            world,
            rule,
            value,
            sender_name,
            cancelled: false,
        }
    }
}
