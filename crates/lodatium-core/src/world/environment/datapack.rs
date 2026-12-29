//! Parsed datapack environment attributes, biome attribute layers, and timeline tracks.

use lodatium_data::dimension::{BedRule, BedRuleOption};
use lodatium_data::environment_attribute::{
    Activity, EnvironmentAttribute, EnvironmentAttributeType, MoonPhase,
};
use lodatium_nbt::{Nbt, compound::NbtCompound, tag::NbtTag};
use rustc_hash::FxHashMap;
use std::collections::HashMap;

use crate::data::datapack::DatapackManager;

/// Boolean environment attribute modifier matching vanilla `BooleanModifier`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolModifier {
    Override,
    And,
    Nand,
    Or,
    Nor,
    Xor,
    Xnor,
}

impl BoolModifier {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "override" => Some(Self::Override),
            "and" => Some(Self::And),
            "nand" => Some(Self::Nand),
            "or" => Some(Self::Or),
            "nor" => Some(Self::Nor),
            "xor" => Some(Self::Xor),
            "xnor" => Some(Self::Xnor),
            _ => None,
        }
    }

    #[must_use]
    pub const fn apply(self, base: bool, argument: bool) -> bool {
        match self {
            Self::Override => argument,
            Self::And => base && argument,
            Self::Nand => !(base && argument),
            Self::Or => base || argument,
            Self::Nor => !(base || argument),
            Self::Xor => base ^ argument,
            Self::Xnor => base == argument,
        }
    }
}

/// Float environment attribute modifier matching vanilla `FloatModifier`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatModifier {
    Override,
    Add,
    Subtract,
    Multiply,
    Minimum,
    Maximum,
}

impl FloatModifier {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "override" => Some(Self::Override),
            "add" => Some(Self::Add),
            "subtract" => Some(Self::Subtract),
            "multiply" => Some(Self::Multiply),
            "minimum" => Some(Self::Minimum),
            "maximum" => Some(Self::Maximum),
            _ => None,
        }
    }

    #[must_use]
    pub const fn apply(self, base: f32, argument: f32) -> f32 {
        match self {
            Self::Override => argument,
            Self::Add => base + argument,
            Self::Subtract => base - argument,
            Self::Multiply => base * argument,
            Self::Minimum => base.min(argument),
            Self::Maximum => base.max(argument),
        }
    }
}

/// A parsed track from a `minecraft:timeline` entry.
#[derive(Clone, Debug)]
pub enum ParsedTrack {
    Bool {
        keyframes: Vec<(i32, bool)>,
        modifier: BoolModifier,
    },
    Float {
        keyframes: Vec<(i32, f32)>,
        constant_ease: bool,
        modifier: FloatModifier,
    },
    TriState {
        keyframes: Vec<(i32, Option<bool>)>,
    },
    MoonPhase {
        keyframes: Vec<(i32, MoonPhase)>,
    },
    Activity {
        keyframes: Vec<(i32, Activity)>,
    },
}

/// Parsed `minecraft:timeline` entry.
#[derive(Clone, Debug, Default)]
pub struct ParsedTimeline {
    pub period_ticks: Option<i32>,
    pub tracks: FxHashMap<EnvironmentAttribute, ParsedTrack>,
}

/// Parsed attribute overrides from a `dimension_type` or `worldgen/biome` entry.
#[derive(Clone, Debug, Default)]
pub struct AttributeOverrides {
    pub bools: Vec<(EnvironmentAttribute, BoolModifier, bool)>,
    pub floats: Vec<(EnvironmentAttribute, FloatModifier, f32)>,
    pub tri_states: Vec<(EnvironmentAttribute, Option<bool>)>,
    pub bed_rule: Option<BedRule>,
    pub moon_phase: Option<MoonPhase>,
    pub villager_activity: Option<Activity>,
    pub baby_villager_activity: Option<Activity>,
}

