use lodatium_macros::{Event, cancellable};

use super::entity_target::TargetReason;

/// An event that occurs when an entity targets a living entity.
///
/// Fired after `EntityTargetEvent`, also when the target is dropped (`target_id` is `None`).
/// Cancelling keeps the old target. `target_id` may be changed to any living entity.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityTargetLivingEntityEvent {
    /// The ID of the targeting entity.
    pub entity_id: i32,

    /// The ID of the target living entity, if any.
    pub target_id: Option<i32>,

    /// The targeting reason, a `TargetReason` in snake case such as `closest_player`.
    pub reason: String,
}

impl EntityTargetLivingEntityEvent {
    #[must_use]
    pub fn new(entity_id: i32, target_id: Option<i32>, reason: TargetReason) -> Self {
        let reason = match reason {
            TargetReason::ClosestPlayer => "closest_player",
            TargetReason::ClosestEntity => "closest_entity",
            TargetReason::RandomTarget => "random_target",
            TargetReason::TargetAttackedEntity => "target_attacked_entity",
            TargetReason::TargetAttackedNearbyEntity => "target_attacked_nearby_entity",
            TargetReason::TargetAttackedOwner => "target_attacked_owner",
            TargetReason::OwnerAttackedTarget => "owner_attacked_target",
            TargetReason::PigZombieTarget => "pig_zombie_target",
            TargetReason::Angry => "angry",
            TargetReason::ForgotTarget => "forgot_target",
            TargetReason::Fleeing => "fleeing",
            TargetReason::Unknown => "unknown",
        };
        Self {
            entity_id,
            target_id,
            reason: reason.to_string(),
            cancelled: false,
        }
    }
}
