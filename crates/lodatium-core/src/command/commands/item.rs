use lodatium_data::command_registry::context_key_set;
use lodatium_data::data_component_impl::EquipmentSlot;
use lodatium_data::translation;
use lodatium_inventory::Inventory;
use lodatium_inventory::player::player_inventory::PlayerInventory;
use lodatium_inventory::screen_handler::InventoryPlayer;
use lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use lodatium_protocol::java::client::play::CSetContainerSlot;
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;
use lodatium_util::text::hover::HoverEvent;

use crate::command::argument_builder::{
    ArgumentBuilder, RequiredArgumentBuilder, argument, command, literal,
};
use crate::command::argument_types::argument_type::JavaClientArgumentType;
use crate::command::argument_types::client_parsed::{ClientParsed, IdStringArgumentType};
use crate::command::argument_types::coordinates::block_pos::BlockPosArgumentType;
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::argument_types::item::ItemStackArgumentType;
use crate::command::argument_types::slot::SlotArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::{CommandErrorType, LiteralCommandErrorType};
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;

const DESCRIPTION: &str = "Modifies items in block or entity inventories.";
const PERMISSION: &str = "minecraft:command.item";

const ERROR_NOT_CONTAINER: CommandErrorType<3> = CommandErrorType::new(
    translation::java::COMMANDS_ITEM_TARGET_NOT_A_CONTAINER,
    translation::java::COMMANDS_ITEM_TARGET_NOT_A_CONTAINER,
);

const ERROR_NO_SUCH_SLOT: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_ITEM_TARGET_NO_SUCH_SLOT,
    translation::java::COMMANDS_ITEM_TARGET_NO_SUCH_SLOT,
);

const ERROR_SOURCE_NOT_CONTAINER: CommandErrorType<3> = CommandErrorType::new(
    translation::java::COMMANDS_ITEM_SOURCE_NOT_A_CONTAINER,
    translation::java::COMMANDS_ITEM_SOURCE_NOT_A_CONTAINER,
);
const ERROR_SOURCE_NO_SUCH_SLOT: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_ITEM_SOURCE_NO_SUCH_SLOT_UNNAMED,
    translation::java::COMMANDS_ITEM_SOURCE_NO_SUCH_SLOT_UNNAMED,
);
const ERROR_UNKNOWN_MODIFIER: LiteralCommandErrorType =
    LiteralCommandErrorType::new("Unknown or invalid item modifier");

fn player_inventory_slot(inventory: &PlayerInventory, mojang_slot: usize) -> Option<usize> {
    if mojang_slot == 98 {
        Some(inventory.get_selected_slot() as usize)
    } else if mojang_slot == 99 {
        Some(40)
    } else if mojang_slot == 100 {
        Some(36)
    } else if mojang_slot == 101 {
        Some(37)
    } else if mojang_slot == 102 {
        Some(38)
    } else if mojang_slot == 103 {
        Some(39)
    } else if mojang_slot <= 35 {
        Some(mojang_slot)
    } else {
        None
    }
}

const fn living_equipment_slot(mojang_slot: usize) -> Option<EquipmentSlot> {
    match mojang_slot {
        98 => Some(EquipmentSlot::MAIN_HAND),
        99 => Some(EquipmentSlot::OFF_HAND),
        100 => Some(EquipmentSlot::FEET),
        101 => Some(EquipmentSlot::LEGS),
        102 => Some(EquipmentSlot::CHEST),
        103 => Some(EquipmentSlot::HEAD),
        105 => Some(EquipmentSlot::BODY),
        106 => Some(EquipmentSlot::SADDLE),
        _ => None,
    }
}

fn read_block_slot(
    world: &crate::world::World,
    pos: &lodatium_util::math::position::BlockPos,
    slot: usize,
) -> Result<
    lodatium_data::item_stack::ItemStack,
    crate::command::errors::command_syntax_error::CommandSyntaxError,
> {
    let block_entity = world.get_block_entity(pos).ok_or_else(|| {
        ERROR_SOURCE_NOT_CONTAINER.create_without_context(
            TextComponent::text(pos.0.x.to_string()),
            TextComponent::text(pos.0.y.to_string()),
            TextComponent::text(pos.0.z.to_string()),
        )
    })?;
    let inventory = block_entity.get_inventory().ok_or_else(|| {
        ERROR_SOURCE_NOT_CONTAINER.create_without_context(
            TextComponent::text(pos.0.x.to_string()),
            TextComponent::text(pos.0.y.to_string()),
            TextComponent::text(pos.0.z.to_string()),
        )
    })?;
    if slot >= inventory.size() {
        return Err(
            ERROR_SOURCE_NO_SUCH_SLOT.create_without_context(TextComponent::text(slot.to_string()))
        );
    }
    Ok(inventory.get_stack(slot))
}