impl AttributeOverrides {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.bools.is_empty()
            && self.floats.is_empty()
            && self.tri_states.is_empty()
            && self.bed_rule.is_none()
            && self.moon_phase.is_none()
            && self.villager_activity.is_none()
            && self.baby_villager_activity.is_none()
    }

    #[must_use]
    pub fn apply_bool(&self, attr: EnvironmentAttribute, mut value: bool) -> bool {
        for &(key, modifier, arg) in &self.bools {
            if key == attr {
                value = modifier.apply(value, arg);
            }
        }
        value
    }

    #[must_use]
    pub fn apply_f32(&self, attr: EnvironmentAttribute, mut value: f32) -> f32 {
        for &(key, modifier, arg) in &self.floats {
            if key == attr {
                value = modifier.apply(value, arg);
            }
        }
        value
    }

    #[must_use]
    pub fn apply_tri_state(
        &self,
        attr: EnvironmentAttribute,
        mut value: Option<bool>,
    ) -> Option<bool> {
        for &(key, arg) in &self.tri_states {
            if key == attr {
                value = arg;
            }
        }
        value
    }
}

/// Parsed environment overrides for a single `dimension_type`.
#[derive(Clone, Debug, Default)]
pub struct DimensionEnvironmentOverrides {
    pub attributes: AttributeOverrides,
    pub timelines: Option<Vec<String>>,
}

/// Snapshot of datapack environment attributes, biome layers, and custom timelines.
#[derive(Clone, Debug, Default)]
pub struct EnvironmentRegistry {
    pub timelines: FxHashMap<String, ParsedTimeline>,
    pub timeline_tags: FxHashMap<String, Vec<String>>,
    pub dimension_overrides: FxHashMap<String, DimensionEnvironmentOverrides>,
    pub biome_overrides: FxHashMap<String, AttributeOverrides>,
}

