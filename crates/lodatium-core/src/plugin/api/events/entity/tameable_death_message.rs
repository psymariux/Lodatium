use lodatium_macros::{Event, cancellable};
use lodatium_util::text::TextComponent;

/// An event that occurs when the death of a tamed entity is about to be told to its owner.
#[cancellable]
#[derive(Event, Clone)]
pub struct TameableDeathMessageEvent {
    pub entity_id: i32,
    pub death_message: TextComponent,
}

impl TameableDeathMessageEvent {
    #[must_use]
    pub const fn new(entity_id: i32, death_message: TextComponent) -> Self {
        Self {
            entity_id,
            death_message,
            cancelled: false,
        }
    }
}
