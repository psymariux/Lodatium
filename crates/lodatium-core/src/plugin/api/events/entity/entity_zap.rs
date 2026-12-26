use lodatium_macros::{Event, cancellable};

/// An event that occurs when lightning is about to turn an entity into another one.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityZapEvent {
    pub entity_id: i32,
    pub lightning_id: i32,
    pub replacement_type: String,
}

impl EntityZapEvent {
    #[must_use]
    pub const fn new(entity_id: i32, lightning_id: i32, replacement_type: String) -> Self {
        Self {
            entity_id,
            lightning_id,
            replacement_type,
            cancelled: false,
        }
    }
}
