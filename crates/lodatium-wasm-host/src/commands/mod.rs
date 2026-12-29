use wasmtime::component::{Accessor, HasSelf, Resource};

use super::{AccessorExt, run_blocking};
use crate::state::{PluginHostState, WasmCommand, WasmCommandNode};
use crate::{
    commands::executor::{WasmCommandExecutor, WasmCommandSuggestionProvider},
    lodatium::{
        self,
        plugin::{
            command::{
                Arg, ArgumentType, Command, CommandNode, CommandSender, CommandSenderType,
                ConsumedArgs, PermissionLevel, StringType,
            },
            common::{BlockPos as WitBlockPos, Locale, Position},
            player::Player,
            text::TextComponent,
            world::World,
        },
    },
};
use lodatium_core::command::{
    argument_builder::{argument, literal},
    argument_types::{
        block::BlockArgumentType,
        block_predicate::BlockPredicateArgumentType,
        component::ComponentArgumentType,
        coordinates::{
            block_pos::BlockPosArgumentType, rotation::RotationArgumentType,
            vec2::Vec2ArgumentType, vec3::Vec3ArgumentType,
        },
        core::{
            bool::BoolArgumentType, double::DoubleArgumentType, float::FloatArgumentType,
            integer::IntegerArgumentType, long::LongArgumentType, string::StringArgumentType,
        },
        entity::EntityArgumentType,
        entity_anchor::EntityAnchorArgumentType,
        game_profile::GameProfileArgumentType,
        gamemode::GameModeArgumentType,
        identifier::IdentifierArgumentType,
        item::ItemStackArgumentType,
        item_predicate::ItemPredicateArgumentType,
        time::TimeArgumentType,
    },
};

pub mod executor;

impl lodatium::plugin::command::Host for PluginHostState {}

