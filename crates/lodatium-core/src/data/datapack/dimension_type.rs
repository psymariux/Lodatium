//! Datapack `dimension_type` fields & attributes, read when levels are created.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use lodatium_data::dimension::{BedRule, BedRuleOption, Dimension};
use lodatium_nbt::{Nbt, compound::NbtCompound, tag::NbtTag};
use tracing::error;

use super::DatapackManager;

static INTERNED_STRINGS: LazyLock<Mutex<HashSet<&'static str>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Interns a dimension name or tag string once for the lifetime of the process so runtime
/// datapack dimensions can populate `Dimension`'s `&'static str` fields without leaking duplicates.
pub fn intern_static_str(value: &str) -> &'static str {
    let mut set = INTERNED_STRINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&existing) = set.get(value) {
        return existing;
    }
    let leaked: &'static str = Box::leak(value.to_owned().into_boxed_str());
    set.insert(leaked);
    leaked
}

type BoolField = fn(&mut Dimension) -> &mut bool;

/// Boolean `EnvironmentAttributes` of a dimension type: key, vanilla default, field.
const BOOL_ATTRIBUTES: [(&str, bool, BoolField); 7] = [
    ("gameplay/fast_lava", false, |d| &mut d.fast_lava),
    ("gameplay/water_evaporates", false, |d| {
        &mut d.water_evaporates
    }),
    ("gameplay/respawn_anchor_works", false, |d| {
        &mut d.respawn_anchor_works
    }),
    ("gameplay/piglins_zombify", true, |d| &mut d.piglins_zombify),
    ("gameplay/snow_golem_melts", false, |d| {
        &mut d.snow_golem_melts
    }),
    ("gameplay/can_start_raid", true, |d| &mut d.can_start_raid),
    ("gameplay/nether_portal_spawns_piglin", false, |d| {
        &mut d.nether_portal_spawns_piglin
    }),
];

const BED_RULE: &str = "gameplay/bed_rule";

impl DatapackManager {
    /// `dimension` with the fields and attributes of its datapack `dimension_type` entry.
    #[must_use]
    pub fn with_dimension_type_attributes(&self, dimension: Dimension) -> Dimension {
        let dim_type_id = dimension.minecraft_name.to_owned();
        self.with_dimension_type_by_id(dimension, &dim_type_id)
    }

    /// Applies a `dimension_type` registry entry (by ID, e.g. `minecraft:overworld` or
    /// `custom:sky_type`) onto `dimension`.
    #[must_use]
    pub fn with_dimension_type_by_id(
        &self,
        mut dimension: Dimension,
        dim_type_id: &str,
    ) -> Dimension {
        let normalized_type = if dim_type_id.contains(':') {
            dim_type_id.to_owned()
        } else {
            format!("minecraft:{dim_type_id}")
        };
        if let Some(raw_id) = self
            .dynamic_registry_manager
            .get_raw_id("minecraft:dimension_type", &normalized_type)
            && let Ok(id_u8) = u8::try_from(raw_id)
        {
            dimension.id = id_u8;
        }

        let Some(bytes) = self
            .get_custom_registry_entry("minecraft:dimension_type", &normalized_type)
            .and_then(|entry| entry.data)
            .or_else(|| {
                self.dynamic_registry_manager
                    .get_entry_data("minecraft:dimension_type", &normalized_type)
            })
        else {
            return dimension;
        };

        // Only override vanilla defaults when a custom datapack entry exists OR the dimension is custom.
        let is_custom_dim_or_override = self
            .get_custom_registry_entry("minecraft:dimension_type", &normalized_type)
            .is_some()
            || dimension.minecraft_name != normalized_type;
        if !is_custom_dim_or_override {
            return dimension;
        }

        let mut cursor = std::io::Cursor::new(&bytes[..]);
        let mut reader = lodatium_nbt::deserializer::NbtReadHelperJava::new(
            lodatium_nbt::deserializer::NbtStreamReader(&mut cursor),
        );
        let Ok(root) = Nbt::read_unnamed(&mut reader).map(|nbt| nbt.root_tag) else {
            error!("Unreadable dimension_type {normalized_type}");
            return dimension;
        };

        let mut resolved = dimension.clone();
        apply_dimension_type_fields(&mut resolved, &root);

        let empty = NbtCompound::new();
        let attributes = root.get_compound("attributes").unwrap_or(&empty);
        match with_attributes(resolved, attributes) {
            Ok(final_dim) => final_dim,
            Err(key) => {
                error!("Invalid attribute {key} in dimension_type {normalized_type}");
                dimension
            }
        }
    }

    /// Constructs a full [`Dimension`] for a custom datapack dimension (`data/<ns>/dimension/*.json`).
    #[must_use]
    pub fn build_custom_dimension(
        &self,
        dim_id: &str,
        dim_type_id: &str,
        fallback_id: u8,
    ) -> Dimension {
        let mut base = match dim_type_id {
            "minecraft:the_nether" => Dimension::THE_NETHER,
            "minecraft:the_end" => Dimension::THE_END,
            _ => Dimension::OVERWORLD,
        };
        base.id = fallback_id;
        base.minecraft_name = intern_static_str(dim_id);
        self.with_dimension_type_by_id(base, dim_type_id)
    }
}

