use crate::command::argument_types::{
    argument_type::ArgumentType, coordinates::block_pos::BlockPosArgumentType,
    entity_selector::parser::EntitySelectorParser, identifier::IdentifierArgumentType,
    nbt_path::NbtPathArgumentType,
};
use crate::command::commands::{
    DataAccessor, EntityDataAccessor, StorageDataAccessor, snbt_colorful_display,
};
use crate::command::context::command_source::CommandSource;
use crate::command::string_reader::StringReader;
use crate::entity::EntityBase;
use lodatium_data::packet::CURRENT_MC_VERSION;
use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
use lodatium_util::math::position::BlockPos;
use lodatium_util::text::color::NamedColor;
use lodatium_util::text::{TextComponent, TextComponentBase, TextContent};

const DEFAULT_RESOLVED_COMPONENT_LIMIT: usize = 65_536;
const MAX_RESOLVE_DEPTH: usize = 100;

fn needs_resolution(base: &TextComponentBase) -> bool {
    if matches!(
        *base.content,
        TextContent::Score { .. } | TextContent::EntityNames { .. } | TextContent::Nbt { .. }
    ) {
        return true;
    }
    if let TextContent::Translate { with, .. } | TextContent::Custom { with, .. } = &*base.content
        && with.iter().any(needs_resolution)
    {
        return true;
    }
    if let Some(lodatium_util::text::hover::HoverEvent::ShowText { value }) =
        base.style.hover_event.as_ref()
        && value.iter().any(needs_resolution)
    {
        return true;
    }
    base.extra.iter().any(needs_resolution)
}

/// Resolves dynamic `score`, `selector`, and `nbt` entries in a text component for a command source.
///
/// When no dynamic content is present anywhere in the component tree, returns a clone directly.
#[must_use]
pub fn resolve_text_component(
    component: &TextComponent,
    source: &CommandSource,
    entity: Option<&dyn EntityBase>,
) -> TextComponent {
    if !needs_resolution(&component.0) {
        return component.clone();
    }
    let mut tag = component.0.to_nbt_tag_for_version(&CURRENT_MC_VERSION);
    if resolve_nbt_component(&mut tag, Some(source), entity).is_some()
        && let Some(resolved) = TextComponent::try_from_nbt(&tag)
    {
        return resolved;
    }
    component.clone()
}

/// Resolves dynamic `score`, `selector`, and `nbt` compounds inside an NBT-encoded text component.
///
/// A failed lookup returns `None` so callers can keep the original unresolved component intact.
pub(crate) fn resolve_nbt_component(
    tag: &mut NbtTag,
    source: Option<&CommandSource>,
    entity: Option<&dyn EntityBase>,
) -> Option<()> {
    resolve_component(tag, source, entity, 0, &mut 0)
}

fn resolve_component(
    tag: &mut NbtTag,
    source: Option<&CommandSource>,
    target_entity: Option<&dyn EntityBase>,
    depth: usize,
    resolved: &mut usize,
) -> Option<()> {
    if depth > MAX_RESOLVE_DEPTH {
        return Some(());
    }
    let data = match tag {
        NbtTag::List(parts) => {
            for child in parts {
                resolve_component(child, source, target_entity, depth, resolved)?;
            }
            return Some(());
        }
        NbtTag::Compound(data) => data,
        _ => return Some(()),
    };
    for key in ["extra", "with", "separator"] {
        if let Some(child) = data.child_tags.get_mut(key) {
            resolve_component(child, source, target_entity, depth + 1, resolved)?;
        }
    }
    if let Some(NbtTag::Compound(hover)) = data.child_tags.get_mut("hover_event")
        && hover.get_string("action") == Some("show_text")
        && let Some(child) = hover.child_tags.get_mut("value")
    {
        resolve_component(child, source, target_entity, depth + 1, resolved)?;
    }
    let Some(source) = source else {
        // Keep literal siblings and styles when displaying without resolving data sources.
        if data.get_compound("score").is_some() || data.get_string("nbt").is_some() {
            clear_dynamic_fields(data);
            data.put_string("text", String::new());
        }
        return Some(());
    };
    let mut content = if let Some(score) = data.get_compound("score") {
        resolve_score(score, source, target_entity)?
    } else if let Some(selector) = data.get_string("selector") {
        resolve_selector(data, selector, source)?
    } else if data.get_string("nbt").is_some() {
        if *resolved > DEFAULT_RESOLVED_COMPONENT_LIMIT {
            TextComponent::empty()
        } else {
            *resolved += 1;
            resolve_nbt(data, source, target_entity, depth + 1, resolved)?
        }
    } else {
        return Some(());
    };
    // Overlay the original style on the resolved root so click/hover events and colors survive.
    clear_dynamic_fields(data);
    data.put_string("text", String::new());
    let mut line = TextComponent::try_from_nbt(tag)?;
    content.0.extra.append(&mut line.0.extra);
    let mut result = content.to_nbt_compound_for_version(&CURRENT_MC_VERSION);
    if !line.0.style.is_empty() {
        let mut style = line.to_nbt_compound_for_version(&CURRENT_MC_VERSION);
        style.child_tags.remove("text");
        result.child_tags.extend(style.child_tags);
    }
    *tag = NbtTag::Compound(result);
    Some(())
}

