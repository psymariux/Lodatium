use lodatium_macros::{Event, cancellable};

/// An event that occurs when a villager's reputation changes for a player or attacker.
///
/// Fired for trades, cures, hits and kills, once per gossip type, not for decay or shared
/// gossip. `reputation_change` is weighted and may be changed, rounded to the type's weight.
#[cancellable]
#[derive(Event, Clone)]
pub struct VillagerReputationChangeEvent {
    /// Villager entity ID.
    pub entity_id: i32,
    /// Entity ID of the player or mob the villager judges.
    pub target_id: i32,
    /// Reputation change amount.
    pub reputation_change: i32,
}

impl VillagerReputationChangeEvent {
    #[must_use]
    pub const fn new(entity_id: i32, target_id: i32, reputation_change: i32) -> Self {
        Self {
            entity_id,
            target_id,
            reputation_change,
            cancelled: false,
        }
    }
}
