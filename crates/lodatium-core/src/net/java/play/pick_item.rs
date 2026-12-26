#[allow(clippy::wildcard_imports)]
use super::*;
use crate::plugin::api::events::player::{
    player_pick_block::PlayerPickBlockEvent, player_pick_entity::PlayerPickEntityEvent,
};

impl JavaClient {
    pub fn handle_pick_item_from_block(
        &self,
        player: &Arc<Player>,
        pick_item: &SPickItemFromBlock,
    ) {
        if !player.can_interact_with_block_at(&pick_item.pos, 1.0) {
            return;
        }

        let world = player.world();
        let (block, state_id) = world.get_block_and_state_id(&pick_item.pos);

        if block.item_id == 0 {
            // Invalid block id (blocks such as tall seagrass)
            return;
        }

        let Some(item) = Item::from_id(block.item_id) else {
            return;
        };
        let mut stack = ItemStack::new(1, item);
        if player.gamemode.load() == GameMode::Creative && pick_item.include_data {
            if let Some(lodatium_block) = world.block_registry.get_lodatium_block(block.id) {
                lodatium_block.collect_pick_item_components(state_id, &mut stack);
            }
            if let Some(block_entity) = world.get_block_entity(&pick_item.pos) {
                let mut nbt = lodatium_nbt::compound::NbtCompound::new();
                block_entity.write_nbt(&mut nbt);
                block_entity.remove_components_from_tag(&mut nbt);
                if !nbt.is_empty() {
                    nbt.put_string("id", block_entity.resource_location().to_string());
                    stack.set_data_component(
                        lodatium_data::data_component_impl::BlockEntityDataImpl { nbt },
                    );
                }
                block_entity.collect_pick_item_components(&mut stack);
            }
        } else if block.has_block_entity()
            && let Some(entity) = world.get_block_entity(&pick_item.pos)
        {
            entity.collect_clone_item_components(&mut stack);
        }

        let (mut target, mut source) = pick_slots(player, &stack);
        if let Some(event) = player.plugin_event(|player| {
            PlayerPickBlockEvent::new(
                player,
                pick_item.pos,
                pick_item.include_data,
                target,
                source,
            )
        }) {
            if event.cancelled {
                return;
            }
            (target, source) = (event.target_slot, event.source_slot);
        }
        apply_pick(player, stack, target, source);
    }

    pub fn handle_pick_item_from_entity(
        &self,
        player: &Arc<Player>,
        pick_item: &SPickItemFromEntity,
    ) {
        let world = player.world();
        let Some(target) = world.get_entity_or_part(pick_item.id.0) else {
            return;
        };

        if !player.can_interact_with_entity(target.as_ref(), 3.0) {
            return;
        }

        if let Some(stack) = target.get_pick_result() {
            let (mut target_slot, mut source_slot) = pick_slots(player, &stack);
            if let Some(event) = player.plugin_event(|player| {
                PlayerPickEntityEvent::new(
                    player,
                    pick_item.id.0,
                    pick_item.include_data,
                    target_slot,
                    source_slot,
                )
            }) {
                if event.cancelled {
                    return;
                }
                (target_slot, source_slot) = (event.target_slot, event.source_slot);
            }
            apply_pick(player, stack, target_slot, source_slot);
        }
    }
}

/// The hotbar slot a picked `stack` goes to and the slot it comes from, -1 if not carried.
fn pick_slots(player: &Player, stack: &ItemStack) -> (i32, i32) {
    let inventory = player.inventory();
    let source = i32::from(inventory.get_slot_with_stack(stack));
    if usize::try_from(source).is_ok_and(PlayerInventory::is_valid_hotbar_index) {
        return (source, source);
    }
    // Vanilla `getSuitableHotbarSlot`: the first empty one from the selected slot on.
    let selected = usize::from(inventory.get_selected_slot());
    let target = (0..9)
        .map(|offset| (selected + offset) % 9)
        .find(|slot| inventory.get_slot(*slot).is_empty())
        .unwrap_or(selected);
    (target as i32, source)
}

/// Vanilla `tryPickItem`. The slots can come from a plugin.
fn apply_pick(player: &Player, stack: ItemStack, target: i32, source: i32) {
    let inventory = player.inventory();
    let target = usize::try_from(target)
        .ok()
        .filter(|slot| PlayerInventory::is_valid_hotbar_index(*slot))
        .unwrap_or_else(|| usize::from(inventory.get_selected_slot()));
    let source = usize::try_from(source)
        .ok()
        .filter(|slot| *slot < PlayerInventory::MAIN_SIZE);

    if source.is_some() || player.gamemode.load() == GameMode::Creative {
        inventory.set_selected_slot(target as u8);
        let mut main = inventory
            .main_inventory
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(source) = source {
            main.swap(target, source);
        } else {
            if !main[target].is_empty()
                && let Some(empty) = main.iter().position(ItemStack::is_empty)
            {
                main[empty] = main[target].clone();
            }
            main[target] = stack;
        }
    }

    player.try_send_client_packet(&CSetSelectedSlot::new(inventory.get_selected_slot() as i8));
    player
        .player_screen_handler
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .send_content_updates();
}
