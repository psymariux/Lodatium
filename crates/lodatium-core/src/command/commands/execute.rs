#![allow(
    clippy::too_many_lines,
    clippy::collapsible_if,
    clippy::unnecessary_wraps,
    clippy::significant_drop_in_scrutinee,
    clippy::nonminimal_bool,
    clippy::if_not_else,
    clippy::explicit_auto_deref,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::match_same_arms,
    clippy::struct_excessive_bools
)]

use crate::command::argument_builder::{
    ArgumentBuilder, LiteralArgumentBuilder, RequiredArgumentBuilder, argument, command, literal,
};
use crate::command::argument_types::argument_type::{ArgumentType, JavaClientArgumentType};
use crate::command::argument_types::block_predicate::BlockPredicateArgumentType;
use crate::command::argument_types::client_parsed::{ClientParsed, IdStringArgumentType};
use crate::command::argument_types::coordinates::block_pos::BlockPosArgumentType;
use crate::command::argument_types::coordinates::rotation::RotationArgumentType;
use crate::command::argument_types::coordinates::swizzle::SwizzleArgumentType;
use crate::command::argument_types::coordinates::vec3::Vec3ArgumentType;
use crate::command::argument_types::core::double::DoubleArgumentType;
use crate::command::argument_types::core::string::StringArgumentType;
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::argument_types::entity_anchor::{EntityAnchorArgumentType, EntityAnchorExt};
use crate::command::argument_types::function::FunctionArgumentType;
use crate::command::argument_types::identifier::IdentifierArgumentType;
use crate::command::argument_types::item_predicate::ItemPredicateArgumentType;
use crate::command::argument_types::nbt_path::{NbtPath, NbtPathArgumentType};
use crate::command::argument_types::objective::{ObjectiveArgumentType, read_only_score_error};
use crate::command::argument_types::range::{FloatRangeArgumentType, IntRangeArgumentType};
use crate::command::argument_types::resource::{ENTITY_TYPE_ARGUMENT, ResourceArgument};
use crate::command::argument_types::resource_key::{
    BIOME_REGISTRY, DIMENSION_REGISTRY, ResourceKeyArgument,
};
use crate::command::argument_types::resource_or_tag::{ResourceOrTag, ResourceOrTagArgument};
use crate::command::argument_types::score_holder::{ResolvedScoreHolder, ScoreHolderArgumentType};
use crate::command::argument_types::slot::{SlotsArgumentType, UNKNOWN_SLOT_ERROR_TYPE};
use crate::command::commands::data::{
    BlockDataAccessor, DataAccessor, EntityDataAccessor, StorageDataAccessor,
};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::{
    ResultValueTaker, ReturnValue, ReturnValueCallable, ReturnValueCallback,
};
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::attached::{CommandNodeId, NodeId};
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::tree::Tree;
use crate::command::node::{
    CommandExecutor, CommandExecutorResult, RedirectModifier, RedirectModifierResult, Redirection,
};
use crate::command::snbt::SnbtParser;
use crate::command::string_reader::StringReader;
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::{Suggestions, SuggestionsBuilder};
use crate::entity::EntityBase;
use crate::entity::mob::spawn::{EntitySpawnReason, finalize_spawn};
use crate::entity::r#type::from_type;
use crate::world::World;
use crate::world::scoreboard::{Scoreboard, ScoreboardObjective, ScoreboardTarget};
use crate::world::stopwatches::Stopwatches;
use lodatium_data::command_registry::context_key_set;
use lodatium_data::data_component_impl::EquipmentSlot;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::slot_ranges::{SLOT_RANGE_ALL_NAMES, get_slot_range};
use lodatium_data::translation;
use lodatium_inventory::Inventory;
use lodatium_nbt::tag::NbtTag;
use lodatium_util::PermissionLvl;
use lodatium_util::identifier::Identifier;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector2::Vector2;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;
use std::sync::Arc;
use uuid::Uuid;

const DESCRIPTION: &str = "Execute a command with a modified context.";
const PERMISSION: &str = "minecraft:command.execute";

static ERROR_INVALID_DIMENSION: CommandErrorType<1> =
    CommandErrorType::new("argument.dimension.invalid", "argument.dimension.invalid");

const ERROR_CONDITIONAL_FAILED: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_EXECUTE_CONDITIONAL_FAIL,
    translation::java::COMMANDS_EXECUTE_CONDITIONAL_FAIL,
);

const ERROR_CONDITIONAL_FAILED_COUNT: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_EXECUTE_CONDITIONAL_FAIL_COUNT,
    translation::java::COMMANDS_EXECUTE_CONDITIONAL_FAIL_COUNT,
);

fn execute_as_modifier(context: &CommandContext) -> crate::command::node::RedirectModifierResult {
    let targets = EntityArgumentType::get_optional_entities(context, "targets")?;
    let mut sources = Vec::new();
    for target in targets {
        let mut source = context.source.as_ref().clone();
        let display_name = target.get_display_name();
        let name = target.get_name().get_text();
        source.entity = Some(target.clone());
        source.name = name;
        source.display_name = display_name;
        sources.push(Arc::new(source));
    }
    Ok(sources)
}

fn execute_at_modifier(context: &CommandContext) -> crate::command::node::RedirectModifierResult {
    let targets = EntityArgumentType::get_optional_entities(context, "targets")?;
    let mut sources = Vec::new();
    for target in targets {
        let entity = target.get_entity();
        let mut source = context.source.as_ref().clone();
        source.position = entity.pos.load();
        source.rotation = Vector2::new(entity.yaw.load(), entity.pitch.load());
        source.world = Some(entity.world.load().clone());
        sources.push(Arc::new(source));
    }
    Ok(sources)
}

fn execute_in_modifier(context: &CommandContext) -> crate::command::node::RedirectModifierResult {
    let dimension_key = ResourceKeyArgument::get_registry_key(
        context,
        "dimension",
        &Identifier::vanilla_static("dimension"),
        &ERROR_INVALID_DIMENSION,
    )?;
    let dimension_name = dimension_key.identifier.to_string();
    let server = context.server();
    let worlds = server.worlds.load();
    let target_world = worlds
        .iter()
        .find(|w| w.dimension.minecraft_name == dimension_name);

    target_world.map_or_else(
        || Err(ERROR_INVALID_DIMENSION.create_without_context(TextComponent::text(dimension_name))),
        |target_world| {
            let mut source = context.source.as_ref().clone();
            source.world = Some(target_world.clone());
            Ok(vec![Arc::new(source)])
        },
    )
}

fn execute_positioned_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = Vec3ArgumentType::get_vector3(context, "pos")?;
    let mut source = context.source.as_ref().clone();
    source.position = pos;
    Ok(vec![Arc::new(source)])
}

fn execute_positioned_as_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let targets = EntityArgumentType::get_optional_entities(context, "targets")?;
    let mut sources = Vec::new();
    for target in targets {
        let mut source = context.source.as_ref().clone();
        source.position = target.get_entity().pos.load();
        sources.push(Arc::new(source));
    }
    Ok(sources)
}

fn execute_positioned_over_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut source = context.source.as_ref().clone();
    let pos = source.position;
    let block_x = pos.x.floor() as i32;
    let block_z = pos.z.floor() as i32;

    if let Some(ref world) = source.world {
        let top_y = world.get_top_block(Vector2::new(block_x, block_z));
        source.position.y = (top_y + 1) as f64;
    }
    Ok(vec![Arc::new(source)])
}

fn execute_rotated_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let rot_coords = RotationArgumentType::get(context, "rot")?;
    let rot = rot_coords.rotation(&context.source);
    let mut source = context.source.as_ref().clone();
    source.rotation = rot;
    Ok(vec![Arc::new(source)])
}

fn execute_rotated_as_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let targets = EntityArgumentType::get_optional_entities(context, "targets")?;
    let mut sources = Vec::new();
    for target in targets {
        let entity = target.get_entity();
        let mut source = context.source.as_ref().clone();
        source.rotation = Vector2::new(entity.yaw.load(), entity.pitch.load());
        sources.push(Arc::new(source));
    }
    Ok(sources)
}

/// The number of matched entities, `None` when there is none.
fn count_entities(context: &CommandContext) -> Result<Option<i32>, CommandSyntaxError> {
    let targets = EntityArgumentType::get_optional_entities(context, "entities")?;
    Ok((!targets.is_empty()).then(|| i32::try_from(targets.len()).unwrap_or(i32::MAX)))
}

fn execute_if_entity_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if count_entities(context)?.is_some() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_entity_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if count_entities(context)?.is_none() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_align_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let swizzle = SwizzleArgumentType::get(context, "axes")?;
    let mut source = context.source.as_ref().clone();

    source.position = swizzle.align(source.position);

    Ok(vec![Arc::new(source)])
}

fn execute_anchored_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let anchor = EntityAnchorArgumentType::get(context, "anchor")?;
    let mut source = context.source.as_ref().clone();
    source.entity_anchor = anchor;
    Ok(vec![Arc::new(source)])
}

fn execute_facing_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = Vec3ArgumentType::get_vector3(context, "pos")?;
    let mut source = context.source.as_ref().clone();

    let dx = pos.x - source.position.x;
    let dy = pos.y - source.position.y;
    let dz = pos.z - source.position.z;

    let xz_dist = dx.hypot(dz);
    let yaw = (dz.atan2(dx).to_degrees() as f32) - 90.0;
    let pitch = -(dy.atan2(xz_dist).to_degrees() as f32);

    source.rotation = Vector2::new(yaw, pitch);
    Ok(vec![Arc::new(source)])
}

fn execute_facing_entity_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let targets = EntityArgumentType::get_optional_entities(context, "targets")?;
    let anchor = EntityAnchorArgumentType::get(context, "anchor")?;
    let mut sources = Vec::new();

    for target in targets {
        let target_pos = anchor.position_at_entity(target.get_entity());
        let mut source = context.source.as_ref().clone();

        let dx = target_pos.x - source.position.x;
        let dy = target_pos.y - source.position.y;
        let dz = target_pos.z - source.position.z;

        let xz_dist = dx.hypot(dz);
        let yaw = (dz.atan2(dx).to_degrees() as f32) - 90.0;
        let pitch = -(dy.atan2(xz_dist).to_degrees() as f32);

        source.rotation = Vector2::new(yaw, pitch);
        sources.push(Arc::new(source));
    }
    Ok(sources)
}

