use lodatium_macros::{Event, cancellable};

/// An event that occurs when a creeper is ignited or calmed down.
#[cancellable]
#[derive(Event, Clone)]
pub struct CreeperIgniteEvent {
    pub entity_id: i32,
    pub ignited: bool,
}

impl CreeperIgniteEvent {
    #[must_use]
    pub const fn new(entity_id: i32, ignited: bool) -> Self {
        Self {
            entity_id,
            ignited,
            cancelled: false,
        }
    }
}