impl lodatium::plugin::command::HostConsumedArgs for PluginHostState {
    #[expect(clippy::too_many_lines)]
    fn get_value(
        &mut self,
        consumed_args: Resource<ConsumedArgs>,
        key: String,
    ) -> wasmtime::Result<Arg> {
        use crate::args::OwnedArg;

        let resource = self.get(&consumed_args)?;

        let Some(owned_arg) = resource.get(&key).cloned() else {
            return Ok(Arg::Simple(String::new()));
        };

        Ok(match owned_arg {
            OwnedArg::Simple(s) => Arg::Simple(s),
            OwnedArg::Msg(s) => Arg::Msg(s),
            OwnedArg::Bool(b) => Arg::Bool(b),
            OwnedArg::Item(s) => Arg::Item(s),
            OwnedArg::ItemPredicate(s) => Arg::ItemPredicate(s),
            OwnedArg::ResourceLocation(s) => Arg::ResourceLocation(s),
            OwnedArg::Block(s) => Arg::Block(s),
            OwnedArg::BlockPredicate(s) => Arg::BlockPredicate(s),
            OwnedArg::Time(t) => Arg::Time(t),
            OwnedArg::Num(n) => {
                use crate::args::{NotInBounds, Number};
                let convert_num = |n: Number| match n {
                    Number::F64(v) => lodatium::plugin::command::Number::Float64(v),
                    Number::F32(v) => lodatium::plugin::command::Number::Float32(v),
                    Number::I32(v) => lodatium::plugin::command::Number::Int32(v),
                    Number::I64(v) => lodatium::plugin::command::Number::Int64(v),
                };
                Arg::Num(n.map(convert_num).map_err(|e| match e {
                    NotInBounds::LowerBound(a, b) => {
                        lodatium::plugin::command::NotInBounds::LowerBound((
                            convert_num(a),
                            convert_num(b),
                        ))
                    }
                    NotInBounds::UpperBound(a, b) => {
                        lodatium::plugin::command::NotInBounds::UpperBound((
                            convert_num(a),
                            convert_num(b),
                        ))
                    }
                }))
            }
            OwnedArg::BlockPos(p) => Arg::BlockPos(WitBlockPos {
                x: p.0.x,
                y: p.0.y,
                z: p.0.z,
            }),
            OwnedArg::Pos3D(v) => Arg::Pos3d((v.x, v.y, v.z)),
            OwnedArg::Pos2D(v) => Arg::Pos2d((v.x, v.y)),
            OwnedArg::Rotation(a, b, c, d) => Arg::Rotation((a, b, c, d)),
            OwnedArg::GameMode(g) => Arg::Gamemode(match g {
                lodatium_util::GameMode::Survival => lodatium::plugin::common::GameMode::Survival,
                lodatium_util::GameMode::Creative => lodatium::plugin::common::GameMode::Creative,
                lodatium_util::GameMode::Adventure => lodatium::plugin::common::GameMode::Adventure,
                lodatium_util::GameMode::Spectator => lodatium::plugin::common::GameMode::Spectator,
            }),
            OwnedArg::Difficulty(d) => Arg::Difficulty(match d {
                lodatium_util::Difficulty::Peaceful => {
                    lodatium::plugin::server::Difficulty::Peaceful
                }
                lodatium_util::Difficulty::Easy => lodatium::plugin::server::Difficulty::Easy,
                lodatium_util::Difficulty::Normal => lodatium::plugin::server::Difficulty::Normal,
                lodatium_util::Difficulty::Hard => lodatium::plugin::server::Difficulty::Hard,
            }),
            OwnedArg::Players(players) => {
                let mut resources = Vec::new();
                for p in players {
                    if let Ok(r) = self.add(p) {
                        resources.push(r);
                    }
                }
                Arg::Players(resources)
            }
            OwnedArg::Particle(p) => Arg::Particle(format!("{p:?}")),
            OwnedArg::TextComponent(t) => Arg::TextComponent(self.add(t)?),
            OwnedArg::BossbarColor(c) => Arg::BossbarColor(match c {
                lodatium_core::world::bossbar::BossbarColor::Pink => {
                    lodatium::plugin::command::BossbarColor::Pink
                }
                lodatium_core::world::bossbar::BossbarColor::Blue => {
                    lodatium::plugin::command::BossbarColor::Blue
                }
                lodatium_core::world::bossbar::BossbarColor::Red => {
                    lodatium::plugin::command::BossbarColor::Red
                }
                lodatium_core::world::bossbar::BossbarColor::Green => {
                    lodatium::plugin::command::BossbarColor::Green
                }
                lodatium_core::world::bossbar::BossbarColor::Yellow => {
                    lodatium::plugin::command::BossbarColor::Yellow
                }
                lodatium_core::world::bossbar::BossbarColor::Purple => {
                    lodatium::plugin::command::BossbarColor::Purple
                }
                lodatium_core::world::bossbar::BossbarColor::White => {
                    lodatium::plugin::command::BossbarColor::White
                }
            }),
            OwnedArg::BossbarStyle(s) => Arg::BossbarStyle(match s {
                lodatium_core::world::bossbar::BossbarDivisions::NoDivision => {
                    lodatium::plugin::command::BossbarStyle::NoDivision
                }
                lodatium_core::world::bossbar::BossbarDivisions::Notches6 => {
                    lodatium::plugin::command::BossbarStyle::Notches6
                }
                lodatium_core::world::bossbar::BossbarDivisions::Notches10 => {
                    lodatium::plugin::command::BossbarStyle::Notches10
                }
                lodatium_core::world::bossbar::BossbarDivisions::Notches12 => {
                    lodatium::plugin::command::BossbarStyle::Notches12
                }
                lodatium_core::world::bossbar::BossbarDivisions::Notches20 => {
                    lodatium::plugin::command::BossbarStyle::Notches20
                }
            }),
            OwnedArg::SoundCategory(s) => Arg::SoundCategory(match s {
                lodatium_data::sound::SoundCategory::Master
                | lodatium_data::sound::SoundCategory::Ui => {
                    lodatium::plugin::command::SoundCategory::Master
                }
                lodatium_data::sound::SoundCategory::Music => {
                    lodatium::plugin::command::SoundCategory::Music
                }
                lodatium_data::sound::SoundCategory::Records => {
                    lodatium::plugin::command::SoundCategory::Records
                }
                lodatium_data::sound::SoundCategory::Weather => {
                    lodatium::plugin::command::SoundCategory::Weather
                }
                lodatium_data::sound::SoundCategory::Blocks => {
                    lodatium::plugin::command::SoundCategory::Blocks
                }
                lodatium_data::sound::SoundCategory::Hostile => {
                    lodatium::plugin::command::SoundCategory::Hostile
                }
                lodatium_data::sound::SoundCategory::Neutral => {
                    lodatium::plugin::command::SoundCategory::Neutral
                }
                lodatium_data::sound::SoundCategory::Players => {
                    lodatium::plugin::command::SoundCategory::Players
                }
                lodatium_data::sound::SoundCategory::Ambient => {
                    lodatium::plugin::command::SoundCategory::Ambient
                }
                lodatium_data::sound::SoundCategory::Voice => {
                    lodatium::plugin::command::SoundCategory::Voice
                }
            }),
            OwnedArg::DamageType(d) => Arg::DamageType(d.message_id.to_string()),
            OwnedArg::Effect(e) => Arg::Effect(e.minecraft_name.to_string()),
            OwnedArg::Enchantment(e) => Arg::Enchantment(e.name.to_string()),
            OwnedArg::Advancement(a) => Arg::Advancement(a.to_string()),
            OwnedArg::EntityAnchor(a) => Arg::EntityAnchor(match a {
                lodatium_core::command::argument_types::entity_anchor::EntityAnchor::Eyes => {
                    lodatium::plugin::command::EntityAnchor::Eyes
                }
                lodatium_core::command::argument_types::entity_anchor::EntityAnchor::Feet => {
                    lodatium::plugin::command::EntityAnchor::Feet
                }
            }),
            // These types don't have direct WIT resource mappings yet
            OwnedArg::Entities(_) | OwnedArg::Entity(_) | OwnedArg::GameProfiles(_) => {
                Arg::Simple(String::new())
            }
        })
    }

