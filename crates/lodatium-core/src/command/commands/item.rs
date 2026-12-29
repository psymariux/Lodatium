use lodatium_data::command_registry::context_key_set;
use lodatium_data::data_component_impl::EquipmentSlot;
use lodatium_data::translation;
use lodatium_inventory::Inventory;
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

const ERROR_UNKNOWN_MODIFIER: LiteralCommandErrorType =
    LiteralCommandErrorType::new("Unknown or invalid item modifier");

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
        let mapped_slot = match mojang_slot {
            98 => Some(inventory.get_selected_slot() as usize),
            99 => Some(40),
            100 => Some(36),
            101 => Some(37),
            102 => Some(38),
            103 => Some(39),
            0..=35 => Some(mojang_slot),
            _ => None,
        };
        return mapped_slot.map(|slot| inventory.get_stack(slot));
    }
    let living = target.get_living_entity()?;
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
    }?;
    Some(
        living
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&eq_slot),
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
                            let container_slot = match slot {
                                0..=8 => (36 + slot) as i16,
                                9..=35 => slot as i16,
                                36 => 8,
                                37 => 7,
                                38 => 6,
                                39 => 5,
                                40 => 45,
                                _ => -1,
                            };
                            if container_slot >= 0 {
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

                            let stack_serializer = ItemStackSerializer::from(item_stack.clone());
                            let packet =
                                CSetContainerSlot::new(0, 0, slot as i16, &stack_serializer);
                            player_arc.enqueue_slot_packet(&packet, None, 0);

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
            .then(literal("with").then(block_item_node())),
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
            .then(literal("with").then(entity_item_node())),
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
