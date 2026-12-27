use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::dialog::{DialogArg, DialogArgumentType};
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::plugin::api::events::dialog::dialog_clear::DialogClearEvent;
use lodatium_protocol::IdOr;
use lodatium_protocol::java::client::dialog::DialogNBT;
use lodatium_protocol::java::client::play::{CPlayClearDialog, CPlayShowDialog};
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;

const DESCRIPTION: &str = "Manages player dialog screens.";
const PERMISSION: &str = "minecraft:command.dialog";

const ARG_TARGETS: &str = "targets";
const ARG_DIALOG: &str = "dialog";

static ERROR_UNKNOWN_DIALOG: CommandErrorType<1> =
    CommandErrorType::new("argument.resource.not_found", "Unknown dialog '%s'");

struct DialogSuggestionProvider;

impl SuggestionProvider for DialogSuggestionProvider {
    fn suggest(
        &self,
        context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        for id in context
            .server()
            .datapack_manager
            .dynamic_registry_manager
            .get_all_entry_ids("minecraft:dialog")
        {
            builder = builder.suggest(id);
        }
        builder.build()
    }
}

struct DialogClearExecutor;

impl CommandExecutor for DialogClearExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let targets = EntityArgumentType::get_players(context, ARG_TARGETS)?;

        let count = targets.len();
        let packet = CPlayClearDialog::new();
        let server = context.server();
        for player in &targets {
            let event = server
                .plugin_manager
                .fire_blocking(server, DialogClearEvent::new(player.clone()));
            if !event.cancelled {
                player.try_send_client_packet(&packet);
            }
        }

        let msg = if count == 1 {
            TextComponent::text(format!(
                "Cleared dialog for {}",
                targets[0].gameprofile.name
            ))
        } else {
            TextComponent::text(format!("Cleared dialogs for {count} players"))
        };
        context.source.send_feedback(msg, true);

        Ok(count as i32)
    }
}

struct DialogShowExecutor;

impl CommandExecutor for DialogShowExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let targets = EntityArgumentType::get_players(context, ARG_TARGETS)?;
        let dialog_arg = DialogArgumentType::get(context, ARG_DIALOG)?;
        let count = targets.len();

        match dialog_arg {
            DialogArg::Nbt(compound) => {
                let dialog_nbt = DialogNBT::from_nbt(compound);
                let packet = CPlayShowDialog::new(IdOr::Value(dialog_nbt));

                for player in &targets {
                    player.try_send_client_packet(&packet);
                }
            }
            DialogArg::Id(id) => {
                let id_str = id.to_string();
                let raw_id = context
                    .server()
                    .datapack_manager
                    .dynamic_registry_manager
                    .get_raw_id("minecraft:dialog", &id_str)
                    .ok_or_else(|| {
                        ERROR_UNKNOWN_DIALOG.create_without_context(TextComponent::text(id_str))
                    })?;
                let raw_id_u16 = u16::try_from(raw_id).map_err(|_| {
                    ERROR_UNKNOWN_DIALOG.create_without_context(TextComponent::text(id.to_string()))
                })?;
                let packet = CPlayShowDialog::new(IdOr::Id(raw_id_u16));

                for player in &targets {
                    player.try_send_client_packet(&packet);
                }
            }
        }

        let msg = if count == 1 {
            TextComponent::text(format!("Showed dialog to {}", targets[0].gameprofile.name))
        } else {
            TextComponent::text(format!("Showed dialog to {count} players"))
        };
        context.source.send_feedback(msg, true);

        Ok(count as i32)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("dialog", DESCRIPTION)
            .requires(PERMISSION)
            .then(literal("clear").then(
                argument(ARG_TARGETS, EntityArgumentType::Players).executes(DialogClearExecutor),
            ))
            .then(
                literal("show").then(
                    argument(ARG_TARGETS, EntityArgumentType::Players).then(
                        argument(ARG_DIALOG, DialogArgumentType)
                            .suggests(DialogSuggestionProvider)
                            .executes(DialogShowExecutor),
                    ),
                ),
            ),
    );
}
