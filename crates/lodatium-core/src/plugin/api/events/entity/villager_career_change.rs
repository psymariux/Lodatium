use lodatium_macros::{Event, cancellable};

/// An event that occurs when a villager changes its profession.
///
/// `reason` is `employed` or `losing_job`. Cancelling keeps the old profession.
/// `profession` may be changed to another profession's name, such as `farmer`.
#[cancellable]
#[derive(Event, Clone)]
pub struct VillagerCareerChangeEvent {
    /// The ID of the villager entity.
    pub entity_id: i32,

    /// The new profession name.
    pub profession: String,

    /// The reason for the change.
    pub reason: String,
}
