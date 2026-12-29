use std::borrow::Cow;
use std::sync::{Arc, PoisonError};

use lodatium_data::translation;
use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;
use lodatium_util::text::click::ClickEvent;
use lodatium_util::text::color::{NamedColor, RGBColor};
use lodatium_util::text::hover::HoverEvent;

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::entity::EntityArgumentType;
use crate::command::argument_types::hex_color::HexColorArgumentType;
use crate::command::argument_types::identifier::IdentifierArgumentType;
use crate::command::argument_types::team_color::TeamColorArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::entity::EntityBase;
use crate::world::waypoints::Icon;

const DESCRIPTION: &str = "List or modify waypoints.";
const PERMISSION: &str = "minecraft:command.waypoint";

const NOT_A_WAYPOINT_ERROR: CommandErrorType<0> = CommandErrorType::new(
    translation::java::ARGUMENT_WAYPOINT_INVALID,
    translation::java::ARGUMENT_WAYPOINT_INVALID,
);

/// Vanilla `WaypointArgument`: only living entities transmit.
fn get_waypoint(context: &CommandContext) -> Result<Arc<dyn EntityBase>, CommandSyntaxError> {
    let entity = EntityArgumentType::get_entity(context, "waypoint")?;
    if entity.get_living_entity().is_none() {
        return Err(NOT_A_WAYPOINT_ERROR.create_without_context());
    }
    Ok(entity)
}

fn change_icon(entity: &Arc<dyn EntityBase>, change: impl FnOnce(&mut Icon)) {
    entity
        .get_entity()
        .world
        .load()
        .waypoints
        .change_icon(entity, change);
}

struct ListExecutor;

impl CommandExecutor for ListExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let world = context.source.world();
        let dimension = world.dimension.minecraft_name.to_string();
        let waypoints = world.waypoints.transmitters();

        if waypoints.is_empty() {
            context.source.send_feedback(
                lodatium_macros::translate_cross!(
                    translation::java::COMMANDS_WAYPOINT_LIST_EMPTY,
                    translation::java::COMMANDS_WAYPOINT_LIST_EMPTY,
                    TextComponent::text(dimension)
                ),
                false,
            );
            return Ok(0);
        }

        let mut names = TextComponent::empty();
        for (index, waypoint) in waypoints.iter().enumerate() {
            if index > 0 {
                names = names.add_child(TextComponent::text(", ").color_named(NamedColor::Gray));
            }
            let color = waypoint.get_living_entity().and_then(|living| {
                living
                    .locator_bar_icon
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .color
            });
            let [_, red, green, blue] = color.unwrap_or(-1).to_be_bytes();
            let pos = waypoint.get_entity().block_pos.load().0;
            names = names.add_child(
                waypoint
                    .get_display_name()
                    .click_event(ClickEvent::SuggestCommand {
                        command: Cow::from(format!(
                            "/execute in {dimension} run tp @s {} {} {}",
                            pos.x, pos.y, pos.z
                        )),
                    })
                    .hover_event(HoverEvent::show_text(TextComponent::translate_cross(
                        translation::java::CHAT_COORDINATES_TOOLTIP,
                        translation::java::CHAT_COORDINATES_TOOLTIP,
                        [],
                    )))
                    .color_rgb(RGBColor::new(red, green, blue)),
            );
        }

        let count = waypoints.len();
        context.source.send_feedback(
            lodatium_macros::translate_cross!(
                translation::java::COMMANDS_WAYPOINT_LIST_SUCCESS,
                translation::java::COMMANDS_WAYPOINT_LIST_SUCCESS,
                TextComponent::text(count.to_string()),
                TextComponent::text(dimension),
                names
            ),
            false,
        );
        Ok(count as i32)
    }
}

enum ColorAction {
    Named,
    Hex,
    Reset,
}

struct ColorExecutor(ColorAction);

impl CommandExecutor for ColorExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let waypoint = get_waypoint(context)?;

        let (color, message) = match self.0 {
            ColorAction::Named => {
                let color = TeamColorArgumentType::get(context, "color")?;
                let rgb = color.to_rgb();
                (
                    Some(i32::from_be_bytes([0, rgb.red, rgb.green, rgb.blue])),
                    lodatium_macros::translate_cross!(
                        translation::java::COMMANDS_WAYPOINT_MODIFY_COLOR,
                        translation::java::COMMANDS_WAYPOINT_MODIFY_COLOR,
                        TextComponent::text(color.name()).color_named(color)
                    ),
                )
            }
            ColorAction::Hex => {
                let rgb = HexColorArgumentType::get(context, "color")?;
                let hex = format!("{:02X}{:02X}{:02X}", rgb.red, rgb.green, rgb.blue);
                (
                    Some(i32::from_be_bytes([0, rgb.red, rgb.green, rgb.blue])),
                    lodatium_macros::translate_cross!(
                        translation::java::COMMANDS_WAYPOINT_MODIFY_COLOR,
                        translation::java::COMMANDS_WAYPOINT_MODIFY_COLOR,
                        TextComponent::text(hex)
                            .color_rgb(RGBColor::new(rgb.red, rgb.green, rgb.blue))
                    ),
                )
            }
            ColorAction::Reset => (
                None,
                lodatium_macros::translate_cross!(
                    translation::java::COMMANDS_WAYPOINT_MODIFY_COLOR_RESET,
                    translation::java::COMMANDS_WAYPOINT_MODIFY_COLOR_RESET
                ),
            ),
        };

        change_icon(&waypoint, |icon| icon.color = color);
        context.source.send_feedback(message, false);
        Ok(0)
    }
}

enum StyleAction {
    Set,
    Reset,
}

struct StyleExecutor(StyleAction);

impl CommandExecutor for StyleExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let waypoint = get_waypoint(context)?;
        let style = match self.0 {
            StyleAction::Set => IdentifierArgumentType::get(context, "style")?.to_string(),
            StyleAction::Reset => {
                lodatium_protocol::java::client::play::WaypointIcon::DEFAULT_STYLE.to_string()
            }
        };

        change_icon(&waypoint, |icon| icon.set_style(style));
        context.source.send_feedback(
            lodatium_macros::translate_cross!(
                translation::java::COMMANDS_WAYPOINT_MODIFY_STYLE,
                translation::java::COMMANDS_WAYPOINT_MODIFY_STYLE
            ),
            false,
        );
        Ok(0)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    let color_node = literal("color")
        .then(argument("color", TeamColorArgumentType).executes(ColorExecutor(ColorAction::Named)))
        .then(literal("hex").then(
            argument("color", HexColorArgumentType).executes(ColorExecutor(ColorAction::Hex)),
        ))
        .then(literal("reset").executes(ColorExecutor(ColorAction::Reset)));

    let style_node = literal("style")
        .then(literal("reset").executes(StyleExecutor(StyleAction::Reset)))
        .then(literal("set").then(
            argument("style", IdentifierArgumentType).executes(StyleExecutor(StyleAction::Set)),
        ));

    let modify_node = literal("modify").then(
        argument("waypoint", EntityArgumentType::Entity)
            .then(color_node)
            .then(style_node),
    );

    dispatcher.register(
        command("waypoint", DESCRIPTION)
            .requires(PERMISSION)
            .then(literal("list").executes(ListExecutor))
            .then(modify_node),
    );
}