fn execute_if_block_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
    let expected = BlockPredicateArgumentType::get(context, "block")?;

    if let Some(ref world) = context.source.world {
        let state_id = world.get_block_state_id(&pos);
        if expected.test(state_id, || world.get_block_entity_nbt(&pos)) {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_unless_block_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
    let expected = BlockPredicateArgumentType::get(context, "block")?;

    if let Some(ref world) = context.source.world {
        let state_id = world.get_block_state_id(&pos);
        if !expected.test(state_id, || world.get_block_entity_nbt(&pos)) {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_if_loaded_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;

    if let Some(ref world) = context.source.world
        && world.is_loaded(&pos)
    {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_unless_loaded_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;

    if let Some(ref world) = context.source.world {
        if !world.is_loaded(&pos) {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_if_dimension_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let dimension_key = ResourceKeyArgument::get_registry_key(
        context,
        "dimension",
        &Identifier::vanilla_static("dimension"),
        &ERROR_INVALID_DIMENSION,
    )?;
    let dimension_name = dimension_key.identifier.to_string();

    if let Some(ref world) = context.source.world
        && world.dimension.minecraft_name == dimension_name
    {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_unless_dimension_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let dimension_key = ResourceKeyArgument::get_registry_key(
        context,
        "dimension",
        &Identifier::vanilla_static("dimension"),
        &ERROR_INVALID_DIMENSION,
    )?;
    let dimension_name = dimension_key.identifier.to_string();

    if let Some(ref world) = context.source.world {
        if world.dimension.minecraft_name != dimension_name {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_if_biome_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
    let biome_arg = context.get_argument::<ResourceOrTag>("biome")?.clone();

    if let Some(ref world) = context.source.world {
        let biome_id = world.get_biome_id(&pos);
        let targets = biome_arg.biome_ids();

        if targets.contains(&biome_id) {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_unless_biome_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
    let biome_arg = context.get_argument::<ResourceOrTag>("biome")?.clone();

    if let Some(ref world) = context.source.world {
        let biome_id = world.get_biome_id(&pos);
        let targets = biome_arg.biome_ids();

        if !targets.contains(&biome_id) {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn get_score_value(
    scoreboard: &Scoreboard,
    target: &str,
    objective: &str,
) -> Result<Option<i32>, CommandSyntaxError> {
    ObjectiveArgumentType::objective_or_error(scoreboard, objective)?;
    Ok(scoreboard
        .get_score(target, objective)
        .map(|score| score.value.0))
}

fn get_score(
    context: &CommandContext,
    target: &str,
    objective: &str,
) -> Result<Option<i32>, CommandSyntaxError> {
    let Some(world) = context.source.world.as_ref() else {
        return Ok(None);
    };
    let scoreboard = world
        .scoreboard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    get_score_value(&scoreboard, target, objective)
}

struct StoreScore {
    world: Arc<World>,
    targets: Vec<ResolvedScoreHolder>,
    objective: ScoreboardObjective,
    store_result: bool,
}

impl ReturnValueCallable for StoreScore {
    fn call(&self, result: ReturnValue) -> Result<(), CommandSyntaxError> {
        let value = stored_amount(result, self.store_result);
        let mut scoreboard = self
            .world
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_stored_score(
            &mut scoreboard,
            self.world.as_ref(),
            &self.targets,
            &self.objective,
            value,
        )
    }
}

fn stored_amount(result: ReturnValue, store_result: bool) -> i32 {
    if store_result {
        result.result_value()
    } else {
        i32::from(result.success_value())
    }
}

fn write_stored_score(
    scoreboard: &mut Scoreboard,
    target: &impl ScoreboardTarget,
    targets: &[ResolvedScoreHolder],
    objective: &ScoreboardObjective,
    value: i32,
) -> Result<(), CommandSyntaxError> {
    let active = scoreboard
        .get_objective(&objective.name)
        .filter(|active| objective.is_same(active));
    if objective.criterion.is_read_only() {
        if active.is_some()
            && let Some(holder) = targets.first()
        {
            scoreboard.create_score(&holder.name, &objective.name);
        }
        return Err(read_only_score_error());
    }
    let Some(active) = active else {
        // This scoreboard cannot retain vanilla's orphan scores, so ignore a same-name replacement.
        return Ok(());
    };

    // The command can change the holder's name or team before this callback runs.
    let auto_update = active.display_auto_update;
    for holder in targets {
        let display = holder
            .entity
            .as_ref()
            .filter(|_| auto_update)
            .map(|entity| {
                entity.get_display_name_with_team(scoreboard.get_entity_team(&holder.name))
            });
        scoreboard.set_score_value_with_display(
            target,
            &holder.name,
            &objective.name,
            value,
            display.as_ref(),
            false,
        );
    }
    Ok(())
}

fn store_score(context: &CommandContext, store_result: bool) -> RedirectModifierResult {
    let targets = ScoreHolderArgumentType::get_score_holders(context, "targets")?;
    let objective_name = ObjectiveArgumentType::get(context, "objective")?;
    let world = context.source.world().clone();
    let objective = {
        let scoreboard = world
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ObjectiveArgumentType::objective_or_error(&scoreboard, objective_name)?.clone()
    };

    let callback: ReturnValueCallback = Arc::new(StoreScore {
        world,
        targets,
        objective,
        store_result,
    });
    let source = context
        .source
        .as_ref()
        .clone()
        .merge_command_result_taker(&ResultValueTaker(vec![callback]));
    Ok(vec![Arc::new(source)])
}

fn score_store(store_result: bool) -> LiteralArgumentBuilder {
    literal("score").then(argument("targets", ScoreHolderArgumentType::Multiple).then(
        argument("objective", ObjectiveArgumentType).redirect_with_modifier(
            Redirection::Root,
            RedirectModifier::Custom(Arc::new(move |context| store_score(context, store_result))),
        ),
    ))
}

#[derive(Clone, Copy)]
enum NbtStoreType {
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
}

impl NbtStoreType {
    fn to_tag(self, value: i32, scale: f64) -> NbtTag {
        let scaled = f64::from(value) * scale;
        match self {
            Self::Byte => NbtTag::Byte(scaled as i8),
            Self::Short => NbtTag::Short(scaled as i16),
            Self::Int => NbtTag::Int(scaled as i32),
            Self::Long => NbtTag::Long(scaled as i64),
            Self::Float => NbtTag::Float(scaled as f32),
            Self::Double => NbtTag::Double(scaled),
        }
    }
}

#[derive(Clone, Copy)]
enum StoreTargetKind {
    Storage,
    Block,
    Entity,
}

struct StoreBossbar {
    server: Arc<crate::server::Server>,
    id: String,
    store_max: bool,
    store_result: bool,
}

impl ReturnValueCallable for StoreBossbar {
    fn call(&self, result: ReturnValue) -> Result<(), CommandSyntaxError> {
        let value = stored_amount(result, self.store_result);
        let mut bossbars = self
            .server
            .bossbars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = if self.store_max {
            bossbars.update_max(&self.server, self.id.clone(), value)
        } else {
            bossbars.update_value(&self.server, self.id.clone(), value)
        };
        Ok(())
    }
}

struct StoreNbt {
    accessor: Arc<dyn DataAccessor>,
    path: NbtPath,
    store_type: NbtStoreType,
    scale: f64,
    store_result: bool,
}

impl ReturnValueCallable for StoreNbt {
    fn call(&self, result: ReturnValue) -> Result<(), CommandSyntaxError> {
        let value = stored_amount(result, self.store_result);
        let tag = self.store_type.to_tag(value, self.scale);
        let Ok(nbt) = self.accessor.get_data() else {
            return Ok(());
        };
        let mut root = NbtTag::Compound(nbt);
        if self.path.set(&mut root, tag).is_ok()
            && let NbtTag::Compound(updated) = root
        {
            let _ = self.accessor.set_data(&updated);
        }
        Ok(())
    }
}

fn store_bossbar(
    context: &CommandContext,
    store_max: bool,
    store_result: bool,
) -> RedirectModifierResult {
    let id = IdentifierArgumentType::get(context, "id")?.to_string();
    let server = context.server().clone();
    let callback: ReturnValueCallback = Arc::new(StoreBossbar {
        server,
        id,
        store_max,
        store_result,
    });
    let source = context
        .source
        .as_ref()
        .clone()
        .merge_command_result_taker(&ResultValueTaker(vec![callback]));
    Ok(vec![Arc::new(source)])
}

fn store_nbt(
    context: &CommandContext,
    kind: StoreTargetKind,
    store_type: NbtStoreType,
    store_result: bool,
) -> RedirectModifierResult {
    let path = NbtPathArgumentType::get(context, "path")?.clone();
    let scale = DoubleArgumentType::get(context, "scale")?;
    let accessor: Arc<dyn DataAccessor> = match kind {
        StoreTargetKind::Storage => {
            let id = IdentifierArgumentType::get(context, "target")?.to_string();
            Arc::new(StorageDataAccessor::new(id, context.server().clone()))
        }
        StoreTargetKind::Block => {
            let pos = BlockPosArgumentType::get_loaded_block_pos(context, "targetPos")?;
            let world = context.source.world().clone();
            Arc::new(BlockDataAccessor::new(pos, world)?)
        }
        StoreTargetKind::Entity => {
            let entity = EntityArgumentType::get_entity(context, "target")?;
            Arc::new(EntityDataAccessor::new(entity))
        }
    };
    let callback: ReturnValueCallback = Arc::new(StoreNbt {
        accessor,
        path,
        store_type,
        scale,
        store_result,
    });
    let source = context
        .source
        .as_ref()
        .clone()
        .merge_command_result_taker(&ResultValueTaker(vec![callback]));
    Ok(vec![Arc::new(source)])
}

fn bossbar_store(store_result: bool) -> LiteralArgumentBuilder {
    literal("bossbar").then(
        argument("id", IdentifierArgumentType)
            .then(literal("value").redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(move |context| {
                    store_bossbar(context, false, store_result)
                })),
            ))
            .then(literal("max").redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(move |context| {
                    store_bossbar(context, true, store_result)
                })),
            )),
    )
}

fn nbt_store_branch(
    root: LiteralArgumentBuilder,
    target_arg: RequiredArgumentBuilder,
    kind: StoreTargetKind,
    store_result: bool,
) -> LiteralArgumentBuilder {
    let mut path_arg = argument("path", NbtPathArgumentType);
    for (name, store_type) in [
        ("byte", NbtStoreType::Byte),
        ("short", NbtStoreType::Short),
        ("int", NbtStoreType::Int),
        ("long", NbtStoreType::Long),
        ("float", NbtStoreType::Float),
        ("double", NbtStoreType::Double),
    ] {
        path_arg = path_arg.then(literal(name).then(
            argument("scale", DoubleArgumentType::any()).redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(move |context| {
                    store_nbt(context, kind, store_type, store_result)
                })),
            ),
        ));
    }
    root.then(target_arg.then(path_arg))
}

fn store_subcommands(mode: &'static str, store_result: bool) -> LiteralArgumentBuilder {
    literal(mode)
        .then(score_store(store_result))
        .then(bossbar_store(store_result))
        .then(nbt_store_branch(
            literal("storage"),
            argument("target", IdentifierArgumentType),
            StoreTargetKind::Storage,
            store_result,
        ))
        .then(nbt_store_branch(
            literal("block"),
            argument("targetPos", BlockPosArgumentType),
            StoreTargetKind::Block,
            store_result,
        ))
        .then(nbt_store_branch(
            literal("entity"),
            argument("target", EntityArgumentType::Entity),
            StoreTargetKind::Entity,
            store_result,
        ))
}

fn check_function_condition(
    context: &CommandContext,
    expected: bool,
) -> Result<bool, CommandSyntaxError> {
    let name = FunctionArgumentType::get(context, "name")?;
    let server = context.server();
    let result = server
        .datapack_manager
        .execute_function_with_args(server, &context.source, name, None)
        .map_err(|err| crate::command::commands::function::map_function_run_error(name, err))?;
    let passed = matches!(result.return_value, Some(ReturnValue::Success(v)) if v != 0);
    Ok(passed == expected)
}

fn execute_if_function_modifier(context: &CommandContext) -> RedirectModifierResult {
    if check_function_condition(context, true)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_function_modifier(context: &CommandContext) -> RedirectModifierResult {
    if check_function_condition(context, false)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn count_matching_items_block(context: &CommandContext) -> Result<Option<i32>, CommandSyntaxError> {
    let pos = BlockPosArgumentType::get_loaded_block_pos(context, "source")?;
    let slots = SlotsArgumentType::get(context, "slots")?;
    let predicate = ItemPredicateArgumentType::get(context, "item_modifier")?;
    let world = context.world();
    let Some(block_entity) = world.get_block_entity(&pos) else {
        return Ok(None);
    };
    let Some(inventory) = block_entity.get_inventory() else {
        return Ok(None);
    };
    let mut count = 0i32;
    for &slot in slots {
        if slot < inventory.size() {
            let stack = inventory.get_stack(slot);
            if !stack.is_empty() && predicate.test(&stack) {
                count += 1;
            }
        }
    }
    Ok((count > 0).then_some(count))
}

fn count_matching_items_entity(
    context: &CommandContext,
) -> Result<Option<i32>, CommandSyntaxError> {
    let entities = EntityArgumentType::get_optional_entities(context, "source")?;
    let slots = SlotsArgumentType::get(context, "slots")?;
    let predicate = ItemPredicateArgumentType::get(context, "item_modifier")?;
    let mut count = 0i32;
    for entity in &entities {
        for &slot in slots {
            if let Some(stack) = crate::command::commands::item::read_entity_slot(entity, slot)
                && !stack.is_empty()
                && predicate.test(&stack)
            {
                count += 1;
            }
        }
    }
    Ok((count > 0).then_some(count))
}

fn execute_if_items_block_modifier(context: &CommandContext) -> RedirectModifierResult {
    Ok(if count_matching_items_block(context)?.is_some() {
        vec![context.source.clone()]
    } else {
        vec![]
    })
}

fn execute_unless_items_block_modifier(context: &CommandContext) -> RedirectModifierResult {
    Ok(if count_matching_items_block(context)?.is_none() {
        vec![context.source.clone()]
    } else {
        vec![]
    })
}

fn execute_if_items_entity_modifier(context: &CommandContext) -> RedirectModifierResult {
    Ok(if count_matching_items_entity(context)?.is_some() {
        vec![context.source.clone()]
    } else {
        vec![]
    })
}

fn execute_unless_items_entity_modifier(context: &CommandContext) -> RedirectModifierResult {
    Ok(if count_matching_items_entity(context)?.is_none() {
        vec![context.source.clone()]
    } else {
        vec![]
    })
}

fn items_conditional_branch(expected: bool) -> LiteralArgumentBuilder {
    type ModifierFn = fn(&CommandContext) -> RedirectModifierResult;
    let (block_mod, entity_mod): (ModifierFn, ModifierFn) = if expected {
        (
            execute_if_items_block_modifier,
            execute_if_items_entity_modifier,
        )
    } else {
        (
            execute_unless_items_block_modifier,
            execute_unless_items_entity_modifier,
        )
    };
    literal("items")
        .then(
            literal("block").then(
                argument("source", BlockPosArgumentType).then(
                    argument("slots", SlotsArgumentType).then(
                        argument("item_modifier", ItemPredicateArgumentType)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(block_mod)),
                            )
                            .executes(NumericConditionalExecutor {
                                expected,
                                count: count_matching_items_block,
                            }),
                    ),
                ),
            ),
        )
        .then(
            literal("entity").then(
                argument("source", EntityArgumentType::Entities).then(
                    argument("slots", SlotsArgumentType).then(
                        argument("item_modifier", ItemPredicateArgumentType)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(entity_mod)),
                            )
                            .executes(NumericConditionalExecutor {
                                expected,
                                count: count_matching_items_entity,
                            }),
                    ),
                ),
            ),
        )
}

struct ConditionalExecutor(fn(&CommandContext) -> RedirectModifierResult);

impl CommandExecutor for ConditionalExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        if (self.0)(context)?.is_empty() {
            return Err(ERROR_CONDITIONAL_FAILED.create_without_context());
        }
        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_EXECUTE_CONDITIONAL_PASS,
                translation::java::COMMANDS_EXECUTE_CONDITIONAL_PASS,
                [],
            ),
            false,
        );
        Ok(1)
    }
}

/// A terminal `if`/`unless` that reports how many things matched, like vanilla's numeric handler.
/// The count is `None` when the test did not match.
struct NumericConditionalExecutor {
    expected: bool,
    count: fn(&CommandContext) -> Result<Option<i32>, CommandSyntaxError>,
}

impl CommandExecutor for NumericConditionalExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let count = (self.count)(context)?;
        match (self.expected, count) {
            (true, Some(count)) => {
                context.source.send_feedback(
                    TextComponent::translate_cross(
                        translation::java::COMMANDS_EXECUTE_CONDITIONAL_PASS_COUNT,
                        translation::java::COMMANDS_EXECUTE_CONDITIONAL_PASS_COUNT,
                        [TextComponent::text(count.to_string())],
                    ),
                    false,
                );
                Ok(count)
            }
            (false, None) => {
                context.source.send_feedback(
                    TextComponent::translate_cross(
                        translation::java::COMMANDS_EXECUTE_CONDITIONAL_PASS,
                        translation::java::COMMANDS_EXECUTE_CONDITIONAL_PASS,
                        [],
                    ),
                    false,
                );
                Ok(1)
            }
            (false, Some(count)) => Err(ERROR_CONDITIONAL_FAILED_COUNT
                .create_without_context(TextComponent::text(count.to_string()))),
            (true, None) => Err(ERROR_CONDITIONAL_FAILED.create_without_context()),
        }
    }
}

