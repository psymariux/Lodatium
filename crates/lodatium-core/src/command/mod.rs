#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::block::entities::BlockEntity;
use crate::block::entities::command_block::CommandBlockEntity;
pub use crate::command::context::command_source::CommandSource;
use crate::entity::EntityBase;
use crate::entity::player::{Player, SpamType};
use crate::plugin::api::events::server::unknown_command::UnknownCommandEvent;
use crate::plugin::player::player_command_preprocess::PlayerCommandPreprocessEvent;
use crate::server::Server;
use crate::world::World;
use lodatium_data::{
    Block,
    block_properties::{BlockProperties, CommandBlockLikeProperties, Facing},
    dimension::Dimension,
};
use lodatium_macros::send_cancellable_blocking;
use lodatium_util::math::vector2::Vector2;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::permission::{PermissionDefault, PermissionLvl};
use lodatium_util::text::TextComponent;
use lodatium_util::text::color::{Color, NamedColor};
use lodatium_util::translation::Locale;
use tracing::info;

pub use lodatium_command::*;

/// `CommandDispatcher::handle_command`, letting plugins answer for a command that does not exist.
pub fn handle_command(server: &Arc<Server>, source: &CommandSource, input: &str) {
    let dispatcher = server.command_dispatcher.load();
    if server.plugin_manager.has_handlers::<UnknownCommandEvent>() {
        let line = input.strip_prefix('/').unwrap_or(input);
        let exists = [input, line].iter().any(|line| {
            let name = line.split_whitespace().next().unwrap_or("");
            dispatcher.has_command(name) && !dispatcher.is_disabled(name)
        });
        if !exists {
            // Nothing runs for a command that does not exist, this only builds the error.
            let Err(error) = dispatcher.execute_input(line, source) else {
                return;
            };
            let reply = error.message.clone().color(Color::Named(NamedColor::Red));
            let event = UnknownCommandEvent::new(
                source.name.clone(),
                line.to_string(),
                Some(reply.clone()),
            );
            let event = server.plugin_manager.fire_blocking(server, event);
            if event.message.as_ref() == Some(&reply) {
                dispatcher::CommandDispatcher::send_error_to_source(source, error, line);
            } else if let Some(message) = event.message {
                source.send_message(message);
            }
            return;
        }
    }
    dispatcher.handle_command(source, input);
}

/// Runs a command typed by a player. Called from the tick, while nothing else ticks.
pub fn handle_player_command(server: &Arc<Server>, player: &Arc<Player>, command: String) {
    player.update_last_action_time();
    if player.check_chat_spam(server, SpamType::Command) {
        return;
    }
    send_cancellable_blocking! {{
        server;
        PlayerCommandPreprocessEvent {
            player: player.clone(),
            command,
            cancelled: false
        };

        'after: {
            let command = event.command;
            let source = player.get_command_source(server);
            if runs_off_tick(server, &command) {
                let (server, command) = (server.clone(), command.clone());
                server.clone().spawn_blocking_task(move || {
                    handle_command(&server, &source, &command);
                });
            } else {
                handle_command(server, &source, &command);
            }

            if server.advanced_config.commands.log_console {
                info!(
                    "Player ({}): executed command /{}",
                    player.gameprofile.name,
                    command
                );
            }
        }
    }}
}

/// `/locate` can search for seconds and only reads the world generator and the POIs. A plugin's
/// handler may await anything, even what only the tick can bring about.
fn runs_off_tick(server: &Server, input: &str) -> bool {
    let dispatcher = server.command_dispatcher.load();
    let line = input.strip_prefix('/').unwrap_or(input);
    [input, line].iter().any(|line| {
        let name = line.split_whitespace().next().unwrap_or("");
        name.eq_ignore_ascii_case("locate") || dispatcher.is_plugin_command(name)
    })
}

pub mod argument_builder;
pub mod argument_types;
pub mod client_suggestions;
pub mod commands;
pub mod context;
pub mod node;
pub mod text_resolve;

pub mod dispatcher {
    pub use lodatium_command::dispatcher::*;
    pub type CommandDispatcher =
        lodatium_command::dispatcher::CommandDispatcher<crate::command::CommandSource>;
}
pub mod errors {
    pub use lodatium_command::errors::*;
}
pub mod parser {
    pub use lodatium_command::parser::*;
}
pub mod snbt {
    pub use lodatium_command::snbt::*;
}
pub mod string_reader {
    pub use lodatium_command::string_reader::*;
}
pub mod suggestion {
    pub use lodatium_command::suggestion::*;

