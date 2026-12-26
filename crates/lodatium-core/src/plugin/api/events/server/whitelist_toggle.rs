use lodatium_macros::Event;

/// An event that occurs when the whitelist is turned on or off.
#[derive(Event, Clone)]
pub struct WhitelistToggleEvent {
    pub enabled: bool,
}

impl WhitelistToggleEvent {
    #[must_use]
    pub const fn new(enabled: bool) -> Self {
        Self { enabled }
    }
}