fn add_conditional(
    builder: RequiredArgumentBuilder,
    modifier: fn(&CommandContext) -> RedirectModifierResult,
) -> RequiredArgumentBuilder {
    builder
        .fork(
            Redirection::Root,
            RedirectModifier::Custom(Arc::new(modifier)),
        )
        .executes(ConditionalExecutor(modifier))
}

fn execute_if_score_matches_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let range = IntRangeArgumentType::get(context, "range")?;

    if let Some(score) = get_score(context, &target, target_obj)? {
        if range.matches(score) {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_unless_score_matches_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let range = IntRangeArgumentType::get(context, "range")?;

    if let Some(score) = get_score(context, &target, target_obj)? {
        if !range.matches(score) {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_if_score_eq_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a == b {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_if_score_lt_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a < b {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_if_score_le_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a <= b {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_if_score_gt_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a > b {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_if_score_ge_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a >= b {
            return Ok(vec![context.source.clone()]);
        }
    }
    Ok(vec![])
}

fn execute_unless_score_eq_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a != b {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_unless_score_lt_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a >= b {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_unless_score_le_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a > b {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_unless_score_gt_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a <= b {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

fn execute_unless_score_ge_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let target = ScoreHolderArgumentType::get_score_holder(context, "target")?.name;
    let target_obj = ObjectiveArgumentType::get(context, "targetObjective")?;
    let target_score = get_score(context, &target, target_obj)?;
    let source = ScoreHolderArgumentType::get_score_holder(context, "source")?.name;
    let source_obj = ObjectiveArgumentType::get(context, "sourceObjective")?;

    if let (Some(a), Some(b)) = (target_score, get_score(context, &source, source_obj)?) {
        if a < b {
            return Ok(vec![context.source.clone()]);
        }
    } else {
        return Ok(vec![context.source.clone()]);
    }
    Ok(vec![])
}

/// The number of compared blocks, `None` when the regions differ.
fn count_blocks_match(
    context: &CommandContext,
    masked: bool,
) -> Result<Option<i32>, CommandSyntaxError> {
    let start = BlockPosArgumentType::get_block_pos(context, "start")?;
    let end = BlockPosArgumentType::get_block_pos(context, "end")?;
    let destination = BlockPosArgumentType::get_block_pos(context, "destination")?;

    if let Some(ref world) = context.source.world {
        let min_x = start.0.x.min(end.0.x);
        let max_x = start.0.x.max(end.0.x);
        let min_y = start.0.y.min(end.0.y);
        let max_y = start.0.y.max(end.0.y);
        let min_z = start.0.z.min(end.0.z);
        let max_z = start.0.z.max(end.0.z);

        let dx = destination.0.x - min_x;
        let dy = destination.0.y - min_y;
        let dz = destination.0.z - min_z;

        let mut count = 0i32;
        for y in min_y..=max_y {
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    let src_pos = BlockPos::new(x, y, z);
                    let dst_pos = BlockPos::new(x + dx, y + dy, z + dz);
                    let src_block = world.get_block(&src_pos);
                    let dst_block = world.get_block(&dst_pos);

                    if masked && src_block.is_air() {
                        continue;
                    }
                    if src_block != dst_block {
                        return Ok(None);
                    }
                    count = count.saturating_add(1);
                }
            }
        }
        return Ok(Some(count));
    }
    Ok(None)
}

fn execute_if_blocks_all_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if count_blocks_match(context, false)?.is_some() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_if_blocks_masked_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if count_blocks_match(context, true)?.is_some() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_blocks_all_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if count_blocks_match(context, false)?.is_none() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_blocks_masked_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if count_blocks_match(context, true)?.is_none() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn check_data_matches(
    context: &CommandContext,
    is_block: bool,
    is_entity: bool,
) -> Result<bool, CommandSyntaxError> {
    let path = context.get_argument::<NbtPath>("path")?;
    let tags = if is_block {
        let pos = BlockPosArgumentType::get_block_pos(context, "pos")?;
        let world = context.source.world().clone();
        let accessor = BlockDataAccessor::new(pos, world)?;
        let data = accessor.get_data()?;
        path.get(&NbtTag::Compound(data))?
    } else if is_entity {
        let entity = EntityArgumentType::get_entity(context, "target")?;
        let accessor = EntityDataAccessor::new(entity);
        let data = accessor.get_data()?;
        path.get(&NbtTag::Compound(data))?
    } else {
        let id = context.get_argument::<Identifier>("id")?;
        let server = context.server().clone();
        let accessor = StorageDataAccessor::new(id.to_string(), server);
        let data = accessor.get_data()?;
        path.get(&NbtTag::Compound(data))?
    };
    Ok(!tags.is_empty())
}

fn execute_if_data_block_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if check_data_matches(context, true, false)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_if_data_entity_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if check_data_matches(context, false, true)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_if_data_storage_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if check_data_matches(context, false, false)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_data_block_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if !check_data_matches(context, true, false)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_data_entity_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if !check_data_matches(context, false, true)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_data_storage_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if !check_data_matches(context, false, false)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn check_stopwatch_matches(context: &CommandContext) -> Result<bool, CommandSyntaxError> {
    let id = context.get_argument::<Identifier>("id")?;
    let range = FloatRangeArgumentType::get(context, "range")?;
    let stopwatches = context
        .server()
        .stopwatches
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let id_str = id.to_string();
    let Some(stopwatch) = stopwatches.get(&id_str) else {
        return Err(crate::command::commands::stopwatch::ERROR_DOES_NOT_EXIST
            .create_without_context(TextComponent::text(id_str)));
    };
    let now = Stopwatches::current_time();
    let elapsed = stopwatch.elapsed_seconds(now);
    Ok(range.matches(elapsed))
}

fn nbt_tag_to_json(tag: &NbtTag) -> serde_json::Value {
    match tag {
        NbtTag::End => serde_json::Value::Null,
        NbtTag::Byte(v) => serde_json::json!(v),
        NbtTag::Short(v) => serde_json::json!(v),
        NbtTag::Int(v) => serde_json::json!(v),
        NbtTag::Long(v) => serde_json::json!(v),
        NbtTag::Float(v) => serde_json::json!(v),
        NbtTag::Double(v) => serde_json::json!(v),
        NbtTag::String(s) => serde_json::Value::String(s.to_string()),
        NbtTag::ByteArray(arr) => {
            serde_json::Value::Array(arr.iter().map(|v| serde_json::json!(v)).collect())
        }
        NbtTag::IntArray(arr) => {
            serde_json::Value::Array(arr.iter().map(|v| serde_json::json!(v)).collect())
        }
        NbtTag::LongArray(arr) => {
            serde_json::Value::Array(arr.iter().map(|v| serde_json::json!(v)).collect())
        }
        NbtTag::List(items) => {
            serde_json::Value::Array(items.iter().map(nbt_tag_to_json).collect())
        }
        NbtTag::Compound(compound) => {
            let mut map = serde_json::Map::with_capacity(compound.child_tags.len());
            for (k, v) in &compound.child_tags {
                map.insert(k.to_string(), nbt_tag_to_json(v));
            }
            serde_json::Value::Object(map)
        }
    }
}

#[derive(Clone, Debug)]
enum SlotSourceArg {
    SlotRange(String),
    Inline(serde_json::Value),
    Reference(String),
}

struct SlotSourceArgumentType;

impl ArgumentType<crate::command::context::command_source::CommandSource>
    for SlotSourceArgumentType
{
    type Item = SlotSourceArg;

    fn parse(&self, reader: &mut StringReader) -> Result<Self::Item, CommandSyntaxError> {
        reader.skip_whitespace();
        if reader.peek() == Some('{') {
            let tag = SnbtParser::parse_for_commands(reader)?;
            return Ok(SlotSourceArg::Inline(nbt_tag_to_json(&tag)));
        }

        let start = reader.cursor();
        reader.read_until_space();
        let token = &reader.string()[start..reader.cursor()];
        if token.is_empty() {
            return Err(
                UNKNOWN_SLOT_ERROR_TYPE.create(reader, TextComponent::text(token.to_owned()))
            );
        }
        if get_slot_range(token).is_some() {
            return Ok(SlotSourceArg::SlotRange(token.to_owned()));
        }
        if let Ok(id) = Identifier::parse(token) {
            return Ok(SlotSourceArg::Reference(id.to_string()));
        }
        Err(UNKNOWN_SLOT_ERROR_TYPE.create(reader, TextComponent::text(token.to_owned())))
    }

    fn client_side_parser(&self) -> JavaClientArgumentType {
        JavaClientArgumentType::SlotSource {
            context: context_key_set::COMMAND_SLOT_SOURCE,
        }
    }

    fn list_suggestions(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> Suggestions {
        for name in SLOT_RANGE_ALL_NAMES {
            builder = builder.suggest(name);
        }
        if let Some(world) = &context.source.world
            && let Some(server) = world.server.upgrade()
        {
            for id in server.datapack_manager.get_slot_source_ids() {
                builder = builder.suggest(id);
            }
        }
        builder.build()
    }

    fn examples(&self) -> Vec<String> {
        vec![
            "hotbar.*".to_owned(),
            "weapon.mainhand".to_owned(),
            "container.*".to_owned(),
            "{type:\"slot_range\",slots:\"hotbar.*\"}".to_owned(),
        ]
    }
}

impl SlotSourceArgumentType {
    fn get<'a>(
        context: &'a CommandContext,
        name: &str,
    ) -> Result<&'a SlotSourceArg, CommandSyntaxError> {
        context.get_argument(name)
    }
}

fn entity_slot_stack(entity: &dyn EntityBase, mojang_slot: usize) -> Option<ItemStack> {
    if let Some(player) = entity.get_player() {
        if (200..=226).contains(&mojang_slot) {
            let ender_slot = mojang_slot - 200;
            return (ender_slot < player.ender_chest_inventory.size())
                .then(|| player.ender_chest_inventory.get_stack(ender_slot));
        }
        let inventory = player.inventory();
        let mapped = match mojang_slot {
            98 => inventory.get_selected_slot() as usize,
            99 => 40,
            100 => 36,
            101 => 37,
            102 => 38,
            103 => 39,
            0..=35 => mojang_slot,
            _ => return None,
        };
        return Some(inventory.get_stack(mapped));
    }
    let living = entity.get_living_entity()?;
    let eq_slot = match mojang_slot {
        98 => EquipmentSlot::MAIN_HAND,
        99 => EquipmentSlot::OFF_HAND,
        100 => EquipmentSlot::FEET,
        101 => EquipmentSlot::LEGS,
        102 => EquipmentSlot::CHEST,
        103 => EquipmentSlot::HEAD,
        105 => EquipmentSlot::BODY,
        106 => EquipmentSlot::SADDLE,
        _ => return None,
    };
    Some(
        living
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&eq_slot),
    )
}

fn collect_entity_slot_range(entity: &dyn EntityBase, range_name: &str) -> Vec<ItemStack> {
    let Some(slots) = get_slot_range(range_name) else {
        return Vec::new();
    };
    slots
        .iter()
        .filter_map(|&slot| entity_slot_stack(entity, slot))
        .collect()
}

fn collect_entity_all_slots(entity: &dyn EntityBase) -> Vec<ItemStack> {
    let mut out = Vec::new();
    if let Some(player) = entity.get_player() {
        let inventory = player.inventory();
        for slot in 0..=40 {
            out.push(inventory.get_stack(slot));
        }
        for slot in 0..player.ender_chest_inventory.size() {
            out.push(player.ender_chest_inventory.get_stack(slot));
        }
    } else if let Some(living) = entity.get_living_entity() {
        let eq = living
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for slot in [
            EquipmentSlot::MAIN_HAND,
            EquipmentSlot::OFF_HAND,
            EquipmentSlot::FEET,
            EquipmentSlot::LEGS,
            EquipmentSlot::CHEST,
            EquipmentSlot::HEAD,
            EquipmentSlot::BODY,
            EquipmentSlot::SADDLE,
        ] {
            out.push(eq.get(&slot));
        }
    }
    out
}

fn eval_slot_source_arg(
    arg: &SlotSourceArg,
    candidates: &[ItemStack],
    slot_lookup: &dyn Fn(&str) -> Vec<ItemStack>,
    params: &crate::world::loot::LootContextParameters<'_>,
) -> Vec<ItemStack> {
    match arg {
        SlotSourceArg::SlotRange(name) => slot_lookup(name)
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect(),
        SlotSourceArg::Inline(value) => crate::world::loot::resolve_slot_source_with_slots(
            value,
            candidates,
            slot_lookup,
            params,
        )
        .unwrap_or_default(),
        SlotSourceArg::Reference(id) => crate::world::loot::resolve_slot_source_by_id_with_slots(
            id,
            candidates,
            slot_lookup,
            params,
        )
        .unwrap_or_default(),
    }
}

fn count_entity_slots_match(context: &CommandContext) -> Result<Option<i32>, CommandSyntaxError> {
    let targets = EntityArgumentType::get_entities(context, "targets")?;
    let slot_source = SlotSourceArgumentType::get(context, "slots")?;
    let world = context.source.world.as_deref();
    let world_time = world.map_or(0, |w| w.level_time.lock().map_or(0, |t| t.world_age as u64));
    let mut total = 0i32;

    for target in &targets {
        let candidates = if matches!(slot_source, SlotSourceArg::SlotRange(_)) {
            Vec::new()
        } else {
            collect_entity_all_slots(target.as_ref())
        };
        let params = crate::world::loot::LootContextParameters {
            world,
            this_entity: Some(target.as_ref()),
            position: Some(target.get_entity().pos.load()),
            world_time,
            ..Default::default()
        };
        let lookup = |range: &str| collect_entity_slot_range(target.as_ref(), range);
        let matched = eval_slot_source_arg(slot_source, &candidates, &lookup, &params);
        let count = matched.iter().filter(|s| !s.is_empty()).count();
        total = total.saturating_add(i32::try_from(count).unwrap_or(i32::MAX));
    }

    Ok((total > 0).then_some(total))
}

fn count_block_slots_match(context: &CommandContext) -> Result<Option<i32>, CommandSyntaxError> {
    let pos = BlockPosArgumentType::get_loaded_block_pos(context, "pos")?;
    let slot_source = SlotSourceArgumentType::get(context, "slots")?;
    let Some(world) = context.source.world.as_deref() else {
        return Ok(None);
    };
    let Some(block_entity) = world.get_block_entity(&pos) else {
        return Ok(None);
    };
    let Some(inventory) = block_entity.get_inventory() else {
        return Ok(None);
    };
    let inv_size = inventory.size();
    let candidates: Vec<ItemStack> = if matches!(slot_source, SlotSourceArg::SlotRange(_)) {
        Vec::new()
    } else {
        (0..inv_size)
            .map(|slot| inventory.get_stack(slot))
            .collect()
    };
    let world_time = world.level_time.lock().map_or(0, |t| t.world_age as u64);
    let params = crate::world::loot::LootContextParameters {
        world: Some(world),
        this_entity: context.source.entity.as_deref(),
        position: Some(pos.to_centered_f64()),
        world_time,
        ..Default::default()
    };
    let lookup = |range: &str| {
        get_slot_range(range).map_or_else(Vec::new, |slots| {
            slots
                .iter()
                .filter(|&&slot| slot < inv_size)
                .map(|&slot| inventory.get_stack(slot))
                .collect()
        })
    };
    let matched = eval_slot_source_arg(slot_source, &candidates, &lookup, &params);
    let count = matched.iter().filter(|s| !s.is_empty()).count();
    let count_i32 = i32::try_from(count).unwrap_or(i32::MAX);
    Ok((count_i32 > 0).then_some(count_i32))
}

fn execute_if_slots_entity_modifier(context: &CommandContext) -> RedirectModifierResult {
    if count_entity_slots_match(context)?.is_some() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_slots_entity_modifier(context: &CommandContext) -> RedirectModifierResult {
    if count_entity_slots_match(context)?.is_none() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_if_slots_block_modifier(context: &CommandContext) -> RedirectModifierResult {
    if count_block_slots_match(context)?.is_some() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_slots_block_modifier(context: &CommandContext) -> RedirectModifierResult {
    if count_block_slots_match(context)?.is_none() {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_if_stopwatch_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if check_stopwatch_matches(context)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_stopwatch_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if !check_stopwatch_matches(context)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

struct PredicateSuggestionProvider;

impl SuggestionProvider for PredicateSuggestionProvider {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        for id in context.server().datapack_manager.get_predicate_ids() {
            builder = builder.suggest(id);
        }
        builder.build()
    }
}

fn check_predicate_matches(context: &CommandContext) -> Result<bool, CommandSyntaxError> {
    let predicate_id = IdStringArgumentType::get(context, "predicate")?;
    let world = context.source.world.as_deref();
    let world_time = world.map_or(0, |w| w.level_time.lock().map_or(0, |t| t.world_age as u64));
    let params = crate::world::loot::LootContextParameters {
        world,
        this_entity: context.source.entity.as_deref(),
        position: Some(context.source.position),
        world_time,
        is_raining: world.map(World::is_raining),
        is_thundering: world.map(World::is_thunderstorm),
        is_on_fire: context.source.entity.as_deref().map(EntityBase::is_on_fire),
        ..Default::default()
    };
    Ok(crate::world::loot::evaluate_predicate(
        predicate_id,
        &params,
    ))
}

fn execute_if_predicate_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if check_predicate_matches(context)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_unless_predicate_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    if !check_predicate_matches(context)? {
        Ok(vec![context.source.clone()])
    } else {
        Ok(vec![])
    }
}

fn execute_summon_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let entity_type = ResourceArgument::get_summonable_entity_type(context, "entity")?;
    let entity = from_type(
        entity_type,
        context.source.position,
        context.source.world(),
        Uuid::new_v4(),
    );
    finalize_spawn(
        &entity,
        context.source.world(),
        EntitySpawnReason::Command,
        None,
    );
    context.source.world().spawn_entity(entity.clone());
    let mut source = context.source.as_ref().clone();
    source.entity = Some(entity);
    Ok(vec![Arc::new(source)])
}

fn execute_on_owner_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        let world = context.source.world();
        if let Some(mob) = entity.get_mob() {
            if let Some(owner_uuid) = mob.get_owner_uuid() {
                if let Some(owner) = world.get_player_by_uuid(owner_uuid) {
                    let mut source = context.source.as_ref().clone();
                    let name = owner.get_name().get_text();
                    let display_name = owner.get_display_name();
                    source.entity = Some(owner);
                    source.name = name;
                    source.display_name = display_name;
                    sources.push(Arc::new(source));
                }
            }
        }
    }
    Ok(sources)
}

fn execute_on_leasher_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        if let Some(leasher) = entity.get_entity().get_leash_holder() {
            let mut source = context.source.as_ref().clone();
            let name = leasher.get_name().get_text();
            let display_name = leasher.get_display_name();
            source.entity = Some(leasher);
            source.name = name;
            source.display_name = display_name;
            sources.push(Arc::new(source));
        }
    }
    Ok(sources)
}

fn execute_on_target_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        if let Some(mob) = entity.get_mob() {
            if let Some(target) = mob.get_mob_entity().get_target() {
                let mut source = context.source.as_ref().clone();
                let name = target.get_name().get_text();
                let display_name = target.get_display_name();
                source.entity = Some(target);
                source.name = name;
                source.display_name = display_name;
                sources.push(Arc::new(source));
            }
        }
    }
    Ok(sources)
}

fn execute_on_attacker_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        if let Some(living) = entity.get_living_entity()
            && let Some(attacker) = living.get_last_hurt_by_mob()
        {
            let mut source = context.source.as_ref().clone();
            let name = attacker.get_name().get_text();
            let display_name = attacker.get_display_name();
            source.entity = Some(attacker);
            source.name = name;
            source.display_name = display_name;
            sources.push(Arc::new(source));
        }
    }
    Ok(sources)
}