    fn drop(&mut self, rep: Resource<ConsumedArgs>) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

impl lodatium::plugin::command::HostCommand for PluginHostState {
    fn new(
        &mut self,
        names: Vec<String>,
        description: String,
    ) -> wasmtime::Result<Resource<Command>> {
        self.add(WasmCommand::new(names, description))
            .map_err(|_| wasmtime::Error::msg("Failed to add command resource"))
    }

    fn then(
        &mut self,
        command: Resource<Command>,
        node: Resource<CommandNode>,
    ) -> wasmtime::Result<()> {
        let node_data = self.take(node)?;
        let command_res = self.get_mut(&command)?;
        let cmd = std::mem::replace(command_res, WasmCommand::new(Vec::new(), String::new()));
        *command_res = cmd.then(node_data);
        Ok(())
    }

    fn execute_with_handler_id(
        &mut self,
        command: Resource<Command>,
        handler_id: u32,
    ) -> wasmtime::Result<()> {
        let plugin = self
            .plugin
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| wasmtime::Error::msg("Plugin dropped"))?;
        let server = self
            .server
            .clone()
            .ok_or_else(|| wasmtime::Error::msg("Server not initialized"))?;

        let executor = WasmCommandExecutor {
            handler_id,
            plugin,
            server,
        };
        let command_res = self.get_mut(&command)?;
        let cmd = std::mem::replace(command_res, WasmCommand::new(Vec::new(), String::new()));
        *command_res = cmd.executes(executor);
        Ok(())
    }

    fn drop(&mut self, rep: Resource<Command>) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

impl lodatium::plugin::command::HostCommandSender for PluginHostState {
    fn get_command_sender_type(
        &mut self,
        res: Resource<CommandSender>,
    ) -> wasmtime::Result<CommandSenderType> {
        let sender = self.get(&res)?.clone();
        match sender {
            lodatium_core::command::CommandSender::Console => Ok(CommandSenderType::Console),
            lodatium_core::command::CommandSender::Player(player) => {
                Ok(CommandSenderType::Player(self.add(player)?))
            }
            lodatium_core::command::CommandSender::CommandBlock(block_entity, world, _) => Ok(
                CommandSenderType::CommandBlock((self.add(block_entity)?, self.add(world)?)),
            ),
            lodatium_core::command::CommandSender::Rcon(_) => Ok(CommandSenderType::Rcon),
            lodatium_core::command::CommandSender::Dummy => Ok(CommandSenderType::Dummy),
        }
    }

    fn get_name(&mut self, sender: Resource<CommandSender>) -> wasmtime::Result<String> {
        Ok(self.get(&sender)?.to_string())
    }