/// Reads the item currently occupying a Mojang slot index on an entity or player.
pub fn read_entity_slot(
    target: &std::sync::Arc<dyn crate::entity::EntityBase>,
    mojang_slot: usize,
) -> Option<lodatium_data::item_stack::ItemStack> {
    if let Some(player) = target.get_player() {
        if (200..=226).contains(&mojang_slot) {
            let ender_slot = mojang_slot - 200;
            return (ender_slot < player.ender_chest_inventory.size())
                .then(|| player.ender_chest_inventory.get_stack(ender_slot));
        }
        let inventory = player.inventory();
        let slot = player_inventory_slot(inventory, mojang_slot)?;
        return (slot < inventory.size()).then(|| inventory.get_stack(slot));
    }
    if let Some(living) = target.get_living_entity()
        && let Some(eq_slot) = living_equipment_slot(mojang_slot)
    {
        return Some(
            living
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&eq_slot),
        );
    }
    None
}

pub const fn player_inventory_to_container_slot(slot: usize) -> Option<i16> {
    match slot {
        0..=8 => Some((36 + slot) as i16),
        9..=35 => Some(slot as i16),
        36 => Some(8),
        37 => Some(7),
        38 => Some(6),
        39 => Some(5),
        40 => Some(45),
        _ => None,
    }
}

fn write_entity_slot(
    target: &std::sync::Arc<dyn crate::entity::EntityBase>,
    mojang_slot: usize,
    item_stack: &lodatium_data::item_stack::ItemStack,
) -> bool {
    if let Some(player) = target.get_player() {
        if let Some(player_arc) = player.world().get_player_by_uuid(player.gameprofile.id) {
            if (200..=226).contains(&mojang_slot) {
                let ender_slot = mojang_slot - 200;
                if ender_slot < player.ender_chest_inventory.size() {
                    player_arc
                        .ender_chest_inventory
                        .set_stack(ender_slot, item_stack.clone());
                    return true;
                }
                return false;
            }
            let inventory = player.inventory();
            if let Some(slot) = player_inventory_slot(inventory, mojang_slot)
                && slot < inventory.size()
            {
                player_arc.inventory().set_stack(slot, item_stack.clone());
                if let Some(container_slot) = player_inventory_to_container_slot(slot) {
                    let stack_serializer = ItemStackSerializer::from(item_stack.clone());
                    let packet = CSetContainerSlot::new(0, 0, container_slot, &stack_serializer);
                    player_arc.enqueue_slot_packet(&packet, None, 0);
                }
                let eq_slot = if slot == 36 {
                    Some(EquipmentSlot::FEET)
                } else if slot == 37 {
                    Some(EquipmentSlot::LEGS)
                } else if slot == 38 {
                    Some(EquipmentSlot::CHEST)
                } else if slot == 39 {
                    Some(EquipmentSlot::HEAD)
                } else if slot == 40 {
                    Some(EquipmentSlot::OFF_HAND)
                } else if slot == inventory.get_selected_slot() as usize {
                    Some(EquipmentSlot::MAIN_HAND)
                } else {
                    None
                };
                if let Some(eq) = eq_slot {
                    player
                        .living_entity
                        .send_equipment_changes(&[(eq, item_stack.clone())]);
                }
                return true;
            }
        }
        return false;
    }
    if let Some(living) = target.get_living_entity() {
        if let Some(eq) = living_equipment_slot(mojang_slot) {
            living
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .put(&eq, item_stack.clone());
            living.send_equipment_changes(&[(eq, item_stack.clone())]);
            return true;
        }
        if target
            .get_mob()
            .is_some_and(|mob| mob.set_inventory_slot(mojang_slot, item_stack.clone()))
        {
            return true;
        }
    }
    false
}

fn item_display(stack: &lodatium_data::item_stack::ItemStack) -> TextComponent {
    let item_name = stack.item.registry_key;
    TextComponent::text("[")
        .add_child(stack.translated_name())
        .add_child(TextComponent::text("]"))
        .hover_event(HoverEvent::ShowItem {
            id: item_name.to_string().into(),
            count: Some(i32::from(stack.item_count)),
            components: None,
        })
}

#[derive(Clone, Copy)]
enum ItemSourceKind {
    Block,
    Entity,
}

fn read_source_stack(
    context: &CommandContext,
    source_kind: ItemSourceKind,
    has_modifier: bool,
) -> Result<
    lodatium_data::item_stack::ItemStack,
    crate::command::errors::command_syntax_error::CommandSyntaxError,
> {
    let world = context.source.world();
    let source_slot = SlotArgumentType::get(context, "sourceSlot")?;
    let (mut stack, src_entity, src_pos) = match source_kind {
        ItemSourceKind::Block => {
            let pos = BlockPosArgumentType::get_loaded_block_pos(context, "source")?;
            let stack = read_block_slot(world, &pos, source_slot)?;
            (stack, None, pos.to_centered_f64())
        }
        ItemSourceKind::Entity => {
            let source_entity = EntityArgumentType::get_entity(context, "source")?;
            let stack = read_entity_slot(&source_entity, source_slot).ok_or_else(|| {
                ERROR_SOURCE_NO_SUCH_SLOT
                    .create_without_context(TextComponent::text(source_slot.to_string()))
            })?;
            let pos = source_entity.get_entity().pos.load();
            (stack, Some(source_entity), pos)
        }
    };
    if has_modifier {
        let modifier_id = IdStringArgumentType::get(context, "modifier")?;
        let world_time = world.level_time.lock().map_or(0, |t| t.world_age as u64);
        let params = crate::world::loot::LootContextParameters {
            world: Some(world),
            this_entity: src_entity.as_deref(),
            position: Some(src_pos),
            world_time,
            ..Default::default()
        };
        crate::world::loot::apply_item_modifier_by_id(&mut stack, modifier_id, &params)
            .map_err(|_| ERROR_UNKNOWN_MODIFIER.create_without_context())?;
    }
    Ok(stack)
}