fn clear_dynamic_fields(data: &mut NbtCompound) {
    for key in [
        "score",
        "selector",
        "nbt",
        "storage",
        "entity",
        "block",
        "interpret",
        "plain",
        "separator",
    ] {
        data.child_tags.remove(key);
    }
}

fn resolve_selector(
    data: &NbtCompound,
    selector_str: &str,
    source: &CommandSource,
) -> Option<TextComponent> {
    let selector = EntitySelectorParser::new(&mut StringReader::new(selector_str), true)
        .parse_and_consume()
        .ok()?;
    let separator = data
        .get("separator")
        .and_then(TextComponent::try_from_nbt)
        .unwrap_or_else(|| TextComponent::text(", ").color_named(NamedColor::Gray));
    let entities = selector.find_entities(source).ok()?;
    if let [entity] = entities.as_slice() {
        Some(entity.get_display_name())
    } else {
        let mut names = TextComponent::empty();
        for (i, entity) in entities.into_iter().enumerate() {
            if i > 0 {
                names.0.extra.push(separator.0.clone());
            }
            names.0.extra.push(entity.get_display_name().0);
        }
        Some(names)
    }
}

fn resolve_score(
    data: &NbtCompound,
    source: &CommandSource,
    target_entity: Option<&dyn EntityBase>,
) -> Option<TextComponent> {
    use lodatium_protocol::NumberFormat;
    let mut name = data.get_string("name")?.to_owned();
    if name == "*" {
        let Some(entity) = target_entity.or(source.entity.as_deref()) else {
            return Some(TextComponent::empty());
        };
        name = entity.get_scoreboard_name();
    } else if name.starts_with('@') {
        let selector = EntitySelectorParser::new(&mut StringReader::new(name.as_str()), true)
            .parse_and_consume()
            .ok()?;
        match selector.find_entities(source).ok()?.as_slice() {
            [] => {}
            [entity] => name = entity.get_scoreboard_name(),
            _ => return None,
        }
    }
    let objective = data.get_string("objective")?;
    let board = source
        .world
        .as_ref()?
        .scoreboard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(score) = board.get_score(&name, objective) else {
        return Some(TextComponent::empty());
    };
    let format = score
        .number_format
        .as_ref()
        .or_else(|| board.get_objective(objective)?.number_format.as_ref());
    let mut value = TextComponent::text(score.value.0.to_string());
    match format {
        Some(NumberFormat::Blank) => return Some(TextComponent::empty()),
        Some(NumberFormat::Fixed(text)) => return Some(text.clone()),
        Some(NumberFormat::Styled(style)) => *value.0.style = style.clone(),
        None => {}
    }
    Some(value)
}