impl EnvironmentRegistry {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.timelines.is_empty()
            && self.dimension_overrides.is_empty()
            && self.biome_overrides.is_empty()
    }

    /// Builds a snapshot from custom datapack entries currently loaded into `dm`.
    #[must_use]
    pub fn from_datapack_manager(
        dm: &DatapackManager,
        resolved_tags: &HashMap<String, Vec<String>>,
    ) -> Self {
        let mut reg = Self::default();
        let custom_timelines = dm.get_custom_registry_entries("minecraft:timeline");
        for entry in custom_timelines {
            if let Some(bytes) = entry.data
                && let Some(root) = read_unnamed_nbt(&bytes)
            {
                let id = normalize_id(&entry.entry_id);
                let parsed = parse_timeline(&root);
                if !parsed.tracks.is_empty() {
                    reg.timelines.insert(id, parsed);
                }
            }
        }

        for (tag, values) in resolved_tags {
            let norm_tag = normalize_id(tag);
            let norm_values = values.iter().map(|v| normalize_id(v)).collect();
            reg.timeline_tags.insert(norm_tag, norm_values);
        }

        for entry in dm.get_custom_registry_entries("minecraft:dimension_type") {
            if let Some(bytes) = entry.data
                && let Some(root) = read_unnamed_nbt(&bytes)
            {
                let id = normalize_id(&entry.entry_id);
                let attributes = root
                    .get_compound("attributes")
                    .map(parse_attribute_overrides)
                    .unwrap_or_default();
                let timelines = parse_timelines_field(root.get("timelines"));
                if !attributes.is_empty() || timelines.is_some() {
                    reg.dimension_overrides.insert(
                        id,
                        DimensionEnvironmentOverrides {
                            attributes,
                            timelines,
                        },
                    );
                }
            }
        }

        for entry in dm.get_custom_registry_entries("minecraft:worldgen/biome") {
            if let Some(bytes) = entry.data
                && let Some(root) = read_unnamed_nbt(&bytes)
                && let Some(attrs) = root.get_compound("attributes")
            {
                let overrides = parse_attribute_overrides(attrs);
                if !overrides.is_empty() {
                    reg.biome_overrides
                        .insert(normalize_id(&entry.entry_id), overrides);
                }
            }
        }

        reg
    }

    /// Resolves the timeline IDs active for `dim_id` given its static `fallback_tag`.
    #[must_use]
    pub fn resolve_dimension_timelines(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
    ) -> Vec<String> {
        let norm_dim = normalize_id(dim_id);
        let specs = self
            .dimension_overrides
            .get(&norm_dim)
            .and_then(|o| o.timelines.as_deref());
        let mut out = Vec::new();
        let mut visited = Vec::new();
        if let Some(specs) = specs {
            for spec in specs {
                self.push_timeline_spec(spec, &mut visited, &mut out);
            }
        } else if let Some(tag) = fallback_tag {
            self.push_timeline_spec(tag, &mut visited, &mut out);
        }
        out
    }

    fn push_timeline_spec(&self, spec: &str, visited: &mut Vec<String>, out: &mut Vec<String>) {
        if let Some(tag) = spec.strip_prefix('#') {
            let norm = normalize_id(tag);
            if visited.contains(&norm) {
                return;
            }
            visited.push(norm.clone());
            if let Some(members) = self.timeline_tags.get(&norm) {
                for member in members {
                    self.push_timeline_spec(member, visited, out);
                }
            }
        } else {
            let norm = normalize_id(spec);
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    }

    /// Returns whether any active custom timeline for `dim_id` defines a track for `attr`.
    #[must_use]
    pub fn has_timeline_track(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
        attr: EnvironmentAttribute,
    ) -> bool {
        if self.timelines.is_empty() {
            return false;
        }
        self.resolve_dimension_timelines(dim_id, fallback_tag)
            .iter()
            .any(|id| {
                self.timelines
                    .get(id)
                    .is_some_and(|timeline| timeline.tracks.contains_key(&attr))
            })
    }

    /// Returns any custom timeline overrides targeting `attr` in the given dimension.
    #[must_use]
    pub fn apply_timeline_bool(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
        attr: EnvironmentAttribute,
        ticks: i64,
        mut base: bool,
    ) -> Option<bool> {
        if self.timelines.is_empty() {
            return None;
        }
        let mut matched = false;
        for id in self.resolve_dimension_timelines(dim_id, fallback_tag) {
            if let Some(timeline) = self.timelines.get(&id)
                && let Some(ParsedTrack::Bool {
                    keyframes,
                    modifier,
                }) = timeline.tracks.get(&attr)
            {
                let sampled = sample_bool_keyframes(keyframes, timeline.period_ticks, ticks);
                base = modifier.apply(base, sampled);
                matched = true;
            }
        }
        matched.then_some(base)
    }

    #[must_use]
    pub fn apply_timeline_f32(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
        attr: EnvironmentAttribute,
        ticks: i64,
        mut base: f32,
    ) -> Option<f32> {
        if self.timelines.is_empty() {
            return None;
        }
        let mut matched = false;
        for id in self.resolve_dimension_timelines(dim_id, fallback_tag) {
            if let Some(timeline) = self.timelines.get(&id)
                && let Some(ParsedTrack::Float {
                    keyframes,
                    constant_ease,
                    modifier,
                }) = timeline.tracks.get(&attr)
            {
                let sampled =
                    sample_float_keyframes(keyframes, timeline.period_ticks, *constant_ease, ticks);
                base = modifier.apply(base, sampled);
                matched = true;
            }
        }
        matched.then_some(base)
    }

    #[must_use]
    pub fn apply_timeline_tri_state(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
        attr: EnvironmentAttribute,
        ticks: i64,
    ) -> Option<Option<bool>> {
        if self.timelines.is_empty() {
            return None;
        }
        let mut result = None;
        for id in self.resolve_dimension_timelines(dim_id, fallback_tag) {
            if let Some(timeline) = self.timelines.get(&id)
                && let Some(ParsedTrack::TriState { keyframes }) = timeline.tracks.get(&attr)
            {
                result = Some(sample_tri_state_keyframes(
                    keyframes,
                    timeline.period_ticks,
                    ticks,
                ));
            }
        }
        result
    }

    #[must_use]
    pub fn apply_timeline_moon_phase(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
        ticks: i64,
    ) -> Option<MoonPhase> {
        if self.timelines.is_empty() {
            return None;
        }
        let mut result = None;
        for id in self.resolve_dimension_timelines(dim_id, fallback_tag) {
            if let Some(timeline) = self.timelines.get(&id)
                && let Some(ParsedTrack::MoonPhase { keyframes }) =
                    timeline.tracks.get(&EnvironmentAttribute::VisualMoonPhase)
            {
                result = sample_step_keyframes(keyframes, timeline.period_ticks, ticks);
            }
        }
        result
    }

    #[must_use]
    pub fn apply_timeline_activity(
        &self,
        dim_id: &str,
        fallback_tag: Option<&str>,
        baby: bool,
        ticks: i64,
    ) -> Option<Activity> {
        if self.timelines.is_empty() {
            return None;
        }
        let attr = if baby {
            EnvironmentAttribute::GameplayBabyVillagerActivity
        } else {
            EnvironmentAttribute::GameplayVillagerActivity
        };
        let mut result = None;
        for id in self.resolve_dimension_timelines(dim_id, fallback_tag) {
            if let Some(timeline) = self.timelines.get(&id)
                && let Some(ParsedTrack::Activity { keyframes }) = timeline.tracks.get(&attr)
            {
                result = sample_step_keyframes(keyframes, timeline.period_ticks, ticks);
            }
        }
        result
    }
}