struct BlockReplaceFromExecutor {
    source_kind: ItemSourceKind,
    has_modifier: bool,
}

impl CommandExecutor for BlockReplaceFromExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let world = context.source.world();
        let pos = BlockPosArgumentType::get_loaded_block_pos(context, "target")?;
        let slot = SlotArgumentType::get(context, "slots")?;
        let stack = read_source_stack(context, self.source_kind, self.has_modifier)?;

        let block_entity = world.get_block_entity(&pos).ok_or_else(|| {
            ERROR_NOT_CONTAINER.create_without_context(
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
            )
        })?;
        let inventory = block_entity.get_inventory().ok_or_else(|| {
            ERROR_NOT_CONTAINER.create_without_context(
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
            )
        })?;
        if slot >= inventory.size() {
            return Err(
                ERROR_NO_SUCH_SLOT.create_without_context(TextComponent::text(slot.to_string()))
            );
        }
        inventory.set_stack(slot, stack.clone());
        let msg = TextComponent::translate_cross(
            translation::java::COMMANDS_ITEM_BLOCK_SET_SUCCESS,
            translation::java::COMMANDS_ITEM_BLOCK_SET_SUCCESS,
            [
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
                item_display(&stack),
            ],
        );
        context.source.send_feedback(msg, true);
        Ok(1)
    }
}

struct EntityReplaceFromExecutor {
    source_kind: ItemSourceKind,
    has_modifier: bool,
}

impl CommandExecutor for EntityReplaceFromExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let targets = EntityArgumentType::get_entities(context, "target")?;
        let mojang_slot = SlotArgumentType::get(context, "slots")?;
        let stack = read_source_stack(context, self.source_kind, self.has_modifier)?;
        let mut modified_count = 0;
        for target in &targets {
            if write_entity_slot(target, mojang_slot, &stack) {
                modified_count += 1;
            }
        }
        if modified_count == 0 {
            return Err(ERROR_NO_SUCH_SLOT
                .create_without_context(TextComponent::text(mojang_slot.to_string())));
        }
        let msg = if targets.len() == 1 {
            TextComponent::translate_cross(
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_SINGLE,
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_SINGLE,
                [targets[0].as_ref().get_display_name(), item_display(&stack)],
            )
        } else {
            TextComponent::translate_cross(
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_MULTIPLE,
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_MULTIPLE,
                [
                    TextComponent::text(modified_count.to_string()),
                    item_display(&stack),
                ],
            )
        };
        context.source.send_feedback(msg, true);
        Ok(modified_count)
    }
}

fn modifier_argument() -> RequiredArgumentBuilder {
    argument(
        "modifier",
        ClientParsed::new(
            IdStringArgumentType,
            JavaClientArgumentType::LootModifier {
                context: context_key_set::COMMAND_MODIFIER,
            },
        ),
    )
    .suggests(ItemModifierSuggestionProvider)
}

fn slot_source_argument() -> RequiredArgumentBuilder {
    argument(
        "sourceSlot",
        ClientParsed::new(
            SlotArgumentType,
            JavaClientArgumentType::SlotSource {
                context: context_key_set::COMMAND_SLOT_SOURCE,
            },
        ),
    )
}

fn block_from_node() -> crate::command::argument_builder::LiteralArgumentBuilder {
    literal("from")
        .then(
            literal("block").then(
                argument("source", BlockPosArgumentType).then(
                    slot_source_argument()
                        .executes(BlockReplaceFromExecutor {
                            source_kind: ItemSourceKind::Block,
                            has_modifier: false,
                        })
                        .then(modifier_argument().executes(BlockReplaceFromExecutor {
                            source_kind: ItemSourceKind::Block,
                            has_modifier: true,
                        })),
                ),
            ),
        )
        .then(
            literal("entity").then(
                argument("source", EntityArgumentType::Entity).then(
                    slot_source_argument()
                        .executes(BlockReplaceFromExecutor {
                            source_kind: ItemSourceKind::Entity,
                            has_modifier: false,
                        })
                        .then(modifier_argument().executes(BlockReplaceFromExecutor {
                            source_kind: ItemSourceKind::Entity,
                            has_modifier: true,
                        })),
                ),
            ),
        )
}

