use lodatium_macros::{Event, cancellable};

/// An event that occurs when two experience orbs are about to merge.
#[cancellable]
#[derive(Event, Clone)]
pub struct ExperienceOrbMergeEvent {
    pub merge_target_id: i32,
    pub merge_source_id: i32,
}

impl ExperienceOrbMergeEvent {
    #[must_use]
    pub const fn new(merge_target_id: i32, merge_source_id: i32) -> Self {
        Self {
            merge_target_id,
            merge_source_id,
            cancelled: false,
        }
    }
}