    fn send_message(
        &mut self,
        sender: Resource<CommandSender>,
        text: Resource<TextComponent>,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        self.get(&sender)?.send_message(component);
        Ok(())
    }

    fn send_system_message(
        &mut self,
        sender: Resource<CommandSender>,
        text: Resource<TextComponent>,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        self.get(&sender)?.send_message(component);
        Ok(())
    }

    fn send_error(
        &mut self,
        sender: Resource<CommandSender>,
        text: Resource<TextComponent>,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        self.get(&sender)?
            .send_message(component.color(lodatium_util::text::color::Color::Named(
                lodatium_util::text::color::NamedColor::Red,
            )));
        Ok(())
    }

    fn set_success_count(
        &mut self,
        sender: Resource<CommandSender>,
        count: i32,
    ) -> wasmtime::Result<()> {
        self.get_mut(&sender)?.set_success_count(count as u32);
        Ok(())
    }

    fn is_player(&mut self, sender: Resource<CommandSender>) -> wasmtime::Result<bool> {
        Ok(matches!(
            self.get(&sender)?,
            lodatium_core::command::CommandSender::Player(_)
        ))
    }

    fn is_console(&mut self, sender: Resource<CommandSender>) -> wasmtime::Result<bool> {
        Ok(matches!(
            self.get(&sender)?,
            lodatium_core::command::CommandSender::Console
        ))
    }

    fn as_player(
        &mut self,
        sender: Resource<CommandSender>,
    ) -> wasmtime::Result<Option<Resource<Player>>> {
        if let lodatium_core::command::CommandSender::Player(player) = &self.get(&sender)? {
            Ok(Some(self.add(player.clone()).map_err(|_| {
                wasmtime::Error::msg("Failed to add player resource")
            })?))
        } else {
            Ok(None)
        }
    }

    fn permission_level(
        &mut self,
        sender: Resource<CommandSender>,
    ) -> wasmtime::Result<PermissionLevel> {
        Ok(match self.get(&sender)?.permission_lvl() {
            lodatium_util::PermissionLvl::Zero => PermissionLevel::Zero,
            lodatium_util::PermissionLvl::One => PermissionLevel::One,
            lodatium_util::PermissionLvl::Two => PermissionLevel::Two,
            lodatium_util::PermissionLvl::Three => PermissionLevel::Three,
            lodatium_util::PermissionLvl::Four => PermissionLevel::Four,
        })
    }

    fn has_permission_level(
        &mut self,
        sender: Resource<CommandSender>,
        level: PermissionLevel,
    ) -> wasmtime::Result<bool> {
        let required = match level {
            PermissionLevel::Zero => lodatium_util::PermissionLvl::Zero,
            PermissionLevel::One => lodatium_util::PermissionLvl::One,
            PermissionLevel::Two => lodatium_util::PermissionLvl::Two,
            PermissionLevel::Three => lodatium_util::PermissionLvl::Three,
            PermissionLevel::Four => lodatium_util::PermissionLvl::Four,
        };
        Ok(self.get(&sender)?.permission_lvl() >= required)
    }

    fn position(&mut self, sender: Resource<CommandSender>) -> wasmtime::Result<Option<Position>> {
        Ok(self.get(&sender)?.position().map(|p| (p.x, p.y, p.z)))
    }

    fn world(
        &mut self,
        sender: Resource<CommandSender>,
    ) -> wasmtime::Result<Option<Resource<World>>> {
        if let Some(world) = self.get(&sender)?.world() {
            Ok(Some(self.add(world).map_err(|_| {
                wasmtime::Error::msg("Failed to add world resource")
            })?))
        } else {
            Ok(None)
        }
    }

    fn get_locale(&mut self, sender: Resource<CommandSender>) -> wasmtime::Result<Locale> {
        Ok(map_util_locale_to_wit(self.get(&sender)?.get_locale()))
    }

    fn should_receive_feedback(
        &mut self,
        sender: Resource<CommandSender>,
    ) -> wasmtime::Result<bool> {
        Ok(self.get(&sender)?.should_receive_feedback())
    }

    fn should_broadcast_console_to_ops(
        &mut self,
        sender: Resource<CommandSender>,
    ) -> wasmtime::Result<bool> {
        Ok(self.get(&sender)?.should_broadcast_console_to_ops())
    }

