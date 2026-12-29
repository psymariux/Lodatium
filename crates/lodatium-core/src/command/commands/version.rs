use lodatium_data::packet::CURRENT_MC_VERSION;
use lodatium_data::translation;
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;
use lodatium_world::world_info::MAXIMUM_SUPPORTED_WORLD_DATA_VERSION;

use crate::command::argument_builder::{ArgumentBuilder, command};
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

const DESCRIPTION: &str = "Prints the server version information.";
const PERMISSION: &str = "minecraft:command.version";

struct VersionExecutor;

impl CommandExecutor for VersionExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let version_name = CURRENT_MC_VERSION.to_string();
        let protocol = CURRENT_MC_VERSION.protocol_version().to_string();
        let data_version = MAXIMUM_SUPPORTED_WORLD_DATA_VERSION.to_string();

        let lines = [
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_HEADER,
                translation::java::COMMANDS_VERSION_HEADER,
                [],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_ID,
                translation::java::COMMANDS_VERSION_ID,
                [TextComponent::text(version_name.clone())],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_NAME,
                translation::java::COMMANDS_VERSION_NAME,
                [TextComponent::text(version_name)],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_DATA,
                translation::java::COMMANDS_VERSION_DATA,
                [TextComponent::text(data_version)],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_SERIES,
                translation::java::COMMANDS_VERSION_SERIES,
                [TextComponent::text("main")],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_PROTOCOL,
                translation::java::COMMANDS_VERSION_PROTOCOL,
                [
                    TextComponent::text(protocol.clone()),
                    TextComponent::text(format!("0x{:x}", CURRENT_MC_VERSION.protocol_version())),
                ],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_PACK_RESOURCE,
                translation::java::COMMANDS_VERSION_PACK_RESOURCE,
                [TextComponent::text(protocol.clone())],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_PACK_DATA,
                translation::java::COMMANDS_VERSION_PACK_DATA,
                [TextComponent::text(protocol)],
            ),
            TextComponent::translate_cross(
                translation::java::COMMANDS_VERSION_STABLE_YES,
                translation::java::COMMANDS_VERSION_STABLE_YES,
                [],
            ),
        ];

        for line in lines {
            context.source.send_feedback(line, false);
        }
        Ok(1)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("version", DESCRIPTION)
            .requires(PERMISSION)
            .executes(VersionExecutor),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CommandSender;
    use crate::entity::ai::test_support;

    #[tokio::test]
    async fn version_command_reports_version_info() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let source = CommandSender::Console.into_source(&server);
        let result = server
            .command_dispatcher
            .load()
            .execute_input("version", &source)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(result, 1);
        assert!(
            server
                .permission_manager
                .registry
                .has_permission(PERMISSION)
        );
        Ok(())
    }
}