fn entity_from_node() -> crate::command::argument_builder::LiteralArgumentBuilder {
    literal("from")
        .then(
            literal("block").then(
                argument("source", BlockPosArgumentType).then(
                    slot_source_argument()
                        .executes(EntityReplaceFromExecutor {
                            source_kind: ItemSourceKind::Block,
                            has_modifier: false,
                        })
                        .then(modifier_argument().executes(EntityReplaceFromExecutor {
                            source_kind: ItemSourceKind::Block,
                            has_modifier: true,
                        })),
                ),
            ),
        )
        .then(
            literal("entity").then(
                argument("source", EntityArgumentType::Entity).then(
                    slot_source_argument()
                        .executes(EntityReplaceFromExecutor {
                            source_kind: ItemSourceKind::Entity,
                            has_modifier: false,
                        })
                        .then(modifier_argument().executes(EntityReplaceFromExecutor {
                            source_kind: ItemSourceKind::Entity,
                            has_modifier: true,
                        })),
                ),
            ),
        )
}

struct ItemModifierSuggestionProvider;

impl SuggestionProvider for ItemModifierSuggestionProvider {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        for id in context.server().datapack_manager.get_item_modifier_ids() {
            builder = builder.suggest(id);
        }
        builder.build()
    }
}

struct BlockModifyExecutor;

impl CommandExecutor for BlockModifyExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let world = context.source.world();
        let pos = BlockPosArgumentType::get_loaded_block_pos(context, "target")?;
        let slot = SlotArgumentType::get(context, "slots")?;
        let modifier_id = IdStringArgumentType::get(context, "modifier")?;

        let block_entity = world.get_block_entity(&pos).ok_or_else(|| {
            ERROR_NOT_CONTAINER.create_without_context(
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
            )
        })?;

        let inventory = block_entity.get_inventory().ok_or_else(|| {
            ERROR_NOT_CONTAINER.create_without_context(
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
            )
        })?;

        if slot >= inventory.size() {
            return Err(
                ERROR_NO_SUCH_SLOT.create_without_context(TextComponent::text(slot.to_string()))
            );
        }

        let mut stack = inventory.get_stack(slot);
        let world_time = world.level_time.lock().map_or(0, |t| t.world_age as u64);
        let params = crate::world::loot::LootContextParameters {
            world: Some(world),
            this_entity: context.source.entity.as_deref(),
            position: Some(pos.to_centered_f64()),
            world_time,
            ..Default::default()
        };
        crate::world::loot::apply_item_modifier_by_id(&mut stack, modifier_id, &params)
            .map_err(|_| ERROR_UNKNOWN_MODIFIER.create_without_context())?;

        inventory.set_stack(slot, stack.clone());
        let item_name = stack.item.registry_key;
        let msg = TextComponent::translate_cross(
            translation::java::COMMANDS_ITEM_BLOCK_SET_SUCCESS,
            translation::java::COMMANDS_ITEM_BLOCK_SET_SUCCESS,
            [
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
                TextComponent::text("[")
                    .add_child(stack.translated_name())
                    .add_child(TextComponent::text("]"))
                    .hover_event(HoverEvent::ShowItem {
                        id: item_name.to_string().into(),
                        count: Some(i32::from(stack.item_count)),
                        components: None,
                    }),
            ],
        );
        context.source.send_feedback(msg, true);
        Ok(1)
    }
}

struct EntityModifyExecutor;

impl CommandExecutor for EntityModifyExecutor {
    #[expect(clippy::too_many_lines)]
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let targets = EntityArgumentType::get_entities(context, "target")?;
        let mojang_slot = SlotArgumentType::get(context, "slots")?;
        let modifier_id = IdStringArgumentType::get(context, "modifier")?;
        let world = context.source.world();
        let world_time = world.level_time.lock().map_or(0, |t| t.world_age as u64);

        let mut modified_count = 0;
        let mut last_stack = None;