    pub mod provider {
        use crate::command::context::command_context::CommandContext;
        use crate::command::context::command_source::CommandSource;
        use lodatium_command::suggestion::suggestions::{Suggestions, SuggestionsBuilder};

        pub type SuggestionProviderResult = Suggestions;

        pub trait SuggestionProvider: Send + Sync {
            fn suggest(
                &self,
                context: &CommandContext,
                builder: SuggestionsBuilder,
            ) -> SuggestionProviderResult;
        }

        pub struct SuggestionProviderAdapter<T>(pub T);

        impl<T: SuggestionProvider>
            lodatium_command::suggestion::provider::SuggestionProvider<CommandSource>
            for SuggestionProviderAdapter<T>
        {
            fn suggest(
                &self,
                context: &lodatium_command::context::command_context::CommandContext<
                    '_,
                    CommandSource,
                >,
                builder: SuggestionsBuilder,
            ) -> SuggestionProviderResult {
                self.0.suggest(context, builder)
            }
        }
    }
}

/// Whether console command output is broadcast to online operators.
///
/// Set from [`CommandsConfig::broadcast_console_to_ops`] during server startup.
/// Defaults to `true` for vanilla compatibility.
static BROADCAST_CONSOLE_TO_OPS: AtomicBool = AtomicBool::new(true);

/// Initializes the console broadcast setting from server configuration.
///
/// Called once during server startup. Subsequent calls are ignored.
pub fn set_broadcast_console_to_ops(value: bool) {
    BROADCAST_CONSOLE_TO_OPS.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Represents the source of a command execution.
///
/// Different senders have different permissions, output targets, and
/// positions in the world. This enum abstracts those differences for the
/// command dispatcher.
#[derive(Clone)]
pub enum CommandSender {
    /// The local server terminal/console.
    ///
    /// This sender typically has absolute permissions (bypass) and
    /// outputs directly to the server logs.
    Console,
    /// A player currently connected to the server.
    ///
    /// Contains a reference to the [Player] struct to access their
    /// location, permissions, and session.
    Player(Arc<Player>),
    /// A Command Block or Command Block Minecart.
    ///
    /// Contains the block entity responsible for the command and the
    /// world context it exists in for coordinate-relative execution (e.g., `~ ~ ~`).
    CommandBlock(Arc<CommandBlockEntity>, Arc<World>, Arc<AtomicBool>),
    /// A remote console (RCON) client with a captured output buffer.
    Rcon(Arc<Mutex<String>>),
    /// Nothingness. Anything sent to this sender is void.
    /// Has the same permissions as that of `CommandBlock`.
    Dummy,
}

impl fmt::Display for CommandSender {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Console => f.write_str("Server"),
            Self::Player(p) => f.write_str(&p.gameprofile.name),
            Self::CommandBlock(entity, ..) => f.write_str(&entity.name().get_text()),
            Self::Rcon(_) => f.write_str("Rcon"),
            Self::Dummy => Ok(()),
        }
    }
}

impl CommandSender {
    /// Creates an RCON command sender and returns the shared output buffer.
    #[must_use]
    pub fn rcon() -> (Self, Arc<Mutex<String>>) {
        let buffer = Arc::new(Mutex::new(String::new()));
        (Self::Rcon(buffer.clone()), buffer)
    }

    pub(crate) fn command_block(entity: Arc<CommandBlockEntity>, world: Arc<World>) -> Self {
        let open = entity.track_output.load(Ordering::Relaxed);
        Self::CommandBlock(entity, world, Arc::new(AtomicBool::new(open)))
    }

    /// Cloned sources must stop delivering feedback when this execution ends.
    pub(crate) fn close_command_block_output(&self) {
        if let Self::CommandBlock(_, _, open) = self {
            open.store(false, Ordering::Release);
        }
    }

    pub fn send_message(&self, text: TextComponent) {
        match self {
            #[allow(clippy::print_stdout)]
            Self::Console => println!("{}", text.to_pretty_console()),
            Self::Player(c) => c.send_system_message(&text),
            Self::CommandBlock(block_entity, world, open) => {
                if !open.load(Ordering::Acquire) {
                    return;
                }
                let now = time::OffsetDateTime::now_local()
                    .unwrap_or_else(|_| time::OffsetDateTime::now_utc());
                let format = time::macros::format_description!("[hour]:[minute]:[second]");
                let timestamp = now
                    .format(&format)
                    .unwrap_or_else(|_| "00:00:00".to_string());

                block_entity.set_last_output(Some(
                    TextComponent::text(format!("[{timestamp}] ")).add_child(text),
                ));
                block_entity.dirty.store(true, Ordering::Relaxed);
                block_entity.on_updated(world);
            }
            Self::Rcon(buffer) => {
                let mut out = buffer
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                out.push_str(&text.to_pretty_console());
                out.push('\n');
            }
            Self::Dummy => {}
        }
    }

