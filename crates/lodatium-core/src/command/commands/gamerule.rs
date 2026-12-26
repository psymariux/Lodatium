use std::sync::Arc;

use lodatium_data::game_rules::{GameRule, GameRuleRegistry, GameRuleValue};
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;

use crate::command::CommandSource;
use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::core::bool::BoolArgumentType;
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

const DESCRIPTION: &str = "Sets or queries a game rule value.";
const PERMISSION: &str = "minecraft:command.gamerule";

struct QueryExecutor(GameRule);

impl CommandExecutor for QueryExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let key = TextComponent::text(self.0.to_string());
        let level_info = context.server().level_info.load();
        let game_rule = level_info.game_rules.get(&self.0);
        let game_rule_i32_value = match game_rule {
            GameRuleValue::Int(value) => (*value).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            GameRuleValue::Bool(value) => *value as i32,
        };
        let value = TextComponent::text(game_rule.to_string());
        drop(level_info);

        context.source.send_feedback(
            TextComponent::translate_cross(
                "commands.gamerule.query",
                "commands.gamerule.query",
                [key, value],
            ),
            false,
        );

        Ok(game_rule_i32_value)
    }
}

/// Sets a rule through the server level data and reports the value it ends up with.
fn set_rule(context: &CommandContext, rule: &GameRule, value: GameRuleValue<i64, bool>) -> i32 {
    let server = context.server();
    let applied = server
        .worlds
        .load()
        .iter()
        .find(|world| Arc::ptr_eq(&world.level_info, &server.level_info))
        .is_some_and(|world| {
            world.set_game_rule_by(rule, value, Some(context.source.name.clone()))
        });

    if applied && *rule == GameRule::SpectatorsGenerateChunks {
        for world in server.worlds.load().iter() {
            for player in world.players.load().iter() {
                if player.is_spectator() {
                    player.update_chunk_tickets_for_gamemode();
                }
            }
        }
    }

    // A cancelled or plugin-changed value is reported as it now is.
    let level_info = server.level_info.load();
    let game_rule = level_info.game_rules.get(rule);
    let result = match game_rule {
        GameRuleValue::Int(value) => (*value).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        GameRuleValue::Bool(value) => *value as i32,
    };
    let value = TextComponent::text(game_rule.to_string());
    drop(level_info);

    context.source.send_feedback(
        TextComponent::translate_cross(
            "commands.gamerule.set",
            "commands.gamerule.set",
            [TextComponent::text(rule.to_string()), value],
        ),
        true,
    );

    result
}

struct SetIntExecutor(GameRule);

impl CommandExecutor for SetIntExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let value = i64::from(IntegerArgumentType::get(context, "value")?);
        Ok(set_rule(context, &self.0, GameRuleValue::Int(value)))
    }
}

struct SetBoolExecutor(GameRule);

impl CommandExecutor for SetBoolExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let value = BoolArgumentType::get(context, "value")?;
        Ok(set_rule(context, &self.0, GameRuleValue::Bool(value)))
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    let mut cmd = command("gamerule", DESCRIPTION).requires(PERMISSION);
    let rule_registry = GameRuleRegistry::default();

    // Vanilla takes each rule by its name and by its namespaced id.
    for rule in GameRule::all() {
        for name in [rule.to_string(), format!("minecraft:{rule}")] {
            let enabled_rule = rule.clone();
            // Vanilla only registers the rules this world's features enable.
            let rule_literal = literal(name)
                .requires(move |source: &CommandSource| {
                    source.server.as_ref().is_none_or(|server| {
                        server.level_info.load().is_game_rule_enabled(&enabled_rule)
                    })
                })
                .executes(QueryExecutor(rule.clone()));
            let branch = match rule_registry.get(rule) {
                GameRuleValue::Int(_) => {
                    let arg = rule
                        .int_bounds()
                        .map_or_else(IntegerArgumentType::any, |(min, max)| {
                            IntegerArgumentType::new(min, max)
                        });
                    rule_literal.then(argument("value", arg).executes(SetIntExecutor(rule.clone())))
                }
                GameRuleValue::Bool(_) => rule_literal.then(
                    argument("value", BoolArgumentType).executes(SetBoolExecutor(rule.clone())),
                ),
            };
            cmd = cmd.then(branch);
        }
    }

    dispatcher.register(cmd);
}