        for target in &targets {
            let params = crate::world::loot::LootContextParameters {
                world: Some(world),
                this_entity: Some(target.as_ref()),
                position: Some(target.get_entity().pos.load()),
                world_time,
                ..Default::default()
            };
            if let Some(player) = target.get_player() {
                if let Some(player_arc) = player.world().get_player_by_uuid(player.gameprofile.id) {
                    if (200..=226).contains(&mojang_slot) {
                        let ender_slot = mojang_slot - 200;
                        if ender_slot < player.ender_chest_inventory.size() {
                            let mut stack = player_arc.ender_chest_inventory.get_stack(ender_slot);
                            crate::world::loot::apply_item_modifier_by_id(
                                &mut stack,
                                modifier_id,
                                &params,
                            )
                            .map_err(|_| ERROR_UNKNOWN_MODIFIER.create_without_context())?;
                            player_arc
                                .ender_chest_inventory
                                .set_stack(ender_slot, stack.clone());
                            last_stack = Some(stack);
                            modified_count += 1;
                        }
                    } else {
                        let inventory = player.inventory();
                        let mapped_slot = if mojang_slot == 98 {
                            Some(inventory.get_selected_slot() as usize)
                        } else if mojang_slot == 99 {
                            Some(40)
                        } else if mojang_slot == 100 {
                            Some(36)
                        } else if mojang_slot == 101 {
                            Some(37)
                        } else if mojang_slot == 102 {
                            Some(38)
                        } else if mojang_slot == 103 {
                            Some(39)
                        } else if mojang_slot <= 35 {
                            Some(mojang_slot)
                        } else {
                            None
                        };

                        if let Some(slot) = mapped_slot {
                            let mut stack = inventory.get_stack(slot);
                            crate::world::loot::apply_item_modifier_by_id(
                                &mut stack,
                                modifier_id,
                                &params,
                            )
                            .map_err(|_| ERROR_UNKNOWN_MODIFIER.create_without_context())?;
                            inventory.set_stack(slot, stack.clone());
                            if let Some(container_slot) = player_inventory_to_container_slot(slot) {
                                let serializer = ItemStackSerializer::from(stack.clone());
                                let packet =
                                    CSetContainerSlot::new(0, 0, container_slot, &serializer);
                                player_arc.enqueue_slot_packet(&packet, None, 0);
                            }
                            let eq_slot = if slot == 36 {
                                Some(EquipmentSlot::FEET)
                            } else if slot == 37 {
                                Some(EquipmentSlot::LEGS)
                            } else if slot == 38 {
                                Some(EquipmentSlot::CHEST)
                            } else if slot == 39 {
                                Some(EquipmentSlot::HEAD)
                            } else if slot == 40 {
                                Some(EquipmentSlot::OFF_HAND)
                            } else if slot == inventory.get_selected_slot() as usize {
                                Some(EquipmentSlot::MAIN_HAND)
                            } else {
                                None
                            };
                            if let Some(eq) = eq_slot {
                                player
                                    .living_entity
                                    .send_equipment_changes(&[(eq, stack.clone())]);
                            }
                            last_stack = Some(stack);
                            modified_count += 1;
                        }
                    }
                }
            } else if let Some(living) = target.get_living_entity() {
                let eq_slot = match mojang_slot {
                    98 => Some(EquipmentSlot::MAIN_HAND),
                    99 => Some(EquipmentSlot::OFF_HAND),
                    100 => Some(EquipmentSlot::FEET),
                    101 => Some(EquipmentSlot::LEGS),
                    102 => Some(EquipmentSlot::CHEST),
                    103 => Some(EquipmentSlot::HEAD),
                    105 => Some(EquipmentSlot::BODY),
                    106 => Some(EquipmentSlot::SADDLE),
                    _ => None,
                };
                if let Some(eq_slot) = eq_slot {
                    let mut stack = living
                        .entity_equipment
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .get(&eq_slot);
                    crate::world::loot::apply_item_modifier_by_id(&mut stack, modifier_id, &params)
                        .map_err(|_| ERROR_UNKNOWN_MODIFIER.create_without_context())?;
                    living
                        .entity_equipment
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .put(&eq_slot, stack.clone());
                    living.send_equipment_changes(&[(eq_slot, stack.clone())]);
                    last_stack = Some(stack);
                    modified_count += 1;
                }
            }
        }

        if modified_count == 0 {
            return Err(ERROR_NO_SUCH_SLOT
                .create_without_context(TextComponent::text(mojang_slot.to_string())));
        }

        if let Some(stack) = last_stack {
            let item_name = stack.item.registry_key;
            let msg = if targets.len() == 1 {
                TextComponent::translate_cross(
                    translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_SINGLE,
                    translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_SINGLE,
                    [
                        targets[0].as_ref().get_display_name(),
                        TextComponent::text("[")
                            .add_child(stack.translated_name())
                            .add_child(TextComponent::text("]"))
                            .hover_event(HoverEvent::ShowItem {
                                id: item_name.to_string().into(),
                                count: Some(i32::from(stack.item_count)),
                                components: None,
                            }),
                    ],
                )
            } else {
                TextComponent::translate_cross(
                    translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_MULTIPLE,
                    translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_MULTIPLE,
                    [
                        TextComponent::text(modified_count.to_string()),
                        TextComponent::text("[")
                            .add_child(stack.translated_name())
                            .add_child(TextComponent::text("]"))
                            .hover_event(HoverEvent::ShowItem {
                                id: item_name.to_string().into(),
                                count: Some(i32::from(stack.item_count)),
                                components: None,
                            }),
                    ],
                )
            };
            context.source.send_feedback(msg, true);
        }

        Ok(modified_count)
    }
}

struct BlockReplaceExecutor {
    has_count: bool,
}

impl CommandExecutor for BlockReplaceExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let world = context.source.world();
        let pos = BlockPosArgumentType::get_loaded_block_pos(context, "target")?;
        let slot = SlotArgumentType::get(context, "slots")?;
        let parsed_stack = ItemStackArgumentType::get(context, "item")?;
        let item = parsed_stack.item;
        let count = if self.has_count {
            IntegerArgumentType::get(context, "count")?
        } else {
            1
        };

        let block_entity = world.get_block_entity(&pos).ok_or_else(|| {
            ERROR_NOT_CONTAINER.create_without_context(
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
            )
        })?;

        let inventory = block_entity.get_inventory().ok_or_else(|| {
            ERROR_NOT_CONTAINER.create_without_context(
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
            )
        })?;

        if slot >= inventory.size() {
            return Err(
                ERROR_NO_SUCH_SLOT.create_without_context(TextComponent::text(slot.to_string()))
            );
        }

        let mut item_stack = parsed_stack.clone();
        item_stack.item_count = count as u8;
        inventory.set_stack(slot, item_stack);

        let item_name = item.registry_key;
        let msg = TextComponent::translate_cross(
            translation::java::COMMANDS_ITEM_BLOCK_SET_SUCCESS,
            translation::java::COMMANDS_ITEM_BLOCK_SET_SUCCESS,
            [
                TextComponent::text(pos.0.x.to_string()),
                TextComponent::text(pos.0.y.to_string()),
                TextComponent::text(pos.0.z.to_string()),
                TextComponent::text("[")
                    .add_child(parsed_stack.translated_name())
                    .add_child(TextComponent::text("]"))
                    .hover_event(HoverEvent::ShowItem {
                        id: item_name.to_string().into(),
                        count: Some(count),
                        components: None,
                    }),
            ],
        );
        context.source.send_feedback(msg, true);

        Ok(1)
    }
}

