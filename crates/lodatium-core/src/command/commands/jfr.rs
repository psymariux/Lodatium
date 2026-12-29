use std::fs;
use std::sync::atomic::Ordering;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use lodatium_data::translation;
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;

use crate::command::argument_builder::{ArgumentBuilder, command, literal};
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

const DESCRIPTION: &str = "Starts or stops a JFR profiling session.";
const PERMISSION: &str = "minecraft:command.jfr";

const START_FAILED_ERROR: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_JFR_START_FAILED,
    translation::java::COMMANDS_JFR_START_FAILED,
);
const DUMP_FAILED_ERROR: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_JFR_DUMP_FAILED,
    translation::java::COMMANDS_JFR_DUMP_FAILED,
);

/// Tracks an active `/jfr` profiling session independently of `/debug` and `/perf`.
#[derive(Debug, Default)]
pub struct JfrProfiler {
    active: Option<(Instant, i32)>,
}

impl JfrProfiler {
    pub fn start(&mut self, current_tick: i32) -> bool {
        if self.active.is_some() {
            return false;
        }
        self.active = Some((Instant::now(), current_tick));
        true
    }

    pub fn stop(&mut self, current_tick: i32) -> Option<(std::time::Duration, i32)> {
        let (started, start_tick) = self.active.take()?;
        Some((started.elapsed(), current_tick.saturating_sub(start_tick)))
    }
}

struct JfrStartExecutor;

impl CommandExecutor for JfrStartExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let server = context.server();
        let current_tick = server.tick_count.load(Ordering::Relaxed);
        let started = server
            .jfr_profiler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .start(current_tick);
        if !started {
            return Err(START_FAILED_ERROR.create_without_context());
        }
        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_JFR_STARTED,
                translation::java::COMMANDS_JFR_STARTED,
                [],
            ),
            true,
        );
        Ok(1)
    }
}

struct JfrStopExecutor;

impl CommandExecutor for JfrStopExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let server = context.server();
        let current_tick = server.tick_count.load(Ordering::Relaxed);
        let result = server
            .jfr_profiler
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stop(current_tick);
        let Some((duration, ticks)) = result else {
            return Err(DUMP_FAILED_ERROR.create_without_context());
        };
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let dir = server.basic_config.get_world_path().join("debug");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(format!("jfr-{unix_ms}.txt"));
        let report = format!("duration_ms={}\nticks={ticks}\n", duration.as_millis());
        let _ = fs::write(&path, report);
        let path_str = path.display().to_string();
        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_JFR_STOPPED,
                translation::java::COMMANDS_JFR_STOPPED,
                [TextComponent::text(path_str)],
            ),
            true,
        );
        Ok(1)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Four),
    ));

    dispatcher.register(
        command("jfr", DESCRIPTION)
            .requires(PERMISSION)
            .then(literal("start").executes(JfrStartExecutor))
            .then(literal("stop").executes(JfrStopExecutor)),
    );
}

#[cfg(test)]
mod tests {
    use crate::command::CommandSender;
    use crate::entity::ai::test_support;

    #[tokio::test]
    async fn jfr_start_and_stop_manage_session_and_report_errors()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();

        assert!(dispatcher.execute_input("jfr stop", &source).is_err());
        assert_eq!(
            dispatcher
                .execute_input("jfr start", &source)
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert!(dispatcher.execute_input("jfr start", &source).is_err());
        assert_eq!(
            dispatcher
                .execute_input("jfr stop", &source)
                .map_err(|e| format!("{e:?}"))?,
            1
        );
        assert!(dispatcher.execute_input("jfr stop", &source).is_err());
        let debug_dir = server.basic_config.get_world_path().join("debug");
        assert!(debug_dir.exists());
        Ok(())
    }
}
