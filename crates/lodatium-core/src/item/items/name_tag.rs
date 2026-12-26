use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::entity::EntityBase;
use crate::entity::player::Player;
use crate::item::{ItemBehaviour, ItemMetadata};
use crate::plugin::player::player_name_entity::PlayerNameEntityEvent;
use lodatium_data::data_component_impl::CustomNameImpl;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;

pub struct NameTagItem;

impl ItemMetadata for NameTagItem {
    fn ids() -> Box<[u16]> {
        [Item::NAME_TAG.id].into()
    }
}

impl ItemBehaviour for NameTagItem {
    fn use_on_entity(
        &self,
        item: &mut ItemStack,
        player: &Player,
        entity: Arc<dyn EntityBase>,
    ) -> bool {
        let raw_entity = entity.get_entity();
        if let Some(living) = entity.get_living_entity()
            && raw_entity.entity_type.saveable
            && living.entity.is_alive()
            && let Some(name) = item.get_data_component::<CustomNameImpl>()
        {
            let mut custom_name = name.name.clone();
            if let Some(server) = player.world().server.upgrade()
                && let Some(player) = server.get_player_by_uuid(player.gameprofile.id)
            {
                let event = PlayerNameEntityEvent {
                    player,
                    entity_id: raw_entity.entity_id,
                    name: custom_name,
                    cancelled: false,
                };
                let event = server.plugin_manager.fire_blocking(&server, event);
                if event.cancelled {
                    return false;
                }
                custom_name = event.name;
            }
            entity.set_custom_name(custom_name);
            if let Some(mob) = entity.get_mob() {
                mob.get_mob_entity()
                    .persistence_required
                    .store(true, Ordering::Relaxed);
            }
            item.decrement_unless_creative(player.gamemode.load(), 1);
            return true;
        }
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
