use lodatium_macros::{Event, cancellable};

/// An event that occurs when an entity other than a player jumps.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityJumpEvent {
    pub entity_id: i32,
}

impl EntityJumpEvent {
    #[must_use]
    pub const fn new(entity_id: i32) -> Self {
        Self {
            entity_id,
            cancelled: false,
        }
    }
}
