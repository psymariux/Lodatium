use lodatium_data::translation;
use lodatium_nbt::compound::NbtCompound;
use lodatium_nbt::tag::NbtTag;
use lodatium_util::PermissionLvl;
use lodatium_util::identifier::Identifier;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::coordinates::block_pos::BlockPosArgumentType;
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::argument_types::function::FunctionArgumentType;
use crate::command::argument_types::identifier::IdentifierArgumentType;
use crate::command::argument_types::nbt::NbtCompoundArgumentType;
use crate::command::argument_types::nbt_path::NbtPathArgumentType;
use crate::command::commands::data::{
    BlockDataAccessor, DataAccessor, EntityDataAccessor, StorageDataAccessor,
};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::ReturnValue;
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::errors::error_types::{CommandErrorType, LiteralCommandErrorType};
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::data::datapack::{FunctionRunError, is_nested_function_call, override_next_call_result};

const DESCRIPTION: &str = "Runs commands found in the corresponding function files.";
const PERMISSION: &str = "minecraft:command.function";

static ERROR_UNKNOWN_FUNCTION: CommandErrorType<1> = CommandErrorType::new(
    translation::java::ARGUMENTS_FUNCTION_UNKNOWN,
    translation::java::ARGUMENTS_FUNCTION_UNKNOWN,
);

static ERROR_CHAIN_LIMIT_EXCEEDED: LiteralCommandErrorType =
    LiteralCommandErrorType::new("Maximum number of nested function calls reached");

static ERROR_COMMAND_CHAIN_LIMIT_EXCEEDED: LiteralCommandErrorType =
    LiteralCommandErrorType::new("Maximum number of commands in a function chain reached");

static ERROR_MACRO_ARGS_REQUIRED: LiteralCommandErrorType =
    LiteralCommandErrorType::new("Macro function requires a compound argument");

static ERROR_ARGUMENT_NOT_COMPOUND: LiteralCommandErrorType =
    LiteralCommandErrorType::new("Macro data source must resolve to a compound tag");

static ERROR_MACRO_INSTANTIATION: CommandErrorType<1> = CommandErrorType::new("%s", "%s");

struct FunctionSuggestionProvider;

impl SuggestionProvider for FunctionSuggestionProvider {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        let server = context.server();
        let function_names = server.datapack_manager.get_function_names();
        for name in function_names {
            builder = builder.suggest(name);
        }
        builder.build()
    }
}

#[derive(Clone, Copy)]
enum MacroSourceKind {
    None,
    InlineCompound,
    Block { has_path: bool },
    Entity { has_path: bool },
    Storage { has_path: bool },
}

#[inline(never)]
fn resolve_macro_args(
    context: &CommandContext,
    kind: MacroSourceKind,
) -> Result<Option<NbtCompound>, CommandSyntaxError> {
    match kind {
        MacroSourceKind::None => Ok(None),
        MacroSourceKind::InlineCompound => {
            let nbt = NbtCompoundArgumentType::get(context, "arguments")?.clone();
            Ok(Some(nbt))
        }
        MacroSourceKind::Block { has_path } => {
            let pos = BlockPosArgumentType::get_block_pos(context, "sourcePos")?;
            let world = context.source.world().clone();
            let accessor = BlockDataAccessor::new(pos, world)?;
            extract_compound_from_accessor(context, &accessor, has_path).map(Some)
        }
        MacroSourceKind::Entity { has_path } => {
            let entity = EntityArgumentType::get_entity(context, "source")?;
            let accessor = EntityDataAccessor::new(entity);
            extract_compound_from_accessor(context, &accessor, has_path).map(Some)
        }
        MacroSourceKind::Storage { has_path } => {
            let id = context.get_argument::<Identifier>("source")?.to_string();
            let accessor = StorageDataAccessor::new(id, context.server().clone());
            extract_compound_from_accessor(context, &accessor, has_path).map(Some)
        }
    }
}

#[inline(never)]
pub fn map_function_run_error(name_str: &str, err: FunctionRunError) -> CommandSyntaxError {
    match err {
        FunctionRunError::ChainLimitExceeded => ERROR_CHAIN_LIMIT_EXCEEDED.create_without_context(),
        FunctionRunError::CommandChainLimitExceeded => {
            ERROR_COMMAND_CHAIN_LIMIT_EXCEEDED.create_without_context()
        }
        FunctionRunError::MacroArgumentsRequired(_) => {
            ERROR_MACRO_ARGS_REQUIRED.create_without_context()
        }
        FunctionRunError::MacroSubstitution(msg) => {
            ERROR_MACRO_INSTANTIATION.create_without_context(TextComponent::text(msg))
        }
        FunctionRunError::Unknown(_) => {
            ERROR_UNKNOWN_FUNCTION.create_without_context(TextComponent::text(name_str.to_owned()))
        }
    }
}

