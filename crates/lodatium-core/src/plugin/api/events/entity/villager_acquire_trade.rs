use lodatium_macros::{Event, cancellable};

/// An event that occurs when a villager or wandering trader acquires a new trade.
///
/// Cancelling drops the offer. `recipe_index` is the slot it would take.
#[cancellable]
#[derive(Event, Clone)]
pub struct VillagerAcquireTradeEvent {
    /// The ID of the villager entity.
    pub entity_id: i32,

    /// The trade recipe index.
    pub recipe_index: i32,
}
