use lodatium_data::item_stack::ItemStack;
use lodatium_macros::{Event, cancellable};
use lodatium_util::Hand;

/// An event that occurs when an entity is about to load a crossbow.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityLoadCrossbowEvent {
    pub entity_id: i32,
    pub crossbow: ItemStack,
    pub hand: Hand,
    pub consume_item: bool,
}

impl EntityLoadCrossbowEvent {
    #[must_use]
    pub const fn new(entity_id: i32, crossbow: ItemStack, hand: Hand, consume_item: bool) -> Self {
        Self {
            entity_id,
            crossbow,
            hand,
            consume_item,
            cancelled: false,
        }
    }
}