fn extract_compound_from_accessor(
    context: &CommandContext,
    accessor: &dyn DataAccessor,
    has_path: bool,
) -> Result<NbtCompound, CommandSyntaxError> {
    let root = accessor.get_data()?;
    if !has_path {
        return Ok(root);
    }
    let path = NbtPathArgumentType::get(context, "path")?;
    let root_tag = NbtTag::Compound(root);
    let matches = path.get(&root_tag)?;
    if matches.len() != 1 {
        return Err(ERROR_ARGUMENT_NOT_COMPOUND.create_without_context());
    }
    match &matches[0] {
        NbtTag::Compound(compound) => Ok(compound.clone()),
        _ => Err(ERROR_ARGUMENT_NOT_COMPOUND.create_without_context()),
    }
}

struct FunctionExecutor {
    macro_source: MacroSourceKind,
}

impl CommandExecutor for FunctionExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name_str = FunctionArgumentType::get(context, "name")?;
        let server = context.server();

        let exec_result = if matches!(self.macro_source, MacroSourceKind::None) {
            server.datapack_manager.execute_function_with_args(
                server,
                &context.source,
                name_str,
                None,
            )
        } else {
            let args = resolve_macro_args(context, self.macro_source)?;
            server.datapack_manager.execute_function_with_args(
                server,
                &context.source,
                name_str,
                args.as_ref(),
            )
        }
        .map_err(|err| map_function_run_error(name_str, err))?;

        let (return_code, was_explicit_return) = match exec_result.return_value {
            Some(ReturnValue::Success(value)) => (value, true),
            Some(ReturnValue::Failure) => {
                override_next_call_result(ReturnValue::Failure);
                (0, true)
            }
            None => (exec_result.executed_commands as i32, false),
        };

        // Only the outermost call reports a result, or unwinding prints one line per level.
        if !is_nested_function_call() && !was_explicit_return {
            let success = if name_str.starts_with('#') {
                translation::java::COMMANDS_FUNCTION_SUCCESS_MULTIPLE
            } else {
                translation::java::COMMANDS_FUNCTION_SUCCESS_SINGLE
            };
            context.source.send_feedback(
                TextComponent::translate_cross(
                    success,
                    success,
                    [
                        TextComponent::text(exec_result.executed_commands.to_string()),
                        TextComponent::text(name_str.to_string()),
                    ],
                ),
                true,
            );
        }

        Ok(return_code)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    let with_node = literal("with")
        .then(
            literal("block").then(
                argument("sourcePos", BlockPosArgumentType)
                    .executes(FunctionExecutor {
                        macro_source: MacroSourceKind::Block { has_path: false },
                    })
                    .then(
                        argument("path", NbtPathArgumentType).executes(FunctionExecutor {
                            macro_source: MacroSourceKind::Block { has_path: true },
                        }),
                    ),
            ),
        )
        .then(
            literal("entity").then(
                argument("source", EntityArgumentType::Entity)
                    .executes(FunctionExecutor {
                        macro_source: MacroSourceKind::Entity { has_path: false },
                    })
                    .then(
                        argument("path", NbtPathArgumentType).executes(FunctionExecutor {
                            macro_source: MacroSourceKind::Entity { has_path: true },
                        }),
                    ),
            ),
        )
        .then(
            literal("storage").then(
                argument("source", IdentifierArgumentType)
                    .executes(FunctionExecutor {
                        macro_source: MacroSourceKind::Storage { has_path: false },
                    })
                    .then(
                        argument("path", NbtPathArgumentType).executes(FunctionExecutor {
                            macro_source: MacroSourceKind::Storage { has_path: true },
                        }),
                    ),
            ),
        );

    dispatcher.register(
        command("function", DESCRIPTION).requires(PERMISSION).then(
            argument("name", FunctionArgumentType)
                .suggests(FunctionSuggestionProvider)
                .executes(FunctionExecutor {
                    macro_source: MacroSourceKind::None,
                })
                .then(
                    argument("arguments", NbtCompoundArgumentType).executes(FunctionExecutor {
                        macro_source: MacroSourceKind::InlineCompound,
                    }),
                )
                .then(with_node),
        ),
    );
}