    fn should_track_output(&mut self, sender: Resource<CommandSender>) -> wasmtime::Result<bool> {
        Ok(self.get(&sender)?.should_track_output())
    }

    fn drop(&mut self, rep: Resource<CommandSender>) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

impl lodatium::plugin::command::HostCommandSenderWithStore<PluginHostState>
    for HasSelf<PluginHostState>
{
    async fn has_permission(
        accessor: &Accessor<PluginHostState, Self>,
        sender: Resource<CommandSender>,
        node: String,
    ) -> wasmtime::Result<bool> {
        let sender = accessor.get_res(&sender)?;
        let server = accessor.server()?;

        run_blocking(accessor, move || sender.has_permission(&server, &node)).await
    }
}

impl lodatium::plugin::command::HostCommandNode for PluginHostState {
    fn literal(&mut self, name: String) -> wasmtime::Result<Resource<CommandNode>> {
        self.add(WasmCommandNode::Literal(literal(name)))
            .map_err(|_| wasmtime::Error::msg("Failed to add literal node"))
    }

    fn argument(
        &mut self,
        name: String,
        arg_type: ArgumentType,
    ) -> wasmtime::Result<Resource<CommandNode>> {
        let node = match arg_type {
            ArgumentType::Bool => WasmCommandNode::Argument(argument(name, BoolArgumentType)),
            ArgumentType::Float((min, max)) => WasmCommandNode::Argument(argument(
                name,
                FloatArgumentType::new(min.unwrap_or(f32::MIN), max.unwrap_or(f32::MAX)),
            )),
            ArgumentType::Double((min, max)) => WasmCommandNode::Argument(argument(
                name,
                DoubleArgumentType::new(min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX)),
            )),
            ArgumentType::Integer((min, max)) => WasmCommandNode::Argument(argument(
                name,
                IntegerArgumentType::new(min.unwrap_or(i32::MIN), max.unwrap_or(i32::MAX)),
            )),
            ArgumentType::Long((min, max)) => WasmCommandNode::Argument(argument(
                name,
                LongArgumentType::new(min.unwrap_or(i64::MIN), max.unwrap_or(i64::MAX)),
            )),
            ArgumentType::String(st) => match st {
                StringType::SingleWord => {
                    WasmCommandNode::Argument(argument(name, StringArgumentType::SingleWord))
                }
                StringType::Quotable => {
                    WasmCommandNode::Argument(argument(name, StringArgumentType::QuotablePhrase))
                }
                StringType::Greedy => {
                    WasmCommandNode::Argument(argument(name, StringArgumentType::GreedyPhrase))
                }
            },
            ArgumentType::Entities => {
                WasmCommandNode::Argument(argument(name, EntityArgumentType::Entities))
            }
            ArgumentType::Entity => {
                WasmCommandNode::Argument(argument(name, EntityArgumentType::Entity))
            }
            ArgumentType::Players => {
                WasmCommandNode::Argument(argument(name, EntityArgumentType::Players))
            }
            ArgumentType::GameProfile => {
                WasmCommandNode::Argument(argument(name, GameProfileArgumentType))
            }
            ArgumentType::BlockPos => {
                WasmCommandNode::Argument(argument(name, BlockPosArgumentType))
            }
            ArgumentType::Position3d => {
                WasmCommandNode::Argument(argument(name, Vec3ArgumentType::Default))
            }
            ArgumentType::Position2d => {
                WasmCommandNode::Argument(argument(name, Vec2ArgumentType::Default))
            }
            ArgumentType::BlockState => {
                WasmCommandNode::Argument(argument(name, BlockArgumentType))
            }
            ArgumentType::BlockPredicate => {
                WasmCommandNode::Argument(argument(name, BlockPredicateArgumentType))
            }
            ArgumentType::Item => WasmCommandNode::Argument(argument(name, ItemStackArgumentType)),
            ArgumentType::ItemPredicate => {
                WasmCommandNode::Argument(argument(name, ItemPredicateArgumentType))
            }
            ArgumentType::Component => {
                WasmCommandNode::Argument(argument(name, ComponentArgumentType))
            }
            ArgumentType::Rotation => {
                WasmCommandNode::Argument(argument(name, RotationArgumentType))
            }
            ArgumentType::ResourceLocation | ArgumentType::Resource(_) => {
                WasmCommandNode::Argument(argument(name, IdentifierArgumentType))
            }
            ArgumentType::EntityAnchor => {
                WasmCommandNode::Argument(argument(name, EntityAnchorArgumentType))
            }
            ArgumentType::Gamemode => {
                WasmCommandNode::Argument(argument(name, GameModeArgumentType))
            }
            ArgumentType::Difficulty => {
                WasmCommandNode::Argument(argument(name, StringArgumentType::SingleWord))
            }
            ArgumentType::Time(min) => {
                WasmCommandNode::Argument(argument(name, TimeArgumentType::new(min.unwrap_or(0))))
            }
            _ => {
                return Err(wasmtime::Error::msg(format!(
                    "Unimplemented argument type: {arg_type:?}"
                )));
            }
        };
        self.add(node)
            .map_err(|_| wasmtime::Error::msg("Failed to add argument node"))
    }

