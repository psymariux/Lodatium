use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use lodatium_data::Advancement;
use lodatium_data::advancement_data::{AdvancementRequirement, FrameType};
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_protocol::codec::item_components::apply_json_components_to_stack;
use lodatium_protocol::java::client::play::{NetworkAdvancement, NetworkAdvancementDisplay};
use lodatium_util::identifier::Identifier;
use lodatium_util::text::TextComponent;
use lodatium_util::text::color::Color;
use lodatium_util::text::hover::HoverEvent;
use lodatium_util::text::style::Style;
use serde_json::Value;
use tracing::warn;

use crate::entity::player::advancement::predicate::CriterionConditions;

/// Full parsed display metadata for a runtime (vanilla or datapack) advancement.
#[derive(Clone)]
pub struct DynamicAdvancementDisplay {
    pub title: TextComponent,
    pub description: TextComponent,
    pub item_icon: ItemStack,
    pub frame_type: FrameType,
    pub background_texture: Option<String>,
    pub show_toast: bool,
    pub hidden: bool,
    pub announce_to_chat: bool,
    pub x: f32,
    pub y: f32,
}

/// Rewards granted when a player completes a runtime advancement.
#[derive(Clone, Debug, Default)]
pub struct DynamicAdvancementReward {
    pub experience: i32,
    pub recipes: Vec<String>,
    pub loot: Vec<String>,
    pub function: Option<String>,
}

/// A parsed criterion definition for a runtime advancement.
#[derive(Clone, Debug)]
pub struct DynamicCriterionDef {
    pub name: Arc<str>,
    pub trigger: Arc<str>,
    pub conditions: Arc<CriterionConditions>,
}

/// Complete typed representation of either a vanilla or datapack advancement.
#[derive(Clone)]
pub struct DynamicAdvancement {
    pub id: Identifier,
    pub parent: Option<Identifier>,
    pub display: Option<DynamicAdvancementDisplay>,
    pub criteria: Vec<Arc<str>>,
    pub criteria_definitions: Vec<DynamicCriterionDef>,
    pub requirements: AdvancementRequirement,
    pub reward: DynamicAdvancementReward,
    pub send_telemetry: bool,
    /// `true` when loaded from a datapack (or overridden), `false` when copied verbatim from vanilla.
    pub is_custom: bool,
}

impl DynamicAdvancement {
    #[must_use]
    pub const fn is_root(&self) -> bool {
        self.parent.is_none()
    }

    #[must_use]
    pub fn get_criterion(&self, name: &str) -> Option<&DynamicCriterionDef> {
        self.criteria_definitions
            .iter()
            .find(|c| c.name.as_ref() == name)
    }

    #[must_use]
    pub fn option_name(&self) -> Option<TextComponent> {
        self.display.as_ref().map(|display| {
            let mut over = display.title.clone();
            let color = Color::Named(display.frame_type.get_color());
            *over.0.style = Style::default().color(color);
            over = over.add_text("\n").add_child(display.description.clone());
            let mut text = display.title.clone();
            text.0.style.hover_event = Some(HoverEvent::show_text(over));
            text.wrap_in_square_brackets().color(color)
        })
    }

    #[must_use]
    pub fn name(&self) -> TextComponent {
        self.option_name()
            .unwrap_or_else(|| TextComponent::text(self.id.to_string()))
    }

    #[must_use]
    pub fn to_network_advancement(&self) -> NetworkAdvancement {
        NetworkAdvancement {
            id: self.id.clone(),
            parent: self.parent.clone(),
            display: self.display.as_ref().map(|d| NetworkAdvancementDisplay {
                title: d.title.clone(),
                description: d.description.clone(),
                item_icon: d.item_icon.clone(),
                frame_type: d.frame_type,
                background_texture: d.background_texture.clone(),
                show_toast: d.show_toast,
                hidden: d.hidden,
                x: d.x,
                y: d.y,
            }),
            criteria: self.criteria.iter().map(ToString::to_string).collect(),
            requirements: self
                .requirements
                .requirements
                .iter()
                .map(|group| group.iter().map(ToString::to_string).collect())
                .collect(),
            send_telemetry: self.send_telemetry,
        }
    }