fn resolve_nbt(
    data: &NbtCompound,
    source: &CommandSource,
    target_entity: Option<&dyn EntityBase>,
    depth: usize,
    resolved: &mut usize,
) -> Option<TextComponent> {
    let path = ArgumentType::<CommandSource>::parse(
        &NbtPathArgumentType,
        &mut StringReader::new(data.get_string("nbt")?),
    )
    .ok()?;
    let mut inputs = Vec::new();
    if let Some(storage) = data.get_string("storage") {
        let id = ArgumentType::<CommandSource>::parse(
            &IdentifierArgumentType,
            &mut StringReader::new(storage),
        )
        .ok()?;
        inputs.push(
            StorageDataAccessor::new(id.to_string(), source.server.clone()?)
                .get_data()
                .ok()?,
        );
    } else if let Some(entity) = data.get_string("entity") {
        let selector = EntitySelectorParser::new(&mut StringReader::new(entity), true)
            .parse_and_consume()
            .ok()?;
        for entity in selector.find_entities(source).ok()? {
            inputs.push(EntityDataAccessor::new(entity).get_data().ok()?);
        }
    } else {
        let coordinates = ArgumentType::<CommandSource>::parse(
            &BlockPosArgumentType,
            &mut StringReader::new(data.get_string("block")?),
        )
        .ok()?;
        let pos = BlockPos::floored_v(coordinates.resolve(source));
        let world = source.world.as_ref()?;
        if world.level.is_chunk_loaded(&pos.chunk_position())
            && let Some(entity) = world.get_block_entity(&pos)
        {
            let mut nbt = NbtCompound::new();
            entity.write_internal(&mut nbt);
            inputs.push(nbt);
        }
    }
    let separator = data
        .get("separator")
        .and_then(TextComponent::try_from_nbt)
        .unwrap_or_else(|| TextComponent::text(", "));
    let mut result: Option<TextComponent> = None;
    for input in inputs {
        let Ok(values) = path.get(&NbtTag::Compound(input)) else {
            continue;
        };
        for mut value in values {
            let text = if data.get_bool("interpret") == Some(true) {
                if resolve_component(&mut value, Some(source), target_entity, depth, resolved)
                    .is_none()
                {
                    continue;
                }
                let Some(text) = TextComponent::try_from_nbt(&value) else {
                    continue;
                };
                text
            } else {
                let text = snbt_colorful_display(&value, 0);
                if data.get_bool("plain") == Some(true) {
                    TextComponent::text(text.get_text())
                } else {
                    text
                }
            };
            result = Some(match result {
                Some(previous) => previous.add_child(separator.clone()).add_child(text),
                None => text,
            });
        }
    }
    Some(result.unwrap_or_else(TextComponent::empty))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CommandSender;
    use crate::entity::ai::test_support;
    use lodatium_data::dimension::Dimension;
    use lodatium_util::text::color::Color;

    #[tokio::test]
    async fn resolves_score_wildcard_selector_nbt_and_preserves_style()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (alice, _alice_peer) = test_support::java_sound_recipient(&server, &world, "Alice")?;
        let (bob, _bob_peer) = test_support::java_sound_recipient(&server, &world, "Bob")?;

        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        dispatcher.handle_command(&source, "scoreboard objectives add pts dummy");
        dispatcher.handle_command(&source, "scoreboard players set Alice pts 12");
        dispatcher.handle_command(&source, "scoreboard players set Bob pts 34");

        let mut storage_nbt = NbtCompound::new();
        storage_nbt.put_string("greeting", "hello".to_owned());
        server
            .command_storage
            .lock()
            .unwrap()
            .insert("test:box".to_owned(), storage_nbt);

        let score_comp: TextComponent = serde_json::from_str(
            r#"{"score":{"name":"*","objective":"pts"},"color":"green","extra":["!"]}"#,
        )?;
        let alice_res = resolve_text_component(&score_comp, &source, Some(alice.as_ref()));
        let bob_res = resolve_text_component(&score_comp, &source, Some(bob.as_ref()));
        assert_eq!(
            alice_res.0.style.color,
            Some(Color::Named(NamedColor::Green))
        );
        assert_eq!(alice_res.get_text(), "12!");
        assert_eq!(bob_res.get_text(), "34!");

        let selector_comp: TextComponent =
            serde_json::from_str(r#"{"selector":"@a[sort=arbitrary]","separator":" | "}"#)?;
        let selector_res = resolve_text_component(&selector_comp, &source, None).get_text();
        assert!(selector_res.contains("Alice"));
        assert!(selector_res.contains("Bob"));
        assert!(selector_res.contains(" | "));

        let nbt_comp: TextComponent = serde_json::from_str(
            r#"{"nbt":"greeting","storage":"test:box","plain":true,"color":"aqua"}"#,
        )?;
        let nbt_res = resolve_text_component(&nbt_comp, &source, None);
        assert_eq!(nbt_res.0.style.color, Some(Color::Named(NamedColor::Aqua)));
        assert!(nbt_res.get_text().contains("hello"));

        Ok(())
    }
}