struct EntityReplaceExecutor {
    has_count: bool,
}

impl CommandExecutor for EntityReplaceExecutor {
    #[expect(clippy::too_many_lines)]
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let targets = EntityArgumentType::get_entities(context, "target")?;
        let mojang_slot = SlotArgumentType::get(context, "slots")?;
        let parsed_stack = ItemStackArgumentType::get(context, "item")?;
        let item = parsed_stack.item;
        let count = if self.has_count {
            IntegerArgumentType::get(context, "count")?
        } else {
            1
        };

        let mut modified_count = 0;
        let mut item_stack = parsed_stack.clone();
        item_stack.item_count = count as u8;

        for target in &targets {
            if let Some(player) = target.get_player() {
                if let Some(player_arc) = player.world().get_player_by_uuid(player.gameprofile.id) {
                    if (200..=226).contains(&mojang_slot) {
                        let ender_slot = mojang_slot - 200;
                        if ender_slot < player.ender_chest_inventory.size() {
                            player_arc
                                .ender_chest_inventory
                                .set_stack(ender_slot, item_stack.clone());
                            modified_count += 1;
                        }
                    } else {
                        let inventory = player.inventory();
                        let mapped_slot = if mojang_slot == 98 {
                            Some(inventory.get_selected_slot() as usize)
                        } else if mojang_slot == 99 {
                            Some(40)
                        } else if mojang_slot == 100 {
                            Some(36)
                        } else if mojang_slot == 101 {
                            Some(37)
                        } else if mojang_slot == 102 {
                            Some(38)
                        } else if mojang_slot == 103 {
                            Some(39)
                        } else if mojang_slot <= 35 {
                            Some(mojang_slot)
                        } else {
                            None
                        };

                        if let Some(slot) = mapped_slot
                            && slot < inventory.size()
                        {
                            player_arc.inventory().set_stack(slot, item_stack.clone());

                            if let Some(container_slot) = player_inventory_to_container_slot(slot) {
                                let stack_serializer =
                                    ItemStackSerializer::from(item_stack.clone());
                                let packet =
                                    CSetContainerSlot::new(0, 0, container_slot, &stack_serializer);
                                player_arc.enqueue_slot_packet(&packet, None, 0);
                            }

                            let eq_slot = if slot == 36 {
                                Some(EquipmentSlot::FEET)
                            } else if slot == 37 {
                                Some(EquipmentSlot::LEGS)
                            } else if slot == 38 {
                                Some(EquipmentSlot::CHEST)
                            } else if slot == 39 {
                                Some(EquipmentSlot::HEAD)
                            } else if slot == 40 {
                                Some(EquipmentSlot::OFF_HAND)
                            } else if slot == inventory.get_selected_slot() as usize {
                                Some(EquipmentSlot::MAIN_HAND)
                            } else {
                                None
                            };

                            if let Some(eq) = eq_slot {
                                player
                                    .living_entity
                                    .send_equipment_changes(&[(eq, item_stack.clone())]);
                            }

                            modified_count += 1;
                        }
                    }
                }
            } else if let Some(living) = target.get_living_entity() {
                let mapped_eq = if mojang_slot == 98 {
                    Some(EquipmentSlot::MAIN_HAND)
                } else if mojang_slot == 99 {
                    Some(EquipmentSlot::OFF_HAND)
                } else if mojang_slot == 100 {
                    Some(EquipmentSlot::FEET)
                } else if mojang_slot == 101 {
                    Some(EquipmentSlot::LEGS)
                } else if mojang_slot == 102 {
                    Some(EquipmentSlot::CHEST)
                } else if mojang_slot == 103 {
                    Some(EquipmentSlot::HEAD)
                } else if mojang_slot == 105 {
                    Some(EquipmentSlot::BODY)
                } else if mojang_slot == 106 {
                    Some(EquipmentSlot::SADDLE)
                } else {
                    None
                };

                if let Some(eq) = mapped_eq {
                    living
                        .entity_equipment
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .put(&eq, item_stack.clone());
                    living.send_equipment_changes(&[(eq, item_stack.clone())]);
                    modified_count += 1;
                } else if target
                    .get_mob()
                    .is_some_and(|mob| mob.set_inventory_slot(mojang_slot, item_stack.clone()))
                {
                    modified_count += 1;
                }
            }
        }