fn execute_on_vehicle_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        if let Some(vehicle) = entity.get_entity().get_vehicle() {
            let mut source = context.source.as_ref().clone();
            let name = vehicle.get_name().get_text();
            let display_name = vehicle.get_display_name();
            source.entity = Some(vehicle);
            source.name = name;
            source.display_name = display_name;
            sources.push(Arc::new(source));
        }
    }
    Ok(sources)
}

fn execute_on_controller_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        if let Some(controller) = entity
            .get_entity()
            .passengers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .first()
            .cloned()
        {
            let mut source = context.source.as_ref().clone();
            let name = controller.get_name().get_text();
            let display_name = controller.get_display_name();
            source.entity = Some(controller);
            source.name = name;
            source.display_name = display_name;
            sources.push(Arc::new(source));
        }
    }
    Ok(sources)
}

fn execute_on_origin_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    execute_on_owner_modifier(context)
}

fn execute_on_passengers_modifier(
    context: &CommandContext,
) -> crate::command::node::RedirectModifierResult {
    let mut sources = Vec::new();
    if let Some(ref entity) = context.source.entity {
        let passengers = entity
            .get_entity()
            .passengers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        for passenger in passengers {
            let mut source = context.source.as_ref().clone();
            let name = passenger.get_name().get_text();
            let display_name = passenger.get_display_name();
            source.entity = Some(passenger);
            source.name = name;
            source.display_name = display_name;
            sources.push(Arc::new(source));
        }
    }
    Ok(sources)
}

