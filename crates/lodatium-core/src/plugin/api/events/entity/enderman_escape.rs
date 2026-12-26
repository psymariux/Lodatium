use lodatium_macros::{Event, cancellable};

/// An event that occurs when an enderman is about to teleport away.
#[cancellable]
#[derive(Event, Clone)]
pub struct EndermanEscapeEvent {
    pub entity_id: i32,
    pub reason: String,
}

impl EndermanEscapeEvent {
    #[must_use]
    pub const fn new(entity_id: i32, reason: String) -> Self {
        Self {
            entity_id,
            reason,
            cancelled: false,
        }
    }
}