    /// Converts a compile-time vanilla [`Advancement`] into a [`DynamicAdvancement`].
    #[must_use]
    pub fn from_static(
        adv: &'static Advancement,
        cached_conditions: &HashMap<(&'static Advancement, &'static str), Arc<CriterionConditions>>,
    ) -> Self {
        let display = adv.display.as_ref().map(|d| DynamicAdvancementDisplay {
            title: d.get_title(),
            description: d.get_description(),
            item_icon: d.item_icon.clone(),
            frame_type: d.frame_type,
            background_texture: d.background_texture.map(ToOwned::to_owned),
            show_toast: d.show_toast,
            hidden: d.hidden,
            announce_to_chat: d.announce_to_chat,
            x: d.x,
            y: d.y,
        });
        let criteria: Vec<Arc<str>> = adv.criteria.iter().map(|c| Arc::from(*c)).collect();
        let criteria_definitions: Vec<DynamicCriterionDef> = adv
            .criteria_definitions
            .iter()
            .map(|c| {
                let conditions = cached_conditions
                    .get(&(adv, c.name))
                    .cloned()
                    .unwrap_or_else(|| Arc::new(CriterionConditions::from(c.conditions)));
                DynamicCriterionDef {
                    name: Arc::from(c.name),
                    trigger: Arc::from(c.trigger),
                    conditions,
                }
            })
            .collect();
        let requirements = AdvancementRequirement::from_const(adv.requirements);
        let reward = DynamicAdvancementReward {
            experience: adv.reward.experience,
            recipes: Vec::new(),
            loot: Vec::new(),
            function: None,
        };
        Self {
            id: adv.id.clone(),
            parent: adv.parent.clone(),
            display,
            criteria,
            criteria_definitions,
            requirements,
            reward,
            send_telemetry: adv.send_telemetry,
            is_custom: false,
        }
    }

    /// Parses a datapack advancement JSON document into a [`DynamicAdvancement`].
    pub fn from_json(id_str: &str, val: &Value) -> Result<Self, String> {
        let id = Identifier::parse(id_str)
            .map_err(|err| format!("invalid advancement id '{id_str}': {err:?}"))?;

        let parent = match val.get("parent").and_then(Value::as_str) {
            Some(p) if !p.is_empty() => Some(
                Identifier::parse(p)
                    .map_err(|err| format!("invalid parent '{p}' in '{id_str}': {err:?}"))?,
            ),
            _ => None,
        };

        let display = val.get("display").and_then(parse_display);

        let crit_obj = val
            .get("criteria")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("advancement '{id_str}' is missing criteria object"))?;
        if crit_obj.is_empty() {
            return Err(format!("advancement '{id_str}' has empty criteria"));
        }

        let mut criteria: Vec<Arc<str>> = Vec::with_capacity(crit_obj.len());
        let mut criteria_definitions: Vec<DynamicCriterionDef> = Vec::with_capacity(crit_obj.len());
        for (name, c_val) in crit_obj {
            let raw_trigger = c_val
                .get("trigger")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    format!("advancement '{id_str}' criterion '{name}' is missing trigger")
                })?;
            let trigger = if raw_trigger.contains(':') {
                raw_trigger.to_owned()
            } else {
                format!("minecraft:{raw_trigger}")
            };
            let cond_str = c_val
                .get("conditions")
                .map_or_else(|| "{}".to_owned(), ToString::to_string);
            let parsed = Arc::new(CriterionConditions::parse(&trigger, &cond_str));
            let name_arc: Arc<str> = Arc::from(name.as_str());
            criteria.push(name_arc.clone());
            criteria_definitions.push(DynamicCriterionDef {
                name: name_arc,
                trigger: Arc::from(trigger),
                conditions: parsed,
            });
        }

        let requirements = parse_requirements(val.get("requirements"), &criteria)?;
        let reward = val
            .get("rewards")
            .map_or_else(DynamicAdvancementReward::default, parse_rewards);
        let send_telemetry = val
            .get("sends_telemetry_event")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        Ok(Self {
            id,
            parent,
            display,
            criteria,
            criteria_definitions,
            requirements,
            reward,
            send_telemetry,
            is_custom: true,
        })
    }
}

fn parse_text_component(val: &Value) -> TextComponent {
    serde_json::from_value::<TextComponent>(val.clone()).unwrap_or_else(|_| {
        val.as_str().map_or_else(
            || TextComponent::text(val.to_string()),
            |s| TextComponent::text(s.to_owned()),
        )
    })
}

fn parse_display(val: &Value) -> Option<DynamicAdvancementDisplay> {
    let obj = val.as_object()?;
    let title = obj
        .get("title")
        .map_or_else(|| TextComponent::text(""), parse_text_component);
    let description = obj
        .get("description")
        .map_or_else(|| TextComponent::text(""), parse_text_component);

    let item_icon = parse_icon(obj.get("icon"));
    let frame_type = match obj.get("frame").and_then(Value::as_str) {
        Some("challenge") => FrameType::Challenge,
        Some("goal") => FrameType::Goal,
        _ => FrameType::Task,
    };
    let background_texture = obj
        .get("background")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let show_toast = obj
        .get("show_toast")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let announce_to_chat = obj
        .get("announce_to_chat")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let hidden = obj.get("hidden").and_then(Value::as_bool).unwrap_or(false);

    Some(DynamicAdvancementDisplay {
        title,
        description,
        item_icon,
        frame_type,
        background_texture,
        show_toast,
        hidden,
        announce_to_chat,
        x: 0.0,
        y: 0.0,
    })
}