#[allow(clippy::too_many_lines)]
pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    let builder = command("execute", DESCRIPTION)
        .requires(PERMISSION)
        .then(literal("run").redirect(Redirection::Root))
        .then(
            literal("as").then(argument("targets", EntityArgumentType::Entities).fork(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(execute_as_modifier)),
            )),
        )
        .then(
            literal("at").then(argument("targets", EntityArgumentType::Entities).fork(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(execute_at_modifier)),
            )),
        )
        .then(literal("in").then(
            argument("dimension", ResourceKeyArgument(DIMENSION_REGISTRY)).redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(execute_in_modifier)),
            ),
        ))
        .then(
            literal("positioned")
                .then(
                    literal("as").then(argument("targets", EntityArgumentType::Entities).fork(
                        Redirection::Root,
                        RedirectModifier::Custom(Arc::new(execute_positioned_as_modifier)),
                    )),
                )
                .then(
                    literal("over").then(
                        argument(
                            "heightmap",
                            ClientParsed::new(
                                StringArgumentType::SingleWord,
                                JavaClientArgumentType::Heightmap,
                            ),
                        )
                        .redirect_with_modifier(
                            Redirection::Root,
                            RedirectModifier::Custom(Arc::new(execute_positioned_over_modifier)),
                        ),
                    ),
                )
                .then(
                    argument("pos", Vec3ArgumentType::Default).redirect_with_modifier(
                        Redirection::Root,
                        RedirectModifier::Custom(Arc::new(execute_positioned_modifier)),
                    ),
                ),
        )
        .then(
            literal("rotated")
                .then(
                    literal("as").then(argument("targets", EntityArgumentType::Entities).fork(
                        Redirection::Root,
                        RedirectModifier::Custom(Arc::new(execute_rotated_as_modifier)),
                    )),
                )
                .then(
                    argument("rot", RotationArgumentType).redirect_with_modifier(
                        Redirection::Root,
                        RedirectModifier::Custom(Arc::new(execute_rotated_modifier)),
                    ),
                ),
        )
        .then(literal("align").then(
            argument("axes", SwizzleArgumentType).redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(execute_align_modifier)),
            ),
        ))
        .then(literal("anchored").then(
            argument("anchor", EntityAnchorArgumentType).redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(execute_anchored_modifier)),
            ),
        ))
        .then(
            literal("facing")
                .then(literal("entity").then(
                    argument("targets", EntityArgumentType::Entities).then(
                        argument("anchor", EntityAnchorArgumentType).fork(
                            Redirection::Root,
                            RedirectModifier::Custom(Arc::new(execute_facing_entity_modifier)),
                        ),
                    ),
                ))
                .then(
                    argument("pos", Vec3ArgumentType::Default).redirect_with_modifier(
                        Redirection::Root,
                        RedirectModifier::Custom(Arc::new(execute_facing_modifier)),
                    ),
                ),
        )
        .then(literal("summon").then(
            argument("entity", ENTITY_TYPE_ARGUMENT.clone()).redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(execute_summon_modifier)),
            ),
        ))
        .then(
            literal("on")
                .then(literal("owner").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_owner_modifier)),
                ))
                .then(literal("leasher").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_leasher_modifier)),
                ))
                .then(literal("target").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_target_modifier)),
                ))
                .then(literal("attacker").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_attacker_modifier)),
                ))
                .then(literal("vehicle").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_vehicle_modifier)),
                ))
                .then(literal("controller").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_controller_modifier)),
                ))
                .then(literal("origin").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_origin_modifier)),
                ))
                .then(literal("passengers").fork(
                    Redirection::Root,
                    RedirectModifier::Custom(Arc::new(execute_on_passengers_modifier)),
                )),
        )
        .then(
            literal("if")
                .then(
                    literal("entity").then(
                        argument("entities", EntityArgumentType::Entities)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(execute_if_entity_modifier)),
                            )
                            .executes(NumericConditionalExecutor {
                                expected: true,
                                count: count_entities,
                            }),
                    ),
                )
                .then(
                    literal("block").then(
                        argument("pos", BlockPosArgumentType).then(
                            argument("block", BlockPredicateArgumentType)
                                .fork(
                                    Redirection::Root,
                                    RedirectModifier::Custom(Arc::new(execute_if_block_modifier)),
                                )
                                .executes(ConditionalExecutor(execute_if_block_modifier)),
                        ),
                    ),
                )
                .then(
                    literal("loaded").then(
                        argument("pos", BlockPosArgumentType)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(execute_if_loaded_modifier)),
                            )
                            .executes(ConditionalExecutor(execute_if_loaded_modifier)),
                    ),
                )
                .then(
                    literal("predicate").then(
                        argument(
                            "predicate",
                            ClientParsed::new(
                                IdStringArgumentType,
                                JavaClientArgumentType::LootPredicate {
                                    context: context_key_set::COMMAND_PREDICATE,
                                },
                            ),
                        )
                        .suggests(PredicateSuggestionProvider)
                        .fork(
                            Redirection::Root,
                            RedirectModifier::Custom(Arc::new(execute_if_predicate_modifier)),
                        )
                        .executes(ConditionalExecutor(execute_if_predicate_modifier)),
                    ),
                )
                .then(
                    literal("dimension").then(
                        argument("dimension", ResourceKeyArgument(DIMENSION_REGISTRY))
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(execute_if_dimension_modifier)),
                            )
                            .executes(ConditionalExecutor(execute_if_dimension_modifier)),
                    ),
                )
                .then(
                    literal("biome").then(
                        argument("pos", BlockPosArgumentType).then(
                            argument("biome", ResourceOrTagArgument(BIOME_REGISTRY.clone()))
                                .fork(
                                    Redirection::Root,
                                    RedirectModifier::Custom(Arc::new(execute_if_biome_modifier)),
                                )
                                .executes(ConditionalExecutor(execute_if_biome_modifier)),
                        ),
                    ),
                )
                .then(
                    literal("blocks").then(
                        argument("start", BlockPosArgumentType).then(
                            argument("end", BlockPosArgumentType).then(
                                argument("destination", BlockPosArgumentType)
                                    .then(
                                        literal("all")
                                            .fork(
                                                Redirection::Root,
                                                RedirectModifier::Custom(Arc::new(
                                                    execute_if_blocks_all_modifier,
                                                )),
                                            )
                                            .executes(NumericConditionalExecutor {
                                                expected: true,
                                                count: |context| count_blocks_match(context, false),
                                            }),
                                    )
                                    .then(
                                        literal("masked")
                                            .fork(
                                                Redirection::Root,
                                                RedirectModifier::Custom(Arc::new(
                                                    execute_if_blocks_masked_modifier,
                                                )),
                                            )
                                            .executes(NumericConditionalExecutor {
                                                expected: true,
                                                count: |context| count_blocks_match(context, true),
                                            }),
                                    ),
                            ),
                        ),
                    ),
                )
                .then(
                    literal("score").then(
                        argument("target", ScoreHolderArgumentType::Single).then(
                            argument("targetObjective", ObjectiveArgumentType)
                                .then(literal("matches").then(add_conditional(
                                    argument("range", IntRangeArgumentType),
                                    execute_if_score_matches_modifier,
                                )))
                                .then(literal("=").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_if_score_eq_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal("<").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_if_score_lt_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal("<=").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_if_score_le_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal(">").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_if_score_gt_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal(">=").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_if_score_ge_modifier,
                                        ),
                                    ),
                                )),
                        ),
                    ),
                )
                .then(
                    literal("data")
                        .then(
                            literal("block").then(
                                argument("pos", BlockPosArgumentType).then(
                                    argument("path", NbtPathArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_if_data_block_modifier,
                                            )),
                                        )
                                        .executes(ConditionalExecutor(
                                            execute_if_data_block_modifier,
                                        )),
                                ),
                            ),
                        )
                        .then(
                            literal("entity").then(
                                argument("target", EntityArgumentType::Entity).then(
                                    argument("path", NbtPathArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_if_data_entity_modifier,
                                            )),
                                        )
                                        .executes(ConditionalExecutor(
                                            execute_if_data_entity_modifier,
                                        )),
                                ),
                            ),
                        )
                        .then(
                            literal("storage").then(
                                argument("id", IdentifierArgumentType).then(
                                    argument("path", NbtPathArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_if_data_storage_modifier,
                                            )),
                                        )
                                        .executes(ConditionalExecutor(
                                            execute_if_data_storage_modifier,
                                        )),
                                ),
                            ),
                        ),
                )
                .then(
                    literal("slots")
                        .then(
                            literal("entity").then(
                                argument("targets", EntityArgumentType::Entities).then(
                                    argument("slots", SlotSourceArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_if_slots_entity_modifier,
                                            )),
                                        )
                                        .executes(NumericConditionalExecutor {
                                            expected: true,
                                            count: count_entity_slots_match,
                                        }),
                                ),
                            ),
                        )
                        .then(
                            literal("block").then(
                                argument("pos", BlockPosArgumentType).then(
                                    argument("slots", SlotSourceArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_if_slots_block_modifier,
                                            )),
                                        )
                                        .executes(NumericConditionalExecutor {
                                            expected: true,
                                            count: count_block_slots_match,
                                        }),
                                ),
                            ),
                        ),
                )
                .then(
                    literal("stopwatch").then(
                        argument("id", IdentifierArgumentType).then(
                            argument("range", FloatRangeArgumentType)
                                .fork(
                                    Redirection::Root,
                                    RedirectModifier::Custom(Arc::new(
                                        execute_if_stopwatch_modifier,
                                    )),
                                )
                                .executes(ConditionalExecutor(execute_if_stopwatch_modifier)),
                        ),
                    ),
                )
                .then(
                    literal("function").then(
                        argument("name", FunctionArgumentType)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(execute_if_function_modifier)),
                            )
                            .executes(ConditionalExecutor(execute_if_function_modifier)),
                    ),
                )
                .then(items_conditional_branch(true)),
        )
        .then(
            literal("unless")
                .then(
                    literal("entity").then(
                        argument("entities", EntityArgumentType::Entities)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(execute_unless_entity_modifier)),
                            )
                            .executes(NumericConditionalExecutor {
                                expected: false,
                                count: count_entities,
                            }),
                    ),
                )
                .then(
                    literal("block").then(
                        argument("pos", BlockPosArgumentType).then(
                            argument("block", BlockPredicateArgumentType)
                                .fork(
                                    Redirection::Root,
                                    RedirectModifier::Custom(Arc::new(
                                        execute_unless_block_modifier,
                                    )),
                                )
                                .executes(ConditionalExecutor(execute_unless_block_modifier)),
                        ),
                    ),
                )
                .then(
                    literal("loaded").then(
                        argument("pos", BlockPosArgumentType)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(execute_unless_loaded_modifier)),
                            )
                            .executes(ConditionalExecutor(execute_unless_loaded_modifier)),
                    ),
                )
                .then(
                    literal("predicate").then(
                        argument(
                            "predicate",
                            ClientParsed::new(
                                IdStringArgumentType,
                                JavaClientArgumentType::LootPredicate {
                                    context: context_key_set::COMMAND_PREDICATE,
                                },
                            ),
                        )
                        .suggests(PredicateSuggestionProvider)
                        .fork(
                            Redirection::Root,
                            RedirectModifier::Custom(Arc::new(execute_unless_predicate_modifier)),
                        )
                        .executes(ConditionalExecutor(execute_unless_predicate_modifier)),
                    ),
                )
                .then(
                    literal("dimension").then(
                        argument("dimension", ResourceKeyArgument(DIMENSION_REGISTRY))
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(
                                    execute_unless_dimension_modifier,
                                )),
                            )
                            .executes(ConditionalExecutor(execute_unless_dimension_modifier)),
                    ),
                )
                .then(
                    literal("biome").then(
                        argument("pos", BlockPosArgumentType).then(
                            argument("biome", ResourceOrTagArgument(BIOME_REGISTRY.clone()))
                                .fork(
                                    Redirection::Root,
                                    RedirectModifier::Custom(Arc::new(
                                        execute_unless_biome_modifier,
                                    )),
                                )
                                .executes(ConditionalExecutor(execute_unless_biome_modifier)),
                        ),
                    ),
                )
                .then(
                    literal("blocks").then(
                        argument("start", BlockPosArgumentType).then(
                            argument("end", BlockPosArgumentType).then(
                                argument("destination", BlockPosArgumentType)
                                    .then(
                                        literal("all")
                                            .fork(
                                                Redirection::Root,
                                                RedirectModifier::Custom(Arc::new(
                                                    execute_unless_blocks_all_modifier,
                                                )),
                                            )
                                            .executes(NumericConditionalExecutor {
                                                expected: false,
                                                count: |context| count_blocks_match(context, false),
                                            }),
                                    )
                                    .then(
                                        literal("masked")
                                            .fork(
                                                Redirection::Root,
                                                RedirectModifier::Custom(Arc::new(
                                                    execute_unless_blocks_masked_modifier,
                                                )),
                                            )
                                            .executes(NumericConditionalExecutor {
                                                expected: false,
                                                count: |context| count_blocks_match(context, true),
                                            }),
                                    ),
                            ),
                        ),
                    ),
                )
                .then(
                    literal("score").then(
                        argument("target", ScoreHolderArgumentType::Single).then(
                            argument("targetObjective", ObjectiveArgumentType)
                                .then(literal("matches").then(add_conditional(
                                    argument("range", IntRangeArgumentType),
                                    execute_unless_score_matches_modifier,
                                )))
                                .then(literal("=").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_unless_score_eq_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal("<").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_unless_score_lt_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal("<=").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_unless_score_le_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal(">").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_unless_score_gt_modifier,
                                        ),
                                    ),
                                ))
                                .then(literal(">=").then(
                                    argument("source", ScoreHolderArgumentType::Single).then(
                                        add_conditional(
                                            argument("sourceObjective", ObjectiveArgumentType),
                                            execute_unless_score_ge_modifier,
                                        ),
                                    ),
                                )),
                        ),
                    ),
                )
                .then(
                    literal("data")
                        .then(
                            literal("block").then(
                                argument("pos", BlockPosArgumentType).then(
                                    argument("path", NbtPathArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_unless_data_block_modifier,
                                            )),
                                        )
                                        .executes(ConditionalExecutor(
                                            execute_unless_data_block_modifier,
                                        )),
                                ),
                            ),
                        )
                        .then(
                            literal("entity").then(
                                argument("target", EntityArgumentType::Entity).then(
                                    argument("path", NbtPathArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_unless_data_entity_modifier,
                                            )),
                                        )
                                        .executes(ConditionalExecutor(
                                            execute_unless_data_entity_modifier,
                                        )),
                                ),
                            ),
                        )
                        .then(
                            literal("storage").then(
                                argument("id", IdentifierArgumentType).then(
                                    argument("path", NbtPathArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_unless_data_storage_modifier,
                                            )),
                                        )
                                        .executes(ConditionalExecutor(
                                            execute_unless_data_storage_modifier,
                                        )),
                                ),
                            ),
                        ),
                )
                .then(
                    literal("slots")
                        .then(
                            literal("entity").then(
                                argument("targets", EntityArgumentType::Entities).then(
                                    argument("slots", SlotSourceArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_unless_slots_entity_modifier,
                                            )),
                                        )
                                        .executes(NumericConditionalExecutor {
                                            expected: false,
                                            count: count_entity_slots_match,
                                        }),
                                ),
                            ),
                        )
                        .then(
                            literal("block").then(
                                argument("pos", BlockPosArgumentType).then(
                                    argument("slots", SlotSourceArgumentType)
                                        .fork(
                                            Redirection::Root,
                                            RedirectModifier::Custom(Arc::new(
                                                execute_unless_slots_block_modifier,
                                            )),
                                        )
                                        .executes(NumericConditionalExecutor {
                                            expected: false,
                                            count: count_block_slots_match,
                                        }),
                                ),
                            ),
                        ),
                )
                .then(
                    literal("stopwatch").then(
                        argument("id", IdentifierArgumentType).then(
                            argument("range", FloatRangeArgumentType)
                                .fork(
                                    Redirection::Root,
                                    RedirectModifier::Custom(Arc::new(
                                        execute_unless_stopwatch_modifier,
                                    )),
                                )
                                .executes(ConditionalExecutor(execute_unless_stopwatch_modifier)),
                        ),
                    ),
                )
                .then(
                    literal("function").then(
                        argument("name", FunctionArgumentType)
                            .fork(
                                Redirection::Root,
                                RedirectModifier::Custom(Arc::new(
                                    execute_unless_function_modifier,
                                )),
                            )
                            .executes(ConditionalExecutor(execute_unless_function_modifier)),
                    ),
                )
                .then(items_conditional_branch(false)),
        )
        .then(
            literal("store")
                .then(store_subcommands("result", true))
                .then(store_subcommands("success", false)),
        );

    let execute_node_id = dispatcher.register(builder);

    set_redirects_to_execute(
        &mut dispatcher.tree,
        NodeId::from(execute_node_id),
        execute_node_id,
    );
}

