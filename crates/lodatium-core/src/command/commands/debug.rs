use std::fs;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use lodatium_data::translation;
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;

use crate::command::CommandSender;
use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::function::FunctionArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::data::datapack::is_nested_function_call;
use crate::server::debug_profiler::{StartDebugProfileError, StopDebugProfileError};

const DESCRIPTION: &str = "Starts or stops a tick profiling session.";
const PERMISSION: &str = "minecraft:command.debug";

const ALREADY_RUNNING_ERROR_TYPE: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_DEBUG_ALREADYRUNNING,
    translation::java::COMMANDS_DEBUG_ALREADYRUNNING,
);

const NOT_RUNNING_ERROR_TYPE: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_DEBUG_NOTRUNNING,
    translation::bedrock::COMMANDS_DEBUG_NOTSTARTED,
);

const NO_RECURSION_ERROR_TYPE: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_DEBUG_FUNCTION_NORECURSION,
    translation::java::COMMANDS_DEBUG_FUNCTION_NORECURSION,
);

const FUNCTION_ERROR_TYPE: CommandErrorType<1> = CommandErrorType::new("%s", "%s");

struct DebugFunctionExecutor;

impl CommandExecutor for DebugFunctionExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        if is_nested_function_call() {
            return Err(NO_RECURSION_ERROR_TYPE.create_without_context());
        }
        let name = FunctionArgumentType::get(context, "name")?;
        let server = context.server();
        let exec_result = server
            .datapack_manager
            .execute_function_with_args(server, &context.source, name, None)
            .map_err(|err| {
                FUNCTION_ERROR_TYPE.create_without_context(TextComponent::text(format!("{err:?}")))
            })?;
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let dir = server.basic_config.get_world_path().join("debug");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(format!("debug-report-{unix_ms}.txt"));
        let report = format!(
            "function={name}\nexecuted_commands={}\n",
            exec_result.executed_commands
        );
        let _ = fs::write(&path, report);
        let key = if name.starts_with('#') {
            translation::java::COMMANDS_DEBUG_FUNCTION_SUCCESS_MULTIPLE
        } else {
            translation::java::COMMANDS_DEBUG_FUNCTION_SUCCESS_SINGLE
        };
        context.source.send_feedback(
            TextComponent::translate_cross(
                key,
                key,
                [
                    TextComponent::text(exec_result.executed_commands.to_string()),
                    TextComponent::text(name.to_owned()),
                    TextComponent::text(path.display().to_string()),
                ],
            ),
            true,
        );
        Ok(i32::try_from(exec_result.executed_commands).unwrap_or(i32::MAX))
    }
}

struct DebugStartExecutor;

impl CommandExecutor for DebugStartExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let server = context.server();
        let current_tick = server.tick_count.load(Ordering::Relaxed);
        server.debug_profiler.start(current_tick).map_err(
            |StartDebugProfileError::AlreadyRunning| {
                ALREADY_RUNNING_ERROR_TYPE.create_without_context()
            },
        )?;

        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_DEBUG_STARTED,
                translation::bedrock::COMMANDS_DEBUG_START,
                [],
            ),
            true,
        );

        Ok(1)
    }
}

struct DebugStopExecutor;

impl CommandExecutor for DebugStopExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let server = context.server();
        let current_tick = server.tick_count.load(Ordering::Relaxed);
        let result = server.debug_profiler.stop(current_tick).map_err(
            |StopDebugProfileError::NotRunning| NOT_RUNNING_ERROR_TYPE.create_without_context(),
        )?;

        let seconds = result.duration.as_secs_f64();
        let tps = result.ticks_per_second();
        let arguments = [
            TextComponent::text(format!("{seconds:.2}")),
            TextComponent::text(result.ticks.to_string()),
            TextComponent::text(format!("{tps:.2}")),
        ];
        let feedback = if matches!(context.source.output, CommandSender::Player(_)) {
            TextComponent::translate_cross(
                translation::java::COMMANDS_DEBUG_STOPPED,
                translation::bedrock::COMMANDS_DEBUG_STOP,
                arguments,
            )
        } else {
            // Bedrock's debug-stop translation uses printf-style placeholders that the
            // server-side console renderer cannot resolve. Non-player command sources need
            // an already-rendered message; players still receive their native translation.
            TextComponent::text(format!(
                "Stopped tick profiling after {seconds:.2} second(s) and {} tick(s) ({tps:.2} tick(s) per second)",
                result.ticks
            ))
        };
        context.source.send_feedback(feedback, true);

        Ok(result.command_result())
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Three),
    ));

    dispatcher.register(
        command("debug", DESCRIPTION)
            .requires(PERMISSION)
            .then(literal("start").executes(DebugStartExecutor))
            .then(literal("stop").executes(DebugStopExecutor))
            .then(
                literal("function")
                    .then(argument("name", FunctionArgumentType).executes(DebugFunctionExecutor)),
            ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;

    #[tokio::test]
    async fn debug_function_reports_missing_function_error()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let source = CommandSender::Console.into_source(&server);
        assert!(
            server
                .command_dispatcher
                .load()
                .execute_input("debug function test:missing", &source)
                .is_err()
        );
        Ok(())
    }
}
