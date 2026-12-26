use lodatium_macros::Event;

/// An event that occurs when datapacks and other resources have been reloaded.
#[derive(Event, Clone)]
pub struct ServerResourcesReloadedEvent {
    pub cause: String,
}

impl ServerResourcesReloadedEvent {
    #[must_use]
    pub const fn new(cause: String) -> Self {
        Self { cause }
    }
}