        if modified_count == 0 {
            return Err(ERROR_NO_SUCH_SLOT
                .create_without_context(TextComponent::text(mojang_slot.to_string())));
        }

        let item_name = item.registry_key;
        let msg = if targets.len() == 1 {
            TextComponent::translate_cross(
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_SINGLE,
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_SINGLE,
                [
                    targets[0].as_ref().get_display_name(),
                    TextComponent::text("[")
                        .add_child(parsed_stack.translated_name())
                        .add_child(TextComponent::text("]"))
                        .hover_event(HoverEvent::ShowItem {
                            id: item_name.to_string().into(),
                            count: Some(count),
                            components: None,
                        }),
                ],
            )
        } else {
            TextComponent::translate_cross(
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_MULTIPLE,
                translation::java::COMMANDS_ITEM_ENTITY_SET_SUCCESS_MULTIPLE,
                [
                    TextComponent::text(modified_count.to_string()),
                    TextComponent::text("[")
                        .add_child(parsed_stack.translated_name())
                        .add_child(TextComponent::text("]"))
                        .hover_event(HoverEvent::ShowItem {
                            id: item_name.to_string().into(),
                            count: Some(count),
                            components: None,
                        }),
                ],
            )
        };
        context.source.send_feedback(msg, true);

        Ok(modified_count)
    }
}

fn block_item_node() -> RequiredArgumentBuilder {
    argument("item", ItemStackArgumentType)
        .executes(BlockReplaceExecutor { has_count: false })
        .then(
            argument("count", IntegerArgumentType::new(1, 99))
                .executes(BlockReplaceExecutor { has_count: true }),
        )
}

fn entity_item_node() -> RequiredArgumentBuilder {
    argument("item", ItemStackArgumentType)
        .executes(EntityReplaceExecutor { has_count: false })
        .then(
            argument("count", IntegerArgumentType::new(1, 99))
                .executes(EntityReplaceExecutor { has_count: true }),
        )
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    let block_node = literal("block").then(
        argument("target", BlockPosArgumentType).then(
            argument(
                "slots",
                ClientParsed::new(
                    SlotArgumentType,
                    JavaClientArgumentType::SlotSource {
                        context: context_key_set::COMMAND_SLOT_SOURCE,
                    },
                ),
            )
            .then(literal("with").then(block_item_node()))
            .then(block_from_node()),
        ),
    );

    let entity_node = literal("entity").then(
        argument("target", EntityArgumentType::Entities).then(
            argument(
                "slots",
                ClientParsed::new(
                    SlotArgumentType,
                    JavaClientArgumentType::SlotSource {
                        context: context_key_set::COMMAND_SLOT_SOURCE,
                    },
                ),
            )
            .then(literal("with").then(entity_item_node()))
            .then(entity_from_node()),
        ),
    );

    let modify_block_node = literal("block").then(
        argument("target", BlockPosArgumentType).then(
            argument(
                "slots",
                ClientParsed::new(
                    SlotArgumentType,
                    JavaClientArgumentType::SlotSource {
                        context: context_key_set::COMMAND_SLOT_SOURCE,
                    },
                ),
            )
            .then(
                argument(
                    "modifier",
                    ClientParsed::new(
                        IdStringArgumentType,
                        JavaClientArgumentType::LootModifier {
                            context: context_key_set::COMMAND_MODIFIER,
                        },
                    ),
                )
                .suggests(ItemModifierSuggestionProvider)
                .executes(BlockModifyExecutor),
            ),
        ),
    );

    let modify_entity_node = literal("entity").then(
        argument("target", EntityArgumentType::Entities).then(
            argument(
                "slots",
                ClientParsed::new(
                    SlotArgumentType,
                    JavaClientArgumentType::SlotSource {
                        context: context_key_set::COMMAND_SLOT_SOURCE,
                    },
                ),
            )
            .then(
                argument(
                    "modifier",
                    ClientParsed::new(
                        IdStringArgumentType,
                        JavaClientArgumentType::LootModifier {
                            context: context_key_set::COMMAND_MODIFIER,
                        },
                    ),
                )
                .suggests(ItemModifierSuggestionProvider)
                .executes(EntityModifyExecutor),
            ),
        ),
    );

    dispatcher.register(
        command("item", DESCRIPTION)
            .requires(PERMISSION)
            .then(literal("replace").then(block_node).then(entity_node))
            .then(
                literal("modify")
                    .then(modify_block_node)
                    .then(modify_entity_node),
            ),
    );
}

#[cfg(test)]
mod tests {
    use crate::block::entities::BlockEntity;
    use crate::block::entities::chest::ChestBlockEntity;
    use crate::command::CommandSender;
    use crate::entity::ai::test_support;
    use lodatium_data::{Block, dimension::Dimension, item::Item, item_stack::ItemStack};
    use lodatium_inventory::Inventory;
    use lodatium_util::math::position::BlockPos;
    use lodatium_world::chunk::ChunkData;
    use lodatium_world::world::BlockFlags;
    use std::sync::Arc;