fn set_redirects_to_execute(tree: &mut Tree, parent: NodeId, execute_id: CommandNodeId) {
    for child_id in tree.get_children(parent) {
        if let Some(redirect) = tree[child_id].redirect()
            && matches!(redirect, Redirection::Root)
            && tree[child_id].name() != "run"
        {
            tree[child_id].set_redirect(Some(Redirection::Local(NodeId::from(execute_id))));
        }
        set_redirects_to_execute(tree, child_id, execute_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CommandSource;
    use crate::command::argument_types::objective::READ_ONLY_SCORE_ERROR;
    use crate::world::scoreboard::{NoTarget, ObjectiveCriterion, ScoreboardObjective};
    use lodatium_protocol::java::client::play::RenderType;
    use lodatium_protocol::{BClientPacket, ClientPacket};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingTarget(AtomicUsize);

    impl ScoreboardTarget for CountingTarget {
        fn send_je<J: ClientPacket + Sync>(&self, _je_packet: &J) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn send_bedrock<B: BClientPacket + Sync>(&self, _: &B) {}
    }

    fn objective(name: &str, criterion: &str) -> ScoreboardObjective {
        ScoreboardObjective::new(
            name,
            TextComponent::text(name.to_string()),
            RenderType::Integer,
            None,
            ObjectiveCriterion::parse(criterion).unwrap(),
        )
    }

    fn resolved_holder(name: &str) -> ResolvedScoreHolder {
        ResolvedScoreHolder {
            name: name.to_string(),
            display_name: None,
            entity: None,
        }
    }

    #[test]
    fn store_modes_keep_command_result_separate_from_success() {
        for (result, expected_result, expected_success) in [
            (ReturnValue::Success(42), 42, 1),
            (ReturnValue::Success(0), 0, 1),
            (ReturnValue::Success(-7), -7, 1),
            (ReturnValue::Failure, 0, 0),
        ] {
            assert_eq!(stored_amount(result, true), expected_result);
            assert_eq!(stored_amount(result, false), expected_success);
        }
    }

    #[test]
    fn store_score_registers_result_and_success_syntax() {
        let mut dispatcher = CommandDispatcher::new();
        let registry = PermissionRegistry::default();
        register(&mut dispatcher, &registry);
        crate::command::commands::time::register(&mut dispatcher, &registry);
        let source = Arc::new(CommandSource::dummy());

        for mode in ["result", "success"] {
            let input =
                format!("execute store {mode} score holder objective run time query daytime");
            let parsed = dispatcher.parse_input(&input, &source);
            assert!(parsed.errors.is_empty(), "{input}: {:?}", parsed.errors);
            assert_eq!(parsed.reader.remaining_length(), 0, "{input}");
            assert!(
                parsed
                    .context
                    .build(&input)
                    .get_last_child()
                    .command
                    .is_some(),
                "{input}"
            );
        }
    }

    #[test]
    fn score_store_writes_result_values_to_every_resolved_holder() {
        let mut scoreboard = Scoreboard::new();
        scoreboard.add_objective(&NoTarget, objective("dummy", "dummy"));
        let holders = [resolved_holder("first"), resolved_holder("second")];
        let objective = scoreboard.get_objective("dummy").unwrap().clone();

        for value in [42, 0, -7] {
            write_stored_score(&mut scoreboard, &NoTarget, &holders, &objective, value).unwrap();
            for holder in &holders {
                assert_eq!(
                    scoreboard
                        .get_score(&holder.name, "dummy")
                        .map(|score| score.value.0),
                    Some(value)
                );
            }
        }
    }

    #[test]
    fn readonly_score_store_inserts_only_the_first_missing_zero_and_fails() {
        let mut scoreboard = Scoreboard::new();
        scoreboard.add_objective(&NoTarget, objective("health", "health"));
        scoreboard.add_objective(&NoTarget, objective("dummy", "dummy"));
        let holders = [resolved_holder("missing"), resolved_holder("later")];
        let target = CountingTarget(AtomicUsize::new(0));
        let health = scoreboard.get_objective("health").unwrap().clone();

        let error =
            write_stored_score(&mut scoreboard, &target, &holders, &health, 42).unwrap_err();
        assert!(error.is(&READ_ONLY_SCORE_ERROR));
        assert_eq!(
            scoreboard.get_score("missing", "health").map(|s| s.value.0),
            Some(0)
        );
        assert_eq!(scoreboard.get_score("later", "health"), None);
        assert_eq!(target.0.load(Ordering::Relaxed), 0);

        scoreboard.set_score_value(&NoTarget, "existing", "health", 7);
        let error = write_stored_score(
            &mut scoreboard,
            &target,
            &[resolved_holder("existing"), resolved_holder("later")],
            &health,
            42,
        )
        .unwrap_err();
        assert!(error.is(&READ_ONLY_SCORE_ERROR));
        assert_eq!(
            scoreboard
                .get_score("existing", "health")
                .map(|s| s.value.0),
            Some(7)
        );
        assert_eq!(scoreboard.get_score("later", "health"), None);
        assert_eq!(target.0.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn score_store_ignores_removed_and_recreated_objective() {
        let mut scoreboard = Scoreboard::new();
        scoreboard.add_objective(&NoTarget, objective("dummy", "dummy"));
        let captured = scoreboard.get_objective("dummy").unwrap().clone();
        let holders = [resolved_holder("holder")];

        scoreboard.remove_objective(&NoTarget, "dummy");
        scoreboard.add_objective(&NoTarget, objective("dummy", "dummy"));
        let replacement = scoreboard.get_objective("dummy").unwrap();
        assert!(!captured.is_same(replacement));

        write_stored_score(&mut scoreboard, &NoTarget, &holders, &captured, 42).unwrap();
        assert_eq!(scoreboard.get_score("holder", "dummy"), None);
    }

    #[test]
    fn objective_update_preserves_identity_for_pending_score_store() {
        let mut scoreboard = Scoreboard::new();
        scoreboard.add_objective(&NoTarget, objective("dummy", "dummy"));
        let captured = scoreboard.get_objective("dummy").unwrap().clone();
        let updated = ScoreboardObjective::new(
            "dummy",
            TextComponent::text("updated"),
            RenderType::Integer,
            None,
            ObjectiveCriterion::Dummy,
        );

        scoreboard.update_objective(&NoTarget, updated);

        assert!(captured.is_same(scoreboard.get_objective("dummy").unwrap()));
        write_stored_score(
            &mut scoreboard,
            &NoTarget,
            &[resolved_holder("holder")],
            &captured,
            42,
        )
        .unwrap();
        assert_eq!(
            scoreboard.get_score("holder", "dummy").map(|s| s.value.0),
            Some(42)
        );
    }

    #[test]
    fn removed_readonly_objective_still_fails_without_touching_replacement() {
        let mut scoreboard = Scoreboard::new();
        scoreboard.add_objective(&NoTarget, objective("health", "health"));
        let captured = scoreboard.get_objective("health").unwrap().clone();
        scoreboard.remove_objective(&NoTarget, "health");
        scoreboard.add_objective(&NoTarget, objective("health", "dummy"));
        let target = CountingTarget(AtomicUsize::new(0));

        let error = write_stored_score(
            &mut scoreboard,
            &target,
            &[resolved_holder("missing")],
            &captured,
            42,
        )
        .unwrap_err();

        assert!(error.is(&READ_ONLY_SCORE_ERROR));
        assert_eq!(scoreboard.get_score("missing", "health"), None);
        assert_eq!(target.0.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn score_lookup_distinguishes_missing_objectives_and_scores() {
        let mut scoreboard = Scoreboard::new();
        let error = get_score_value(&scoreboard, "#target", "missing").unwrap_err();
        let message = serde_json::to_value(error.message).unwrap();
        assert_eq!(
            message["translate"],
            translation::java::ARGUMENTS_OBJECTIVE_NOTFOUND
        );
        assert_eq!(message["with"][0]["text"], "missing");

        for criterion in ["dummy", "health"] {
            scoreboard.add_objective(
                &NoTarget,
                ScoreboardObjective::new(
                    criterion,
                    TextComponent::text(criterion),
                    RenderType::Integer,
                    None,
                    ObjectiveCriterion::parse(criterion).unwrap(),
                ),
            );
            assert_eq!(
                get_score_value(&scoreboard, "#target", criterion).unwrap(),
                None
            );
            assert!(scoreboard.get_score("#target", criterion).is_none());
            for value in [0, -7, i32::MAX] {
                scoreboard.set_score_value(&NoTarget, "#target", criterion, value);
                assert_eq!(
                    get_score_value(&scoreboard, "#target", criterion).unwrap(),
                    Some(value)
                );
            }
        }
    }

    #[test]
    fn add_conditionals_accept_single_score_holders() {
        let mut dispatcher = CommandDispatcher::new();
        register(&mut dispatcher, &PermissionRegistry::default());
        let source = Arc::new(CommandSource::dummy());
        for condition in ["if", "unless"] {
            for holder in ["Fake", "#temp", "$x", "@s", "@e[limit=1]"] {
                for comparison in [
                    "matches 1..",
                    "= @s other",
                    "< @e[limit=1] other",
                    "<= $reference other",
                    "> #reference other",
                    ">= Fake other",
                ] {
                    let input = format!("execute {condition} score {holder} test {comparison}");
                    let result = dispatcher.parse_input(&input, &source);
                    assert!(result.errors.is_empty(), "{input}: {:?}", result.errors);
                    assert_eq!(result.reader.remaining_length(), 0, "{input}");
                    assert!(result.context.build(&input).command.is_some(), "{input}");
                }
            }
        }
    }

    #[test]
    fn add_conditionals_reject_multiple_holder_selectors() {
        let mut dispatcher = CommandDispatcher::new();
        register(&mut dispatcher, &PermissionRegistry::default());
        let source = Arc::new(CommandSource::dummy());
        for condition in ["if", "unless"] {
            for arguments in [
                "@a test matches 1",
                "@e test matches 1",
                "Fake test = @a other",
                "@s test >= @e other",
            ] {
                let input = format!("execute {condition} score {arguments}");
                let result = dispatcher.parse_input(&input, &source);
                assert!(!result.errors.is_empty(), "{input}");
            }
        }
    }

    #[tokio::test]
    async fn execute_store_targets_and_items_and_function_conditionals_work()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::block::entities::BlockEntity;
        use crate::command::CommandSender;
        use crate::entity::ai::test_support;
        use lodatium_data::{dimension::Dimension, item::Item, item_stack::ItemStack};
        use lodatium_inventory::Inventory;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "ExecTester")?;
        player
            .inventory()
            .set_stack(0, ItemStack::new(3, &Item::DIAMOND));
        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();

        // Storage store result/success with scale.
        dispatcher.handle_command(
            &source,
            "execute store result storage test:out val int 2 run return 7",
        );
        dispatcher.handle_command(
            &source,
            "execute store success storage test:out ok byte 1 run return 7",
        );
        dispatcher.handle_command(
            &source,
            "execute store result storage test:out half double 0.5 run return 5",
        );
        let store = server.command_storage.lock().unwrap();
        let nbt = store.get("test:out").expect("test:out storage");
        assert_eq!(nbt.get_int("val"), Some(14));
        assert_eq!(nbt.get_byte("ok"), Some(1));
        assert_eq!(nbt.get_double("half"), Some(2.5));
        drop(store);

        // Bossbar store value/max.
        dispatcher.handle_command(&source, r#"bossbar add test:bar "Bar""#);
        dispatcher.handle_command(
            &source,
            "execute store result bossbar test:bar max run return 200",
        );
        dispatcher.handle_command(
            &source,
            "execute store result bossbar test:bar value run return 75",
        );
        let bars = server.bossbars.lock().unwrap();
        let bar = bars.get_bossbar("test:bar").expect("test:bar");
        assert_eq!(bar.max, 200);
        assert_eq!(bar.value, 75);
        drop(bars);

        // Items entity conditional.
        assert_eq!(
            dispatcher
                .execute_input(
                    "execute if items entity ExecTester hotbar.0 minecraft:diamond",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert!(
            dispatcher
                .execute_input(
                    "execute if items entity ExecTester hotbar.0 minecraft:dirt",
                    &source,
                )
                .is_err()
        );
        assert_eq!(
            dispatcher
                .execute_input(
                    "execute unless items entity ExecTester hotbar.0 minecraft:dirt",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );

        // Verify block store/items on a chest block entity.
        let pos = lodatium_util::math::position::BlockPos::new(0, 64, 0);
        let chunk_pos = pos.chunk_position();
        world.level.loaded_chunks.insert(
            chunk_pos,
            lodatium_world::chunk::ChunkData::empty_sync(chunk_pos.x, chunk_pos.y),
        );
        world.set_block_state(
            &pos,
            lodatium_data::Block::CHEST.default_state.id,
            lodatium_world::world::BlockFlags::empty(),
        );
        let be = std::sync::Arc::new(crate::block::entities::chest::ChestBlockEntity::new(pos));
        if let Some(inv) = std::sync::Arc::clone(&be).get_inventory() {
            inv.set_stack(0, ItemStack::new(2, &Item::IRON_INGOT));
        }
        world.add_block_entity(be);
        assert_eq!(
            dispatcher
                .execute_input(
                    "execute if items block 0 64 0 container.0 minecraft:iron_ingot",
                    &source,
                )
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert!(
            dispatcher
                .execute_input(
                    "execute if items block 0 64 0 container.0 minecraft:gold_ingot",
                    &source,
                )
                .is_err()
        );
        dispatcher.handle_command(
            &source,
            "execute store result block 0 64 0 custom_val int 1 run return 9",
        );
        assert!(
            dispatcher
                .execute_input("execute if function test:missing", &source)
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn execute_if_and_unless_slots_entity_block_inline_and_datapack()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::block::entities::chest::ChestBlockEntity;
        use crate::entity::ai::test_support::{java_sound_recipient, server as test_server};
        use lodatium_data::Block;
        use lodatium_data::item::Item;
        use lodatium_world::world::BlockFlags;

        let folder = tempfile::tempdir()?;
        let pack_dir = folder
            .path()
            .join("datapacks/slot_test/data/slot_test/slot_source");
        std::fs::create_dir_all(&pack_dir)?;
        std::fs::write(
            folder.path().join("datapacks/slot_test/pack.mcmeta"),
            r#"{"pack":{"pack_format":61,"description":"slot test"}}"#,
        )?;
        std::fs::write(
            pack_dir.join("diamonds_hotbar.json"),
            r#"{"type":"minecraft:filtered","item_filter":{"items":"minecraft:diamond"},"slot_source":{"type":"minecraft:slot_range","slots":"hotbar.*"}}"#,
        )?;

        let server = test_server(&folder).await?;
        let world = server
            .worlds
            .load()
            .first()
            .cloned()
            .ok_or("missing overworld")?;
        let (player, _peer) = java_sound_recipient(&server, &world, "slot_tester")?;
        player
            .inventory()
            .set_stack(0, ItemStack::new(2, &Item::DIAMOND));
        player
            .inventory()
            .set_stack(1, ItemStack::new(1, &Item::DIRT));
        player
            .inventory()
            .set_stack(2, ItemStack::new(4, &Item::DIAMOND));

        let pos = BlockPos::new(0, 64, 0);
        world.level.insert_loaded_chunk(
            Vector2::new(0, 0),
            lodatium_world::chunk::ChunkData::empty_sync(0, 0),
        );
        world.set_block_state(&pos, Block::CHEST.default_state.id, BlockFlags::empty());
        let chest = Arc::new(ChestBlockEntity::new(pos));
        chest.set_stack(0, ItemStack::new(1, &Item::IRON_INGOT));
        chest.set_stack(5, ItemStack::new(3, &Item::GOLD_INGOT));
        world.add_block_entity(chest);

        let mut dispatcher = CommandDispatcher::new();
        register(&mut dispatcher, &PermissionRegistry::default());
        let source = crate::command::CommandSender::Console
            .into_source(&server)
            .with_world(world.clone())
            .with_entity(player.clone());

        let run = |cmd: &str| -> Result<i32, String> {
            let parsed = dispatcher.parse_input(cmd, &source);
            assert!(parsed.errors.is_empty(), "{cmd}: {:?}", parsed.errors);
            assert_eq!(
                parsed.reader.remaining_length(),
                0,
                "{cmd}: unparsed={:?}",
                parsed.reader.remaining_part()
            );
            let built = parsed.context.build(cmd);
            let exec = built.command.as_ref().expect("command built");
            exec.execute(&built).map_err(|e| format!("{e:?}"))
        };

        // Shorthand slot range on entity: 3 non-empty hotbar slots.
        assert_eq!(run("execute if slots entity @s hotbar.*")?, 3);
        assert!(run("execute unless slots entity @s hotbar.*").is_err());

        // Offhand is empty.
        assert!(run("execute if slots entity @s weapon.offhand").is_err());
        assert_eq!(run("execute unless slots entity @s weapon.offhand")?, 1);

        // Hold an item in offhand -> if passes, unless fails.
        player
            .inventory()
            .set_stack(40, ItemStack::new(1, &Item::SHIELD));
        assert_eq!(run("execute if slots entity @s weapon.offhand")?, 1);
        assert!(run("execute unless slots entity @s weapon.offhand").is_err());

        // Block container shorthand: 2 non-empty slots.
        assert_eq!(run("execute if slots block 0 64 0 container.*")?, 2);
        assert!(run("execute unless slots block 0 64 0 container.*").is_err());

        // Inline SNBT filtered + limit_slots.
        assert_eq!(
            run(
                r#"execute if slots entity @s {type:"filtered",item_filter:{items:"minecraft:diamond"},slot_source:{type:"slot_range",slots:"hotbar.*"}}"#
            )?,
            2
        );
        assert_eq!(
            run(
                r#"execute if slots entity @s {type:"limit_slots",limit:1,slot_source:{type:"filtered",item_filter:{items:"minecraft:diamond"},slot_source:{type:"slot_range",slots:"hotbar.*"}}}"#
            )?,
            1
        );

        // Datapack slot_source reference.
        assert_eq!(
            run("execute if slots entity @s slot_test:diamonds_hotbar")?,
            2
        );

        for world in server.worlds.load().iter() {
            world.shutdown().await?;
        }
        Ok(())
    }
}