fn parse_icon(val: Option<&Value>) -> ItemStack {
    let Some(obj) = val.and_then(Value::as_object) else {
        return ItemStack::new(1, &Item::STONE);
    };
    let raw_id = obj
        .get("id")
        .or_else(|| obj.get("item"))
        .and_then(Value::as_str)
        .unwrap_or("minecraft:stone");
    let clean = raw_id.strip_prefix("minecraft:").unwrap_or(raw_id);
    let item = Item::from_registry_key(clean).unwrap_or(&Item::STONE);
    let count = obj
        .get("count")
        .and_then(Value::as_u64)
        .map_or(1, |c| c.clamp(1, 99) as u8);
    let mut stack = ItemStack::new(count, item);
    if let Some(components) = obj.get("components").and_then(Value::as_object) {
        apply_json_components_to_stack(&mut stack, components);
    }
    stack
}

fn parse_requirements(
    val: Option<&Value>,
    criteria: &[Arc<str>],
) -> Result<AdvancementRequirement, String> {
    if let Some(arr) = val.and_then(Value::as_array) {
        let mut groups = Vec::with_capacity(arr.len());
        for group_val in arr {
            let group_arr = group_val
                .as_array()
                .ok_or_else(|| "advancement requirements entry is not an array".to_owned())?;
            let mut group = Vec::with_capacity(group_arr.len());
            for item in group_arr {
                let name = item
                    .as_str()
                    .ok_or_else(|| "advancement requirement name is not a string".to_owned())?;
                if !criteria.iter().any(|c| c.as_ref() == name) {
                    return Err(format!(
                        "advancement requirement references unknown criterion '{name}'"
                    ));
                }
                group.push(Arc::from(name));
            }
            if !group.is_empty() {
                groups.push(group);
            }
        }
        return Ok(AdvancementRequirement {
            requirements: groups,
        });
    }

    // Default (vanilla `AdvancementRequirements.allOf`): every criterion must be satisfied.
    Ok(AdvancementRequirement {
        requirements: criteria.iter().map(|c| vec![c.clone()]).collect(),
    })
}

fn parse_rewards(val: &Value) -> DynamicAdvancementReward {
    let Some(obj) = val.as_object() else {
        return DynamicAdvancementReward::default();
    };
    let experience = obj
        .get("experience")
        .and_then(Value::as_i64)
        .map_or(0, |v| {
            v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        });
    let recipes = obj
        .get("recipes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let loot = obj
        .get("loot")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let function = obj
        .get("function")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    DynamicAdvancementReward {
        experience,
        recipes,
        loot,
        function,
    }
}

/// A parsed dynamic advancement definition from a datapack with pre-parsed criteria and full model.
#[derive(Clone)]
pub struct DynamicAdvancementDefinition {
    pub id: String,
    pub json: String,
    pub criteria: HashMap<String, (String, Arc<CriterionConditions>)>,
    pub advancement: Arc<DynamicAdvancement>,
}

/// Loads all advancement JSON files from a directory recursively into `registry`.
pub fn load_advancements_from_dir<S: std::hash::BuildHasher>(
    namespace: &str,
    dir: &Path,
    registry: &mut HashMap<String, DynamicAdvancementDefinition, S>,
) -> usize {
    if !dir.is_dir() {
        return 0;
    }
    let before = registry.len();
    load_advancements_recursive(namespace, dir, dir, registry);
    registry.len() - before
}

fn load_advancements_recursive<S: std::hash::BuildHasher>(
    namespace: &str,
    base_dir: &Path,
    current_dir: &Path,
    registry: &mut HashMap<String, DynamicAdvancementDefinition, S>,
) {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            load_advancements_recursive(namespace, base_dir, &path, registry);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            && let Ok(rel_path) = path.strip_prefix(base_dir)
        {
            let mut stem_path = rel_path.to_string_lossy().to_string();
            if let Some(stem) = stem_path.strip_suffix(".json") {
                stem_path = stem.to_string();
            }
            let stem_path = stem_path.replace('\\', "/");
            let adv_id = format!("{namespace}:{stem_path}");

            if let Ok(content) = super::read_json_file(&path) {
                match serde_json::from_str::<Value>(&content) {
                    Ok(val) => match DynamicAdvancement::from_json(&adv_id, &val) {
                        Ok(parsed_adv) => {
                            let criteria = parsed_adv
                                .criteria_definitions
                                .iter()
                                .map(|c| {
                                    (
                                        c.name.to_string(),
                                        (c.trigger.to_string(), c.conditions.clone()),
                                    )
                                })
                                .collect();
                            registry.insert(
                                adv_id.clone(),
                                DynamicAdvancementDefinition {
                                    id: adv_id,
                                    json: content,
                                    criteria,
                                    advancement: Arc::new(parsed_adv),
                                },
                            );
                        }
                        Err(err) => {
                            registry.remove(&adv_id);
                            warn!(
                                "Skipping invalid advancement {adv_id} ({}): {err}",
                                path.display()
                            );
                        }
                    },
                    Err(err) => {
                        registry.remove(&adv_id);
                        warn!(
                            "Failed to parse advancement JSON at {}: {err}",
                            path.display()
                        );
                    }
                }
            }
        }
    }
}