    pub fn set_success_count(&self, count: u32) {
        if let Self::CommandBlock(c, ..) = self {
            c.success_count
                .store(count, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[must_use]
    pub const fn is_player(&self) -> bool {
        matches!(self, Self::Player(_))
    }

    #[must_use]
    pub const fn is_console(&self) -> bool {
        matches!(self, Self::Console)
    }
    #[must_use]
    pub fn as_player(&self) -> Option<Arc<Player>> {
        match self {
            Self::Player(player) => Some(player.clone()),
            _ => None,
        }
    }

    /// prefer using `has_permission_lvl(lvl)`
    #[must_use]
    pub fn permission_lvl(&self) -> PermissionLvl {
        match self {
            Self::Console | Self::Rcon(_) => PermissionLvl::Four,
            Self::Player(p) => p.permission_lvl.load(),
            Self::CommandBlock(..) | Self::Dummy => PermissionLvl::Two,
        }
    }

    #[must_use]
    pub fn has_permission_lvl(&self, lvl: PermissionLvl) -> bool {
        match self {
            Self::Console | Self::Rcon(_) => true,
            Self::Player(p) => p.permission_lvl.load().ge(&lvl),
            Self::CommandBlock(..) | Self::Dummy => PermissionLvl::Two >= lvl,
        }
    }

    /// Check if the sender has a specific permission
    pub fn has_permission(&self, server: &Server, node: &str) -> bool {
        match self {
            Self::Console | Self::Rcon(_) => true, // Console and RCON always have all permissions
            Self::Player(p) => p.has_permission(server, node),
            Self::CommandBlock(..) | Self::Dummy => {
                let Some(p) = server.permission_manager.get_permission(node) else {
                    return false;
                };
                match p.default {
                    PermissionDefault::Allow => true,
                    PermissionDefault::Deny => false,
                    PermissionDefault::Op(o) => o <= PermissionLvl::Two,
                }
            }
        }
    }

    #[must_use]
    pub fn position(&self) -> Option<Vector3<f64>> {
        match self {
            Self::Console | Self::Rcon(_) | Self::Dummy => None,
            Self::Player(p) => Some(p.living_entity.entity.pos.load()),
            Self::CommandBlock(c, ..) => Some(c.get_position().to_centered_f64()),
        }
    }

    #[must_use]
    pub fn rotation(&self) -> Option<(f32, f32)> {
        match self {
            Self::Console | Self::Rcon(_) | Self::Dummy => None,
            Self::Player(player) => Some(player.rotation()),
            Self::CommandBlock(command_block, world, _) => {
                let pos = command_block.get_position();
                let (chunk_coordinate, relative) = pos.chunk_and_chunk_relative_position();
                let state_id = world.level.read_chunk_sync(&chunk_coordinate, |chunk| {
                    chunk.section.get_block_absolute_y(
                        relative.x as usize,
                        relative.y,
                        relative.z as usize,
                    )
                })??;
                let block = Block::from_state_id(state_id);
                if !CommandBlockLikeProperties::handles_block_id(block.id) {
                    return None;
                }

                let props = CommandBlockLikeProperties::from_state_id(state_id);
                Some((0.0, command_block_y_rot(props.facing)))
            }
        }
    }

    #[must_use]
    pub fn world(&self) -> Option<Arc<World>> {
        match self {
            // These senders are not bound to a world. Use `world_or_first` to
            // fall back to the first world instead.
            Self::Console | Self::Rcon(_) | Self::Dummy => None,
            Self::Player(p) => Some(p.living_entity.entity.world.load_full()),
            Self::CommandBlock(_, w, _) => Some(w.clone()),
        }
    }

    /// Returns the world this sender acts in, falling back to the server's
    /// first world for senders that are not bound to one.
    ///
    /// Console and dummy senders have no world of their own, so like
    /// vanilla they operate on the first (overworld) world. Returns [`None`]
    /// only when the server has no worlds loaded at all.
    #[must_use]
    pub fn world_or_first(&self, server: &Server) -> Option<Arc<World>> {
        self.world()
            .or_else(|| server.worlds.load().first().cloned())
    }

    #[must_use]
    pub fn get_locale(&self) -> Locale {
        match self {
            Self::CommandBlock(..) | Self::Console | Self::Rcon(_) | Self::Dummy => Locale::EnUs, // Default locale for console
            Self::Player(player) => {
                Locale::from_str(&player.config.load().locale).unwrap_or(Locale::EnUs)
            }
        }
    }

    #[must_use]
    pub fn should_receive_feedback(&self) -> bool {
        match self {
            Self::CommandBlock(_, world, open) => {
                open.load(Ordering::Acquire)
                    && world.level_info.load().game_rules.send_command_feedback
            }
            Self::Player(player) => {
                player
                    .world()
                    .level_info
                    .load()
                    .game_rules
                    .send_command_feedback
            }
            Self::Console | Self::Rcon(_) => true,
            Self::Dummy => false,
        }
    }

    #[must_use]
    pub fn should_broadcast_console_to_ops(&self) -> bool {
        match self {
            Self::CommandBlock(_, world, open) => {
                open.load(Ordering::Acquire)
                    && world.level_info.load().game_rules.command_block_output
            }
            Self::Player(..) => true,
            Self::Console | Self::Rcon(_) => {
                BROADCAST_CONSOLE_TO_OPS.load(std::sync::atomic::Ordering::Relaxed)
            }
            Self::Dummy => false,
        }
    }

    #[must_use]
    pub fn should_track_output(&self) -> bool {
        match self {
            Self::Dummy => false,
            Self::Player(..) | Self::Console | Self::Rcon(_) => true,
            Self::CommandBlock(_, _, open) => open.load(Ordering::Acquire),
        }
    }

    #[must_use]
    pub fn into_source(self, server: &Arc<Server>) -> CommandSource {
        match self {
            Self::Console => {
                let (world, spawn_point) = Self::get_world_and_spawn_point(server);
                CommandSource::new(
                    Self::Console,
                    world,
                    None,
                    spawn_point,
                    Vector2::new(0.0, 0.0),
                    "Server".to_owned(),
                    TextComponent::text("Server"),
                    server.clone(),
                )
            }
            Self::Player(player) => CommandSource::new(
                Self::Player(player.clone()),
                player.world(),
                Some(player.clone()),
                player.position(),
                player.rotation().into(),
                player.get_display_name().get_text(),
                player.get_display_name(),
                server.clone(),
            ),
            Self::CommandBlock(command_entity, world, open) => {
                let pos = command_entity.position;

                let (_block, state_id) = world.get_block_and_state_id(&pos);
                let command_block_props = CommandBlockLikeProperties::from_state_id(state_id);
                let facing = command_block_props.facing;

                let name = command_entity.name();

                CommandSource::new(
                    Self::CommandBlock(command_entity, world.clone(), open),
                    world,
                    None,
                    pos.to_centered_f64(),
                    Vector2::new(0.0, command_block_y_rot(facing)),
                    name.clone().get_text(),
                    name,
                    server.clone(),
                )
            }
            Self::Rcon(buffer) => {
                let (world, spawn_point) = Self::get_world_and_spawn_point(server);
                CommandSource::new(
                    Self::Rcon(buffer),
                    world,
                    None,
                    spawn_point,
                    Vector2::new(0.0, 0.0),
                    "Rcon".to_owned(),
                    TextComponent::text("Rcon"),
                    server.clone(),
                )
            }
            Self::Dummy => {
                let (world, spawn_point) = Self::get_world_and_spawn_point(server);
                CommandSource::new(
                    Self::Dummy,
                    world,
                    None,
                    spawn_point,
                    Vector2::new(0.0, 0.0),
                    String::new(),
                    TextComponent::empty(),
                    server.clone(),
                )
            }
        }
    }

    fn get_world_and_spawn_point(server: &Arc<Server>) -> (Arc<World>, Vector3<f64>) {
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let spawn_point = {
            let level_data = world.level_info.load();

            Vector3::new(level_data.spawn_x, level_data.spawn_y, level_data.spawn_z)
        };

        (world, spawn_point.to_f64())
    }
}

const fn command_block_y_rot(facing: Facing) -> f32 {
    match facing {
        Facing::North => 180.0,
        Facing::South => 0.0,
        Facing::West => 90.0,
        Facing::East | Facing::Up | Facing::Down => 270.0,
    }
}

pub use context::command_context::CommandContext;
pub use node::dispatcher::CommandDispatcher;
pub use node::{Command, CommandExecutor, CommandExecutorResult};