    #[tokio::test]
    async fn item_replace_from_copies_between_blocks_and_entities()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let pos = BlockPos::new(0, 64, 0);
        let chunk_pos = pos.chunk_position();
        world
            .level
            .loaded_chunks
            .insert(chunk_pos, ChunkData::empty_sync(chunk_pos.x, chunk_pos.y));
        world.set_block_state(&pos, Block::CHEST.default_state.id, BlockFlags::empty());
        let chest = Arc::new(ChestBlockEntity::new(pos));
        let inv = Arc::clone(&chest).get_inventory().expect("chest inventory");
        world.add_block_entity(chest);

        let (src, _p1) = test_support::java_sound_recipient(&server, &world, "ItemSrc")?;
        let (dst, _p2) = test_support::java_sound_recipient(&server, &world, "ItemDst")?;
        src.inventory()
            .set_stack(0, ItemStack::new(5, &Item::DIAMOND));
        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();

        assert_eq!(
            dispatcher
                .execute_input(
                    "item replace block 0 64 0 container.0 from entity ItemSrc hotbar.0",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert_eq!(inv.get_stack(0).item.id, Item::DIAMOND.id);
        assert_eq!(inv.get_stack(0).item_count, 5);

        assert_eq!(
            dispatcher
                .execute_input(
                    "item replace entity ItemDst hotbar.0 from block 0 64 0 container.0",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert_eq!(dst.inventory().get_stack(0).item.id, Item::DIAMOND.id);
        assert_eq!(dst.inventory().get_stack(0).item_count, 5);

        assert_eq!(
            dispatcher
                .execute_input(
                    "item replace entity ItemDst hotbar.1 from entity ItemSrc hotbar.0",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert_eq!(dst.inventory().get_stack(1).item.id, Item::DIAMOND.id);

        assert!(
            dispatcher
                .execute_input(
                    "item replace block 0 64 0 container.1 from entity ItemSrc hotbar.0 test:missing",
                    &source,
                )
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn player_inventory_to_container_slot_maps_window_zero_slots() {
        assert_eq!(super::player_inventory_to_container_slot(0), Some(36));
        assert_eq!(super::player_inventory_to_container_slot(8), Some(44));
        assert_eq!(super::player_inventory_to_container_slot(9), Some(9));
        assert_eq!(super::player_inventory_to_container_slot(35), Some(35));
        assert_eq!(super::player_inventory_to_container_slot(36), Some(8));
        assert_eq!(super::player_inventory_to_container_slot(37), Some(7));
        assert_eq!(super::player_inventory_to_container_slot(38), Some(6));
        assert_eq!(super::player_inventory_to_container_slot(39), Some(5));
        assert_eq!(super::player_inventory_to_container_slot(40), Some(45));
        assert_eq!(super::player_inventory_to_container_slot(41), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn item_replace_hotbar_sends_mapped_container_slot()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::command::CommandSender;
        use crate::entity::ai::test_support::{
            java_sound_recipient, read_java_packets_through_marker, server as test_server,
        };
        use lodatium_data::{dimension::Dimension, item::Item, item_stack::ItemStack};
        use lodatium_protocol::{
            MultiVersionJavaPacket,
            java::client::play::{CKeepAlive, CSetContainerSlot},
            java::packet_decoder::TCPNetworkDecoder,
            ser::NetworkReadExt,
        };
        use lodatium_util::version::JavaMinecraftVersion;

        let folder = tempfile::tempdir()?;
        let server = test_server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, peer) = java_sound_recipient(&server, &world, "SlotSyncTest")?;
        let client = player.client.java().ok_or("missing java client")?;
        let version = JavaMinecraftVersion::V_26_4;

        player
            .inventory()
            .set_stack(0, ItemStack::new(5, &Item::DIAMOND));
        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        assert_eq!(
            dispatcher
                .execute_input(
                    "item replace entity SlotSyncTest hotbar.8 from entity SlotSyncTest hotbar.0",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert_eq!(player.inventory().get_stack(8).item.id, Item::DIAMOND.id);
        assert_eq!(player.inventory().get_stack(8).item_count, 5);

        client.try_enqueue_packet_data_unobserved(client.serialize_packet(&CKeepAlive::new(91))?);
        let mut decoder = TCPNetworkDecoder::new(tokio::io::BufReader::new(peer));
        let packets = read_java_packets_through_marker(&mut decoder, version, 91).await?;
        let mut slots = Vec::new();
        for pkt in packets
            .iter()
            .filter(|p| p.id == CSetContainerSlot::to_id(version))
        {
            let mut buf = pkt.payload.as_ref();
            let window_id = buf.get_container_id(&version)?.0;
            let _state_id = buf.get_var_int()?;
            let slot = buf.get_i16_be()?;
            slots.push((window_id, slot));
        }
        assert!(
            slots.contains(&(0, 44)),
            "expected window 0 slot 44 for hotbar.8, got {slots:?}"
        );
        assert!(
            !slots.contains(&(0, 8)),
            "unexpected raw inventory index 8 in container slot packets: {slots:?}"
        );
        server.shutdown().await;
        Ok(())
    }
}
