use lodatium_data::item_stack::ItemStack;
use lodatium_macros::Event;

/// An event that occurs when the equipment of a living entity changes.
#[derive(Event, Clone)]
pub struct EntityEquipmentChangedEvent {
    pub entity_id: i32,
    pub slot: String,
    pub old_item: ItemStack,
    pub new_item: ItemStack,
}

impl EntityEquipmentChangedEvent {
    #[must_use]
    pub const fn new(
        entity_id: i32,
        slot: String,
        old_item: ItemStack,
        new_item: ItemStack,
    ) -> Self {
        Self {
            entity_id,
            slot,
            old_item,
            new_item,
        }
    }
}
