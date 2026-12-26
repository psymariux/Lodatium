use lodatium_macros::{Event, cancellable};

/// An event that occurs when an Ender Dragon changes its phase.
///
/// Phases are `circling`, `strafing`, `landing_approach`, `landing`, `taking_off`,
/// `sit_breathing`, `sit_scanning`, `sit_attacking`, `charging`, `dying` and `hovering`.
/// Cancelling keeps the current phase. `new_phase` may be changed to any of them.
#[cancellable]
#[derive(Event, Clone)]
pub struct EnderDragonChangePhaseEvent {
    /// The ID of the Ender Dragon.
    pub entity_id: i32,

    /// The current dragon phase.
    pub current_phase: String,

    /// The new dragon phase.
    pub new_phase: String,
}