fn apply_dimension_type_fields(dimension: &mut Dimension, root: &NbtCompound) {
    if let Some(min_y) = root.get_int("min_y") {
        dimension.min_y = min_y.clamp(-2032, 2032);
    }
    if let Some(height) = root.get_int("height") {
        dimension.height = height.clamp(16, 4064);
    }
    if let Some(logical_height) = root.get_int("logical_height") {
        dimension.logical_height = logical_height.clamp(0, dimension.height);
    }
    if let Some(scale) = nbt_as_f64(root.get("coordinate_scale")) {
        dimension.coordinate_scale = scale.clamp(1e-5, 30_000_000.0);
    }
    if let Some(has_skylight) = root.get_bool("has_skylight") {
        dimension.has_skylight = has_skylight;
    }
    if let Some(has_ceiling) = root.get_bool("has_ceiling") {
        dimension.has_ceiling = has_ceiling;
    }
    if let Some(ambient) = nbt_as_f64(root.get("ambient_light")) {
        dimension.ambient_light = ambient as f32;
    }
    if let Some(fixed_time) = root
        .get_long("fixed_time")
        .or_else(|| root.get_int("fixed_time").map(i64::from))
    {
        dimension.fixed_time = Some(fixed_time);
        dimension.has_fixed_time = true;
    } else if let Some(has_fixed) = root.get_bool("has_fixed_time") {
        dimension.has_fixed_time = has_fixed;
        if !has_fixed {
            dimension.fixed_time = None;
        }
    }
    if let Some(infiniburn) = root.get_string("infiniburn") {
        dimension.infiniburn = intern_static_str(infiniburn);
    }
    if let Some(limit) = root.get_int("monster_spawn_block_light_limit") {
        dimension.monster_spawn_block_light_limit = limit.clamp(0, 15) as u8;
    }
    if let Some(timelines) = root.get_string("timelines") {
        dimension.timelines = Some(intern_static_str(timelines));
    }
    // Legacy pre-1.21.11 boolean keys supported as fallback when `attributes` is absent.
    if root.get_compound("attributes").is_none() {
        if let Some(ultrawarm) = root.get_bool("ultrawarm") {
            dimension.water_evaporates = ultrawarm;
            dimension.fast_lava = ultrawarm;
        }
        if let Some(respawn_anchor) = root.get_bool("respawn_anchor_works") {
            dimension.respawn_anchor_works = respawn_anchor;
        }
        if let Some(piglin_safe) = root.get_bool("piglin_safe") {
            dimension.piglins_zombify = !piglin_safe;
        }
        if let Some(has_raids) = root.get_bool("has_raids") {
            dimension.can_start_raid = has_raids;
        }
        if let Some(bed_works) = root.get_bool("bed_works")
            && !bed_works
        {
            dimension.bed_rule = BedRule {
                can_sleep: BedRuleOption::Never,
                can_set_spawn: BedRuleOption::Never,
                destroy_on_use: true,
            };
        }
    }
}

fn nbt_as_f64(tag: Option<&NbtTag>) -> Option<f64> {
    match tag? {
        NbtTag::Double(v) => Some(*v),
        NbtTag::Float(v) => Some(f64::from(*v)),
        NbtTag::Int(v) => Some(f64::from(*v)),
        NbtTag::Long(v) => Some(*v as f64),
        _ => None,
    }
}

fn with_attributes(
    mut dimension: Dimension,
    attributes: &NbtCompound,
) -> Result<Dimension, &'static str> {
    for (key, default, field) in BOOL_ATTRIBUTES {
        *field(&mut dimension) = bool_attribute(attributes, key, default)?;
    }
    dimension.bed_rule = bed_rule(attributes)?;
    Ok(dimension)
}

/// Attribute `key`, with or without the `minecraft:` namespace.
fn attribute<'a>(attributes: &'a NbtCompound, key: &str) -> Option<&'a NbtTag> {
    attributes
        .get(&format!("minecraft:{key}"))
        .or_else(|| attributes.get(key))
}

/// `EnvironmentAttributeMap.Entry` of a boolean attribute applied to `default`.
fn bool_attribute(
    attributes: &NbtCompound,
    key: &'static str,
    default: bool,
) -> Result<bool, &'static str> {
    let Some(tag) = attribute(attributes, key) else {
        return Ok(default);
    };
    match tag {
        NbtTag::Byte(value) => Ok(*value != 0),
        NbtTag::Compound(entry) => {
            let argument = entry.get_bool("argument").ok_or(key)?;
            match entry.get_string("modifier").ok_or(key)? {
                "override" => Ok(argument),
                "and" => Ok(argument && default),
                "nand" => Ok(!argument || !default),
                "or" => Ok(argument || default),
                "nor" => Ok(!argument && !default),
                "xor" => Ok(argument ^ default),
                "xnor" => Ok(argument == default),
                _ => Err(key),
            }
        }
        _ => Err(key),
    }
}

/// `BedRule.CODEC`, override only; default `CAN_SLEEP_WHEN_DARK`.
fn bed_rule(attributes: &NbtCompound) -> Result<BedRule, &'static str> {
    let Some(tag) = attribute(attributes, BED_RULE) else {
        return Ok(BedRule {
            can_sleep: BedRuleOption::WhenDark,
            can_set_spawn: BedRuleOption::Always,
            destroy_on_use: false,
        });
    };
    let NbtTag::Compound(rule) = tag else {
        return Err(BED_RULE);
    };
    let mut rule: &NbtCompound = rule;
    if let Some(modifier) = rule.get_string("modifier") {
        rule = match (modifier, rule.get_compound("argument")) {
            ("override", Some(argument)) => argument,
            _ => return Err(BED_RULE),
        };
    }
    let option = |name| match rule.get_string(name) {
        Some("always") => Ok(BedRuleOption::Always),
        Some("when_dark") => Ok(BedRuleOption::WhenDark),
        Some("never") => Ok(BedRuleOption::Never),
        _ => Err(BED_RULE),
    };
    Ok(BedRule {
        can_sleep: option("can_sleep")?,
        can_set_spawn: option("can_set_spawn")?,
        destroy_on_use: rule.get_bool("destroy_on_use").unwrap_or(false),
    })
}