    fn then(
        &mut self,
        self_node: Resource<CommandNode>,
        node: Resource<CommandNode>,
    ) -> wasmtime::Result<()> {
        let child = self.take(node)?;
        let parent = self.get_mut(&self_node)?;
        let builder = std::mem::replace(parent, WasmCommandNode::Literal(literal("")));
        *parent = builder.then(child);
        Ok(())
    }

    fn execute_with_handler_id(
        &mut self,
        node: Resource<CommandNode>,
        handler_id: u32,
    ) -> wasmtime::Result<()> {
        let plugin = self
            .plugin
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| wasmtime::Error::msg("Plugin dropped"))?;
        let server = self
            .server
            .clone()
            .ok_or_else(|| wasmtime::Error::msg("Server not initialized"))?;

        let executor = WasmCommandExecutor {
            handler_id,
            plugin,
            server,
        };
        let resource = self.get_mut(&node)?;
        let builder = std::mem::replace(resource, WasmCommandNode::Literal(literal("")));
        *resource = builder.executes(executor);
        Ok(())
    }

    fn suggest_with_handler_id(
        &mut self,
        node: Resource<CommandNode>,
        handler_id: u32,
    ) -> wasmtime::Result<()> {
        let plugin = self
            .plugin
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| wasmtime::Error::msg("Plugin dropped"))?;
        let server = self
            .server
            .clone()
            .ok_or_else(|| wasmtime::Error::msg("Server not initialized"))?;

        let provider = WasmCommandSuggestionProvider {
            handler_id,
            plugin,
            server,
        };
        let resource = self.get_mut(&node)?;
        let builder = std::mem::replace(resource, WasmCommandNode::Literal(literal("")));
        *resource = builder.suggests(provider);
        Ok(())
    }

    fn require_with_handler_id(
        &mut self,
        _node: Resource<CommandNode>,
        _handler_id: u32,
    ) -> wasmtime::Result<()> {
        Err(wasmtime::Error::msg(
            "require_with_handler_id not implemented",
        ))
    }

    fn drop(&mut self, rep: Resource<CommandNode>) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

