use lodatium_macros::Event;

/// An event that occurs when a thrown egg lands, whoever threw it.
#[derive(Event, Clone)]
pub struct ThrownEggHatchEvent {
    pub egg_id: i32,
    pub hatching: bool,
    pub num_hatches: u8,
    pub hatching_type: String,
}

impl ThrownEggHatchEvent {
    #[must_use]
    pub const fn new(egg_id: i32, hatching: bool, num_hatches: u8, hatching_type: String) -> Self {
        Self {
            egg_id,
            hatching,
            num_hatches,
            hatching_type,
        }
    }
}