fn normalize_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

fn read_unnamed_nbt(bytes: &[u8]) -> Option<NbtCompound> {
    let mut cursor = std::io::Cursor::new(bytes);
    let mut reader = lodatium_nbt::deserializer::NbtReadHelperJava::new(
        lodatium_nbt::deserializer::NbtStreamReader(&mut cursor),
    );
    Nbt::read_unnamed(&mut reader).ok().map(|nbt| nbt.root_tag)
}

fn nbt_as_f32(tag: &NbtTag) -> Option<f32> {
    match tag {
        NbtTag::Float(v) => Some(*v),
        NbtTag::Double(v) => Some(*v as f32),
        NbtTag::Int(v) => Some(*v as f32),
        NbtTag::Long(v) => Some(*v as f32),
        NbtTag::Short(v) => Some(f32::from(*v)),
        NbtTag::Byte(v) => Some(f32::from(*v)),
        _ => None,
    }
}

fn parse_timelines_field(tag: Option<&NbtTag>) -> Option<Vec<String>> {
    match tag? {
        NbtTag::String(s) => Some(vec![s.to_string()]),
        NbtTag::List(list) => {
            let items: Vec<String> = list
                .iter()
                .filter_map(|t| match t {
                    NbtTag::String(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect();
            (!items.is_empty()).then_some(items)
        }
        _ => None,
    }
}

fn parse_attribute_overrides(attrs: &NbtCompound) -> AttributeOverrides {
    let mut out = AttributeOverrides::default();
    for (raw_key, tag) in &attrs.child_tags {
        let Some(attr) = EnvironmentAttribute::from_name(raw_key) else {
            continue;
        };
        match attr.attribute_type() {
            EnvironmentAttributeType::Boolean => {
                if let Some((modifier, value)) = parse_bool_entry(tag) {
                    out.bools.push((attr, modifier, value));
                }
            }
            EnvironmentAttributeType::Float | EnvironmentAttributeType::AngleDegrees => {
                if let Some((modifier, value)) = parse_float_entry(tag) {
                    out.floats.push((attr, modifier, value));
                }
            }
            EnvironmentAttributeType::TriState => {
                if let Some(value) = parse_tri_state_entry(tag) {
                    out.tri_states.push((attr, value.into_option()));
                }
            }
            EnvironmentAttributeType::BedRule if attr == EnvironmentAttribute::GameplayBedRule => {
                if let Some(rule) = parse_bed_rule_entry(tag) {
                    out.bed_rule = Some(rule);
                }
            }
            EnvironmentAttributeType::MoonPhase => {
                if let Some(phase) = parse_string_entry(tag).and_then(MoonPhase::from_name) {
                    out.moon_phase = Some(phase);
                }
            }
            EnvironmentAttributeType::Activity => {
                if let Some(act) = parse_string_entry(tag).and_then(Activity::from_name) {
                    if attr == EnvironmentAttribute::GameplayBabyVillagerActivity {
                        out.baby_villager_activity = Some(act);
                    } else if attr == EnvironmentAttribute::GameplayVillagerActivity {
                        out.villager_activity = Some(act);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_bool_entry(tag: &NbtTag) -> Option<(BoolModifier, bool)> {
    match tag {
        NbtTag::Byte(v) => Some((BoolModifier::Override, *v != 0)),
        NbtTag::Compound(c) => {
            let arg = c.get_bool("argument")?;
            let modifier = c
                .get_string("modifier")
                .and_then(BoolModifier::from_name)
                .unwrap_or(BoolModifier::Override);
            Some((modifier, arg))
        }
        _ => None,
    }
}

fn parse_float_entry(tag: &NbtTag) -> Option<(FloatModifier, f32)> {
    if let Some(v) = nbt_as_f32(tag) {
        return Some((FloatModifier::Override, v));
    }
    let NbtTag::Compound(c) = tag else {
        return None;
    };
    let arg = nbt_as_f32(c.get("argument")?)?;
    let modifier = c
        .get_string("modifier")
        .and_then(FloatModifier::from_name)
        .unwrap_or(FloatModifier::Override);
    Some((modifier, arg))
}

#[derive(Clone, Copy)]
enum ParsedTriState {
    True,
    False,
    Default,
}

impl ParsedTriState {
    const fn into_option(self) -> Option<bool> {
        match self {
            Self::True => Some(true),
            Self::False => Some(false),
            Self::Default => None,
        }
    }
}

fn parse_tri_state_entry(tag: &NbtTag) -> Option<ParsedTriState> {
    match tag {
        NbtTag::Byte(v) => Some(if *v != 0 {
            ParsedTriState::True
        } else {
            ParsedTriState::False
        }),
        NbtTag::String(s) => match s.as_ref() {
            "true" => Some(ParsedTriState::True),
            "false" => Some(ParsedTriState::False),
            "default" => Some(ParsedTriState::Default),
            _ => None,
        },
        NbtTag::Compound(c) => {
            let arg = c.get("argument")?;
            parse_tri_state_entry(arg)
        }
        _ => None,
    }
}

fn parse_string_entry(tag: &NbtTag) -> Option<&str> {
    match tag {
        NbtTag::String(s) => Some(s.as_ref()),
        NbtTag::Compound(c) => c.get("argument").and_then(parse_string_entry),
        _ => None,
    }
}

fn parse_bed_rule_entry(tag: &NbtTag) -> Option<BedRule> {
    let NbtTag::Compound(rule) = tag else {
        return None;
    };
    let inner = rule.get_compound("argument").unwrap_or(rule);
    let opt = |name| match inner.get_string(name)? {
        "always" => Some(BedRuleOption::Always),
        "when_dark" => Some(BedRuleOption::WhenDark),
        "never" => Some(BedRuleOption::Never),
        _ => None,
    };
    Some(BedRule {
        can_sleep: opt("can_sleep")?,
        can_set_spawn: opt("can_set_spawn")?,
        destroy_on_use: inner.get_bool("destroy_on_use").unwrap_or(false),
    })
}

fn parse_timeline(root: &NbtCompound) -> ParsedTimeline {
    let period_ticks = root
        .get_int("period_ticks")
        .or_else(|| root.get_long("period_ticks").map(|v| v as i32));
    let mut tracks = FxHashMap::default();
    if let Some(tracks_compound) = root.get_compound("tracks") {
        for (raw_key, tag) in &tracks_compound.child_tags {
            let Some(attr) = EnvironmentAttribute::from_name(raw_key) else {
                continue;
            };
            let NbtTag::Compound(track) = tag else {
                continue;
            };
            if let Some(parsed) = parse_track(attr, track) {
                tracks.insert(attr, parsed);
            }
        }
    }
    ParsedTimeline {
        period_ticks,
        tracks,
    }
}

fn parse_track(attr: EnvironmentAttribute, track: &NbtCompound) -> Option<ParsedTrack> {
    let keyframes_list = track.get_list("keyframes")?;
    let constant_ease = track.get_string("ease") == Some("constant");
    match attr.attribute_type() {
        EnvironmentAttributeType::Boolean => parse_bool_track(keyframes_list, track),
        EnvironmentAttributeType::Float | EnvironmentAttributeType::AngleDegrees => {
            parse_float_track(keyframes_list, track, constant_ease)
        }
        EnvironmentAttributeType::TriState => {
            let mut keyframes: Vec<_> = keyframes_list
                .iter()
                .filter_map(|entry| {
                    let NbtTag::Compound(c) = entry else {
                        return None;
                    };
                    Some((
                        c.get_int("ticks")?,
                        c.get("value")
                            .and_then(parse_tri_state_entry)?
                            .into_option(),
                    ))
                })
                .collect();
            keyframes.sort_by_key(|&(t, _)| t);
            (!keyframes.is_empty()).then_some(ParsedTrack::TriState { keyframes })
        }
        EnvironmentAttributeType::MoonPhase => {
            let mut keyframes: Vec<_> = keyframes_list
                .iter()
                .filter_map(|entry| {
                    let NbtTag::Compound(c) = entry else {
                        return None;
                    };
                    Some((
                        c.get_int("ticks")?,
                        c.get_string("value").and_then(MoonPhase::from_name)?,
                    ))
                })
                .collect();
            keyframes.sort_by_key(|&(t, _)| t);
            (!keyframes.is_empty()).then_some(ParsedTrack::MoonPhase { keyframes })
        }
        EnvironmentAttributeType::Activity => {
            let mut keyframes: Vec<_> = keyframes_list
                .iter()
                .filter_map(|entry| {
                    let NbtTag::Compound(c) = entry else {
                        return None;
                    };
                    Some((
                        c.get_int("ticks")?,
                        c.get_string("value").and_then(Activity::from_name)?,
                    ))
                })
                .collect();
            keyframes.sort_by_key(|&(t, _)| t);
            (!keyframes.is_empty()).then_some(ParsedTrack::Activity { keyframes })
        }
        _ => None,
    }
}

fn parse_bool_track(keyframes_list: &[NbtTag], track: &NbtCompound) -> Option<ParsedTrack> {
    let mut keyframes: Vec<_> = keyframes_list
        .iter()
        .filter_map(|entry| {
            let NbtTag::Compound(c) = entry else {
                return None;
            };
            Some((c.get_int("ticks")?, c.get_bool("value")?))
        })
        .collect();
    keyframes.sort_by_key(|&(t, _)| t);
    let modifier = track
        .get_string("modifier")
        .and_then(BoolModifier::from_name)
        .unwrap_or(BoolModifier::Override);
    (!keyframes.is_empty()).then_some(ParsedTrack::Bool {
        keyframes,
        modifier,
    })
}

fn parse_float_track(
    keyframes_list: &[NbtTag],
    track: &NbtCompound,
    constant_ease: bool,
) -> Option<ParsedTrack> {
    let mut keyframes: Vec<_> = keyframes_list
        .iter()
        .filter_map(|entry| {
            let NbtTag::Compound(c) = entry else {
                return None;
            };
            Some((c.get_int("ticks")?, c.get("value").and_then(nbt_as_f32)?))
        })
        .collect();
    keyframes.sort_by_key(|&(t, _)| t);
    let modifier = track
        .get_string("modifier")
        .and_then(FloatModifier::from_name)
        .unwrap_or(FloatModifier::Override);
    (!keyframes.is_empty()).then_some(ParsedTrack::Float {
        keyframes,
        constant_ease,
        modifier,
    })
}

fn wrap_ticks(period_ticks: Option<i32>, ticks: i64) -> i64 {
    period_ticks
        .filter(|&p| p > 0)
        .map_or(ticks, |p| ticks.rem_euclid(i64::from(p)))
}

#[must_use]
pub fn sample_bool_keyframes(
    keyframes: &[(i32, bool)],
    period_ticks: Option<i32>,
    ticks: i64,
) -> bool {
    let Some(first) = keyframes.first() else {
        return false;
    };
    let t = wrap_ticks(period_ticks, ticks);
    if t < i64::from(first.0) {
        return period_ticks.is_some_and(|p| p > 0) && keyframes.last().is_some_and(|k| k.1);
    }
    let mut value = first.1;
    for &(kt, kv) in keyframes {
        if i64::from(kt) <= t {
            value = kv;
        } else {
            break;
        }
    }
    value
}

#[must_use]
pub fn sample_float_keyframes(
    keyframes: &[(i32, f32)],
    period_ticks: Option<i32>,
    constant_ease: bool,
    ticks: i64,
) -> f32 {
    if keyframes.is_empty() {
        return 0.0;
    }
    if keyframes.len() == 1 {
        return keyframes[0].1;
    }
    let t = wrap_ticks(period_ticks, ticks);
    if constant_ease {
        return sample_step_keyframes(keyframes, period_ticks, t).unwrap_or(keyframes[0].1);
    }
    let first = keyframes[0];
    let last = keyframes[keyframes.len() - 1];
    let Some(period) = period_ticks.filter(|&p| p > 0).map(i64::from) else {
        if t <= i64::from(first.0) {
            return first.1;
        }
        if t >= i64::from(last.0) {
            return last.1;
        }
        for pair in keyframes.windows(2) {
            let (t0, v0) = (i64::from(pair[0].0), pair[0].1);
            let (t1, v1) = (i64::from(pair[1].0), pair[1].1);
            if t >= t0 && t <= t1 {
                let frac = if t1 == t0 {
                    0.0
                } else {
                    (t - t0) as f32 / (t1 - t0) as f32
                };
                return (v1 - v0).mul_add(frac, v0);
            }
        }
        return last.1;
    };
    if t < i64::from(first.0) || t >= i64::from(last.0) {
        let span = (i64::from(first.0) + period - i64::from(last.0)) as f32;
        let dist = if t >= i64::from(last.0) {
            (t - i64::from(last.0)) as f32
        } else {
            (t + period - i64::from(last.0)) as f32
        };
        let frac = if span <= 0.0 { 0.0 } else { dist / span };
        return (first.1 - last.1).mul_add(frac, last.1);
    }
    for pair in keyframes.windows(2) {
        let (t0, v0) = (i64::from(pair[0].0), pair[0].1);
        let (t1, v1) = (i64::from(pair[1].0), pair[1].1);
        if t >= t0 && t <= t1 {
            let frac = if t1 == t0 {
                0.0
            } else {
                (t - t0) as f32 / (t1 - t0) as f32
            };
            return (v1 - v0).mul_add(frac, v0);
        }
    }
    last.1
}

#[must_use]
pub fn sample_tri_state_keyframes(
    keyframes: &[(i32, Option<bool>)],
    period_ticks: Option<i32>,
    ticks: i64,
) -> Option<bool> {
    sample_step_keyframes(keyframes, period_ticks, ticks).flatten()
}

fn sample_step_keyframes<T: Copy>(
    keyframes: &[(i32, T)],
    period_ticks: Option<i32>,
    ticks: i64,
) -> Option<T> {
    let first = keyframes.first()?;
    let t = wrap_ticks(period_ticks, ticks);
    if t < i64::from(first.0) {
        return period_ticks
            .filter(|&p| p > 0)
            .and_then(|_| keyframes.last().map(|k| k.1));
    }
    let mut value = first.1;
    for &(kt, kv) in keyframes {
        if i64::from(kt) <= t {
            value = kv;
        } else {
            break;
        }
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_periodic_and_unbounded_tracks_with_modifiers() {
        let bool_kfs = [(1000, true), (13000, false)];
        assert!(sample_bool_keyframes(&bool_kfs, Some(24000), 1000));
        assert!(!sample_bool_keyframes(&bool_kfs, Some(24000), 15000));
        // Before first keyframe wraps to last keyframe when periodic.
        assert!(!sample_bool_keyframes(&bool_kfs, Some(24000), 500));
        assert!(!sample_bool_keyframes(&bool_kfs, None, 500));

        let float_kfs = [(0, 0.0f32), (1000, 1.0f32)];
        assert!((sample_float_keyframes(&float_kfs, Some(2000), false, 500) - 0.5).abs() < 1e-5);
        assert!((sample_float_keyframes(&float_kfs, Some(2000), false, 1500) - 0.5).abs() < 1e-5);
        assert_eq!(
            sample_float_keyframes(&float_kfs, Some(2000), true, 500),
            0.0
        );

        assert!(!BoolModifier::And.apply(true, false));
        assert!(BoolModifier::Or.apply(false, true));
        assert!((FloatModifier::Multiply.apply(10.0, 0.5) - 5.0).abs() < 1e-5);
        assert!((FloatModifier::Maximum.apply(0.2, 0.7) - 0.7).abs() < 1e-5);
    }

    #[test]
    fn parses_timeline_nbt_tracks() {
        let mut kf1 = NbtCompound::new();
        kf1.put_int("ticks", 0);
        kf1.put_float("value", 0.25);
        let mut kf2 = NbtCompound::new();
        kf2.put_int("ticks", 12000);
        kf2.put_float("value", 1.0);
        let mut sky_track = NbtCompound::new();
        sky_track.put_string("modifier", "override".into());
        sky_track.put_string("ease", "constant".into());
        sky_track.put_list(
            "keyframes",
            vec![NbtTag::Compound(kf1), NbtTag::Compound(kf2)],
        );
        let mut tracks = NbtCompound::new();
        tracks.put_compound("minecraft:gameplay/sky_light_level", sky_track);
        let mut root = NbtCompound::new();
        root.put_int("period_ticks", 24000);
        root.put_compound("tracks", tracks);

        let parsed = parse_timeline(&root);
        assert_eq!(parsed.period_ticks, Some(24000));
        assert!(matches!(
            parsed.tracks.get(&EnvironmentAttribute::GameplaySkyLightLevel),
            Some(ParsedTrack::Float { constant_ease: true, modifier: FloatModifier::Override, keyframes })
                if keyframes.len() == 2
        ));
    }
}