#[expect(clippy::too_many_lines)]
const fn map_util_locale_to_wit(locale: lodatium_util::translation::Locale) -> Locale {
    match locale {
        lodatium_util::translation::Locale::AfZa => Locale::AfZa,
        lodatium_util::translation::Locale::ArSa => Locale::ArSa,
        lodatium_util::translation::Locale::AstEs => Locale::AstEs,
        lodatium_util::translation::Locale::AzAz => Locale::AzAz,
        lodatium_util::translation::Locale::BaRu => Locale::BaRu,
        lodatium_util::translation::Locale::Bar => Locale::Bar,
        lodatium_util::translation::Locale::BeBy => Locale::BeBy,
        lodatium_util::translation::Locale::BgBg => Locale::BgBg,
        lodatium_util::translation::Locale::BrFr => Locale::BrFr,
        lodatium_util::translation::Locale::Brb => Locale::Brb,
        lodatium_util::translation::Locale::BsBa => Locale::BsBa,
        lodatium_util::translation::Locale::CaEs => Locale::CaEs,
        lodatium_util::translation::Locale::CsCz => Locale::CsCz,
        lodatium_util::translation::Locale::CyGb => Locale::CyGb,
        lodatium_util::translation::Locale::DaDk => Locale::DaDk,
        lodatium_util::translation::Locale::DeAt => Locale::DeAt,
        lodatium_util::translation::Locale::DeCh => Locale::DeCh,
        lodatium_util::translation::Locale::DeDe => Locale::DeDe,
        lodatium_util::translation::Locale::ElGr => Locale::ElGr,
        lodatium_util::translation::Locale::EnAu => Locale::EnAu,
        lodatium_util::translation::Locale::EnCa => Locale::EnCa,
        lodatium_util::translation::Locale::EnGb => Locale::EnGb,
        lodatium_util::translation::Locale::EnNz => Locale::EnNz,
        lodatium_util::translation::Locale::EnPt => Locale::EnPt,
        lodatium_util::translation::Locale::EnUd => Locale::EnUd,
        lodatium_util::translation::Locale::EnUs => Locale::EnUs,
        lodatium_util::translation::Locale::Enp => Locale::Enp,
        lodatium_util::translation::Locale::Enws => Locale::Enws,
        lodatium_util::translation::Locale::EoUy => Locale::EoUy,
        lodatium_util::translation::Locale::EsAr => Locale::EsAr,
        lodatium_util::translation::Locale::EsCl => Locale::EsCl,
        lodatium_util::translation::Locale::EsEc => Locale::EsEc,
        lodatium_util::translation::Locale::EsEs => Locale::EsEs,
        lodatium_util::translation::Locale::EsMx => Locale::EsMx,
        lodatium_util::translation::Locale::EsUy => Locale::EsUy,
        lodatium_util::translation::Locale::EsVe => Locale::EsVe,
        lodatium_util::translation::Locale::Esan => Locale::Esan,
        lodatium_util::translation::Locale::EtEe => Locale::EtEe,
        lodatium_util::translation::Locale::EuEs => Locale::EuEs,
        lodatium_util::translation::Locale::FaIr => Locale::FaIr,
        lodatium_util::translation::Locale::FiFi => Locale::FiFi,
        lodatium_util::translation::Locale::FilPh => Locale::FilPh,
        lodatium_util::translation::Locale::FoFo => Locale::FoFo,
        lodatium_util::translation::Locale::FrCa => Locale::FrCa,
        lodatium_util::translation::Locale::FrFr => Locale::FrFr,
        lodatium_util::translation::Locale::FraDe => Locale::FraDe,
        lodatium_util::translation::Locale::FurIt => Locale::FurIt,
        lodatium_util::translation::Locale::FyNl => Locale::FyNl,
        lodatium_util::translation::Locale::GaIe => Locale::GaIe,
        lodatium_util::translation::Locale::GdGb => Locale::GdGb,
        lodatium_util::translation::Locale::GlEs => Locale::GlEs,
        lodatium_util::translation::Locale::HawUs => Locale::HawUs,
        lodatium_util::translation::Locale::HeIl => Locale::HeIl,
        lodatium_util::translation::Locale::HiIn => Locale::HiIn,
        lodatium_util::translation::Locale::HrHr => Locale::HrHr,
        lodatium_util::translation::Locale::HuHu => Locale::HuHu,
        lodatium_util::translation::Locale::HyAm => Locale::HyAm,
        lodatium_util::translation::Locale::IdId => Locale::IdId,
        lodatium_util::translation::Locale::IgNg => Locale::IgNg,
        lodatium_util::translation::Locale::IoEn => Locale::IoEn,
        lodatium_util::translation::Locale::IsIs => Locale::IsIs,
        lodatium_util::translation::Locale::Isv => Locale::Isv,
        lodatium_util::translation::Locale::ItIt => Locale::ItIt,
        lodatium_util::translation::Locale::JaJp => Locale::JaJp,
        lodatium_util::translation::Locale::JboEn => Locale::JboEn,
        lodatium_util::translation::Locale::KaGe => Locale::KaGe,
        lodatium_util::translation::Locale::KkKz => Locale::KkKz,
        lodatium_util::translation::Locale::KnIn => Locale::KnIn,
        lodatium_util::translation::Locale::KoKr => Locale::KoKr,
        lodatium_util::translation::Locale::Ksh => Locale::Ksh,
        lodatium_util::translation::Locale::KwGb => Locale::KwGb,
        lodatium_util::translation::Locale::LaLa => Locale::LaLa,
        lodatium_util::translation::Locale::LbLu => Locale::LbLu,
        lodatium_util::translation::Locale::LiLi => Locale::LiLi,
        lodatium_util::translation::Locale::Lmo => Locale::Lmo,
        lodatium_util::translation::Locale::LoLa => Locale::LoLa,
        lodatium_util::translation::Locale::LolUs => Locale::LolUs,
        lodatium_util::translation::Locale::LtLt => Locale::LtLt,
        lodatium_util::translation::Locale::LvLv => Locale::LvLv,
        lodatium_util::translation::Locale::Lzh => Locale::Lzh,
        lodatium_util::translation::Locale::MkMk => Locale::MkMk,
        lodatium_util::translation::Locale::MnMn => Locale::MnMn,
        lodatium_util::translation::Locale::MsMy => Locale::MsMy,
        lodatium_util::translation::Locale::MtMt => Locale::MtMt,
        lodatium_util::translation::Locale::Nah => Locale::Nah,
        lodatium_util::translation::Locale::NdsDe => Locale::NdsDe,
        lodatium_util::translation::Locale::NlBe => Locale::NlBe,
        lodatium_util::translation::Locale::NlNl => Locale::NlNl,
        lodatium_util::translation::Locale::NnNo => Locale::NnNo,
        lodatium_util::translation::Locale::NoNo => Locale::NoNo,
        lodatium_util::translation::Locale::OcFr => Locale::OcFr,
        lodatium_util::translation::Locale::Ovd => Locale::Ovd,
        lodatium_util::translation::Locale::PlPl => Locale::PlPl,
        lodatium_util::translation::Locale::PtBr => Locale::PtBr,
        lodatium_util::translation::Locale::PtPt => Locale::PtPt,
        lodatium_util::translation::Locale::QyaAa => Locale::QyaAa,
        lodatium_util::translation::Locale::RoRo => Locale::RoRo,
        lodatium_util::translation::Locale::Rpr => Locale::Rpr,
        lodatium_util::translation::Locale::RuRu => Locale::RuRu,
        lodatium_util::translation::Locale::RyUa => Locale::RyUa,
        lodatium_util::translation::Locale::SahSah => Locale::SahSah,
        lodatium_util::translation::Locale::SeNo => Locale::SeNo,
        lodatium_util::translation::Locale::SkSk => Locale::SkSk,
        lodatium_util::translation::Locale::SlSi => Locale::SlSi,
        lodatium_util::translation::Locale::SoSo => Locale::SoSo,
        lodatium_util::translation::Locale::SqAl => Locale::SqAl,
        lodatium_util::translation::Locale::SrCs => Locale::SrCs,
        lodatium_util::translation::Locale::SrSp => Locale::SrSp,
        lodatium_util::translation::Locale::SvSe => Locale::SvSe,
        lodatium_util::translation::Locale::Sxu => Locale::Sxu,
        lodatium_util::translation::Locale::Szl => Locale::Szl,
        lodatium_util::translation::Locale::TaIn => Locale::TaIn,
        lodatium_util::translation::Locale::ThTh => Locale::ThTh,
        lodatium_util::translation::Locale::TlPh => Locale::TlPh,
        lodatium_util::translation::Locale::TlhAa => Locale::TlhAa,
        lodatium_util::translation::Locale::Tok => Locale::Tok,
        lodatium_util::translation::Locale::TrTr => Locale::TrTr,
        lodatium_util::translation::Locale::TtRu => Locale::TtRu,
        lodatium_util::translation::Locale::UkUa => Locale::UkUa,
        lodatium_util::translation::Locale::ValEs => Locale::ValEs,
        lodatium_util::translation::Locale::VecIt => Locale::VecIt,
        lodatium_util::translation::Locale::ViVn => Locale::ViVn,
        lodatium_util::translation::Locale::YiDe => Locale::YiDe,
        lodatium_util::translation::Locale::YoNg => Locale::YoNg,
        lodatium_util::translation::Locale::ZhCn => Locale::ZhCn,
        lodatium_util::translation::Locale::ZhHk => Locale::ZhHk,
        lodatium_util::translation::Locale::ZhTw => Locale::ZhTw,
        lodatium_util::translation::Locale::ZlmArab => Locale::ZlmArab,
    }
}
