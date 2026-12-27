//! Dynamic biome suppliers for datapack `multi_noise`, `checkerboard`, and `fixed` biome
//! sources supporting both vanilla and custom runtime biome raw IDs (`u8`).

use std::collections::BTreeSet;

use lodatium_data::chunk::{Biome, quantize_coord};
use lodatium_data::tag::RegistryKey;
use rustc_hash::FxHashSet;
use serde_json::Value;
use tracing::warn;

use crate::generation::noise::router::multi_noise_sampler::MultiNoiseSampler;
use crate::world_info::{ClimateParameterValue, MultiNoiseBiomeEntry, MultiNoiseParameters};

/// Resolves any vanilla or runtime custom biome name (with or without `minecraft:`) to its
/// raw chunk `u8` biome ID.
#[must_use]
pub fn resolve_biome_id(raw_name: &str) -> Option<u8> {
    let trimmed = raw_name.trim();
    if let Some(clean) = trimmed.strip_prefix("minecraft:") {
        if let Some(b) = Biome::from_name(clean) {
            return Some(b.id);
        }
    } else if !trimmed.contains(':')
        && let Some(b) = Biome::from_name(trimmed)
    {
        return Some(b.id);
    }

    let full = if trimmed.contains(':') {
        trimmed.to_owned()
    } else {
        format!("minecraft:{trimmed}")
    };
    crate::biome::custom::id(&full)
}

/// Resolves any raw chunk `u8` biome ID back to its canonical namespaced identifier.
#[must_use]
pub fn resolve_biome_name(id: u8) -> String {
    if let Some(b) = Biome::from_id(id) {
        return format!("minecraft:{}", b.registry_id);
    }
    if let Some(name) = crate::biome::custom::name(id) {
        return name.into_string();
    }
    format!("minecraft:unknown_{id}")
}

/// Resolves a biome selector JSON value (single string, `#tag`, or array of strings/tags)
/// into concrete raw `u8` biome IDs.
#[must_use]
pub fn resolve_biome_selector_ids(val: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    match val {
        Value::String(s) => append_biome_or_tag(s, &mut out),
        Value::Array(arr) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    append_biome_or_tag(s, &mut out);
                }
            }
        }
        _ => {}
    }
    out
}

fn append_biome_or_tag(spec: &str, out: &mut Vec<u8>) {
    if let Some(tag_raw) = spec.strip_prefix('#') {
        let tag_key = if tag_raw.contains(':') {
            tag_raw.to_owned()
        } else {
            format!("minecraft:{tag_raw}")
        };
        if let Some(entries) = lodatium_data::tag_runtime::get_tag_values_resolved(
            RegistryKey::WorldgenBiome,
            &tag_key,
        ) {
            for entry in &entries {
                if let Some(id) = resolve_biome_id(entry)
                    && !out.contains(&id)
                {
                    out.push(id);
                }
            }
        }
    } else if let Some(id) = resolve_biome_id(spec)
        && !out.contains(&id)
    {
        out.push(id);
    }
}

#[repr(C, align(64))]
#[derive(Clone, Copy, Default, Debug)]
struct FlatDynamicNode {
    min: [i32; 7],
    max: [i32; 7],
    /// Negative means leaf (`!leaf_idx`), non-negative means start index of children.
    child_or_leaf: i32,
    len: u32,
}

impl FlatDynamicNode {
    #[inline]
    fn squared_distance(&self, p: &[i32; 7]) -> i64 {
        let d0 = i64::from((p[0] - self.max[0]).max(self.min[0] - p[0]).max(0));
        let d1 = i64::from((p[1] - self.max[1]).max(self.min[1] - p[1]).max(0));
        let d2 = i64::from((p[2] - self.max[2]).max(self.min[2] - p[2]).max(0));
        let d3 = i64::from((p[3] - self.max[3]).max(self.min[3] - p[3]).max(0));
        let d4 = i64::from((p[4] - self.max[4]).max(self.min[4] - p[4]).max(0));
        let d5 = i64::from((p[5] - self.max[5]).max(self.min[5] - p[5]).max(0));
        let d6 = i64::from((p[6] - self.max[6]).max(self.min[6] - p[6]).max(0));
        d0 * d0 + d1 * d1 + d2 * d2 + d3 * d3 + d4 * d4 + d5 * d5 + d6 * d6
    }
}

/// Fast 7D spatial R-tree matching vanilla `Climate.RTree` for arbitrary datapack `multi_noise`
/// biome parameter lists (including 4,000+ entry packs like Terralith).
#[derive(Clone, Debug)]
pub struct DynamicMultiNoiseBiomeSupplier {
    nodes: Box<[FlatDynamicNode]>,
    leaves: Box<[u8]>,
    root_len: usize,
    possible: FxHashSet<u16>,
}

#[derive(Clone, Copy)]
struct BuildEntry {
    min: [i32; 7],
    max: [i32; 7],
    biome_id: u8,
}

enum BuildTree {
    Leaf {
        min: [i32; 7],
        max: [i32; 7],
        biome_id: u8,
    },
    Branch {
        min: [i32; 7],
        max: [i32; 7],
        children: Vec<Self>,
    },
}

impl BuildTree {
    const fn bounds(&self) -> ([i32; 7], [i32; 7]) {
        match *self {
            Self::Leaf { min, max, .. } | Self::Branch { min, max, .. } => (min, max),
        }
    }
}

const BRANCH_FACTOR: usize = 6;

fn build_rtree(mut items: Vec<BuildTree>) -> Vec<BuildTree> {
    if items.len() <= BRANCH_FACTOR {
        return items;
    }

    // Choose axis with maximum bounding span (matching vanilla R-tree splitting heuristic).
    let mut global_min = [i32::MAX; 7];
    let mut global_max = [i32::MIN; 7];
    for item in &items {
        let (min, max) = item.bounds();
        for d in 0..7 {
            global_min[d] = global_min[d].min(min[d]);
            global_max[d] = global_max[d].max(max[d]);
        }
    }
    let mut split_axis = 0;
    let mut best_span: i64 = -1;
    for d in 0..7 {
        let span = i64::from(global_max[d]) - i64::from(global_min[d]);
        if span > best_span {
            best_span = span;
            split_axis = d;
        }
    }

    items.sort_unstable_by_key(|item| {
        let (min, max) = item.bounds();
        i64::from(min[split_axis]) + i64::from(max[split_axis])
    });

    let chunk_size = items.len().div_ceil(BRANCH_FACTOR);
    let mut groups = Vec::with_capacity(BRANCH_FACTOR);
    let mut drain = items.into_iter();
    loop {
        let group: Vec<BuildTree> = drain.by_ref().take(chunk_size).collect();
        if group.is_empty() {
            break;
        }
        let children = if group.len() <= BRANCH_FACTOR {
            group
        } else {
            build_rtree(group)
        };
        let mut min = [i32::MAX; 7];
        let mut max = [i32::MIN; 7];
        for child in &children {
            let (cmin, cmax) = child.bounds();
            for d in 0..7 {
                min[d] = min[d].min(cmin[d]);
                max[d] = max[d].max(cmax[d]);
            }
        }
        groups.push(BuildTree::Branch { min, max, children });
    }
    groups
}

fn flatten_tree(
    children: &[BuildTree],
    nodes: &mut Vec<FlatDynamicNode>,
    leaves: &mut Vec<u8>,
) -> usize {
    let start = nodes.len();
    nodes.resize(start + children.len(), FlatDynamicNode::default());
    for (i, child) in children.iter().enumerate() {
        match child {
            BuildTree::Leaf { min, max, biome_id } => {
                let leaf_idx = leaves.len();
                leaves.push(*biome_id);
                nodes[start + i] = FlatDynamicNode {
                    min: *min,
                    max: *max,
                    child_or_leaf: !(leaf_idx as i32),
                    len: 0,
                };
            }
            BuildTree::Branch {
                min,
                max,
                children: grand_children,
            } => {
                let child_start = flatten_tree(grand_children, nodes, leaves);
                nodes[start + i] = FlatDynamicNode {
                    min: *min,
                    max: *max,
                    child_or_leaf: child_start as i32,
                    len: grand_children.len() as u32,
                };
            }
        }
    }
    start
}

/// Java `Climate.Parameter.CODEC`, which refuses the whole list of a parameter out of bounds.
fn quantize_bounds(name: &str, val: &ClimateParameterValue) -> Result<(i32, i32), String> {
    let (min, max) = val.bounds();
    let (min, max) = (min as f32, max as f32);
    if !(-2.0..=2.0).contains(&min) || !(-2.0..=2.0).contains(&max) || min > max {
        return Err(format!("`{name}` cannot go from {min} to {max}"));
    }
    Ok((quantize_coord(min) as i32, quantize_coord(max) as i32))
}

fn params_to_bounds(params: &MultiNoiseParameters) -> Result<([i32; 7], [i32; 7]), String> {
    let t = quantize_bounds("temperature", &params.temperature)?;
    let h = quantize_bounds("humidity", &params.humidity)?;
    let c = quantize_bounds("continentalness", &params.continentalness)?;
    let e = quantize_bounds("erosion", &params.erosion)?;
    let d = quantize_bounds("depth", &params.depth)?;
    let w = quantize_bounds("weirdness", &params.weirdness)?;
    let offset = params.offset as f32;
    if !(0.0..=1.0).contains(&offset) {
        return Err(format!("`offset` cannot be {offset}"));
    }
    let o = quantize_coord(offset) as i32;
    // Order matches `TargetPoint::convert_to_list()`:
    // [temperature, humidity, continentalness, erosion, depth, weirdness, offset]
    Ok((
        [t.0, h.0, c.0, e.0, d.0, w.0, o],
        [t.1, h.1, c.1, e.1, d.1, w.1, o],
    ))
}

impl DynamicMultiNoiseBiomeSupplier {
    /// Builds an R-tree supplier from parsed `MultiNoiseBiomeEntry` records, or explains why
    /// the list cannot be used. Biomes that do not exist are left out.
    pub fn from_entries(entries: &[MultiNoiseBiomeEntry]) -> Result<Self, String> {
        let mut build_entries: Vec<BuildEntry> = Vec::with_capacity(entries.len());
        let mut possible = FxHashSet::default();
        let mut unknown = BTreeSet::new();
        for entry in entries {
            let (min, max) = params_to_bounds(&entry.parameters)
                .map_err(|error| format!("{} at `{}`", error, entry.biome))?;
            let Some(biome_id) = resolve_biome_id(&entry.biome) else {
                unknown.insert(entry.biome.as_str());
                continue;
            };
            possible.insert(u16::from(biome_id));
            build_entries.push(BuildEntry { min, max, biome_id });
        }
        if !unknown.is_empty() {
            let names: Vec<&str> = unknown.into_iter().collect();
            warn!("Leaving unknown biomes out of a list: {}", names.join(", "));
        }
        if build_entries.is_empty() {
            return Err("no known biome".to_owned());
        }

        let leaves_as_trees: Vec<BuildTree> = build_entries
            .into_iter()
            .map(|e| BuildTree::Leaf {
                min: e.min,
                max: e.max,
                biome_id: e.biome_id,
            })
            .collect();
        let root_children = build_rtree(leaves_as_trees);
        let mut nodes = Vec::with_capacity(root_children.len() * 2);
        let mut leaves = Vec::new();
        flatten_tree(&root_children, &mut nodes, &mut leaves);

        Ok(Self {
            nodes: nodes.into_boxed_slice(),
            leaves: leaves.into_boxed_slice(),
            root_len: root_children.len(),
            possible,
        })
    }

    /// Parses a JSON array of `{ "biome": ..., "parameters": ... }` entries into a supplier.
    pub fn from_json_entries(val: &Value) -> Result<Self, String> {
        let entries: Vec<MultiNoiseBiomeEntry> =
            serde_json::from_value(val.clone()).map_err(|error| error.to_string())?;
        Self::from_entries(&entries)
    }

    #[must_use]
    pub fn possible_biomes(&self) -> FxHashSet<u16> {
        self.possible.clone()
    }

    #[inline]
    #[must_use]
    pub fn biome_id(&self, x: i32, y: i32, z: i32, noise: &mut MultiNoiseSampler<'_>) -> u8 {
        let point = noise.sample(x, y, z);
        let p64 = point.convert_to_list();
        self.lookup_quantized(&p64)
    }

    #[inline]
    #[must_use]
    pub fn lookup_quantized(&self, p64: &[i64; 7]) -> u8 {
        let p: [i32; 7] = [
            p64[0].clamp(-1_000_000_000, 1_000_000_000) as i32,
            p64[1].clamp(-1_000_000_000, 1_000_000_000) as i32,
            p64[2].clamp(-1_000_000_000, 1_000_000_000) as i32,
            p64[3].clamp(-1_000_000_000, 1_000_000_000) as i32,
            p64[4].clamp(-1_000_000_000, 1_000_000_000) as i32,
            p64[5].clamp(-1_000_000_000, 1_000_000_000) as i32,
            p64[6].clamp(-1_000_000_000, 1_000_000_000) as i32,
        ];
        let mut best_dist = i64::MAX;
        let mut best_node = 0usize;
        self.search(0, self.root_len, &p, &mut best_dist, &mut best_node);
        let leaf_idx = (!self.nodes[best_node].child_or_leaf) as usize;
        self.leaves[leaf_idx]
    }

    fn search(
        &self,
        start: usize,
        len: usize,
        p: &[i32; 7],
        best_dist: &mut i64,
        best_node: &mut usize,
    ) {
        let children = &self.nodes[start..start + len];
        for (i, node) in children.iter().enumerate() {
            let dist = node.squared_distance(p);
            if dist >= *best_dist {
                continue;
            }
            if node.child_or_leaf < 0 {
                *best_dist = dist;
                *best_node = start + i;
                if dist == 0 {
                    return;
                }
            } else {
                self.search(
                    node.child_or_leaf as usize,
                    node.len as usize,
                    p,
                    best_dist,
                    best_node,
                );
                if *best_dist == 0 {
                    return;
                }
            }
        }
    }
}

/// Vanilla `CheckerboardColumnBiomeSource` supporting arbitrary vanilla and custom biome IDs.
#[derive(Clone, Debug)]
pub struct DynamicCheckerboardBiomeSupplier {
    biomes: Box<[u8]>,
    bit_shift: u32,
}

impl DynamicCheckerboardBiomeSupplier {
    #[must_use]
    pub fn from_json(biomes_val: &Value, scale: Option<i32>) -> Option<Self> {
        let biomes = resolve_biome_selector_ids(biomes_val);
        if biomes.is_empty() {
            return None;
        }
        // Vanilla: `bitShift = scale + 2` in quart/biome coords (`size` parameter 0..=62).
        let clamped_scale = scale.unwrap_or(2).clamp(0, 62) as u32;
        Some(Self {
            biomes: biomes.into_boxed_slice(),
            bit_shift: clamped_scale,
        })
    }

    #[must_use]
    pub fn possible_biomes(&self) -> FxHashSet<u16> {
        self.biomes.iter().map(|&b| u16::from(b)).collect()
    }

    #[inline]
    #[must_use]
    pub fn biome_id(&self, biome_x: i32, biome_z: i32) -> u8 {
        let shift = self.bit_shift.min(31);
        let idx = (biome_x >> shift)
            .wrapping_add(biome_z >> shift)
            .rem_euclid(self.biomes.len() as i32) as usize;
        self.biomes[idx]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_multi_noise_rtree_selects_closest_custom_biome() {
        crate::biome::custom::register(210, "custom:hot_wastes");
        crate::biome::custom::register(211, "custom:frozen_spire");

        let json = serde_json::json!([
            {
                "biome": "custom:hot_wastes",
                "parameters": {
                    "temperature": [0.5, 1.0],
                    "humidity": [-1.0, 1.0],
                    "continentalness": [-1.0, 1.0],
                    "erosion": [-1.0, 1.0],
                    "weirdness": [-1.0, 1.0],
                    "depth": 0.0,
                    "offset": 0.0
                }
            },
            {
                "biome": "custom:frozen_spire",
                "parameters": {
                    "temperature": [-1.0, -0.5],
                    "humidity": [-1.0, 1.0],
                    "continentalness": [-1.0, 1.0],
                    "erosion": [-1.0, 1.0],
                    "weirdness": [-1.0, 1.0],
                    "depth": 0.0,
                    "offset": 0.0
                }
            }
        ]);

        let supplier = DynamicMultiNoiseBiomeSupplier::from_json_entries(&json)
            .expect("build dynamic multi-noise supplier");
        let hot = supplier.lookup_quantized(&[8000, 0, 0, 0, 0, 0, 0]);
        let cold = supplier.lookup_quantized(&[-8000, 0, 0, 0, 0, 0, 0]);
        assert_eq!(hot, 210);
        assert_eq!(cold, 211);
        assert!(supplier.possible_biomes().contains(&210));
        assert!(supplier.possible_biomes().contains(&211));
    }

    #[test]
    fn climate_parameters_out_of_bounds_refuse_the_list() {
        let list = |temperature: serde_json::Value, offset: f64| {
            let json = serde_json::json!([{
                "biome": "minecraft:plains",
                "parameters": {
                    "temperature": temperature,
                    "humidity": 0.0, "continentalness": 0.0, "erosion": 0.0,
                    "weirdness": 0.0, "depth": 0.0, "offset": offset
                }
            }]);
            DynamicMultiNoiseBiomeSupplier::from_json_entries(&json).map(|_| ())
        };
        assert_eq!(list(serde_json::json!([-2.0, 2.0]), 1.0), Ok(()));
        for temperature in [
            serde_json::json!(2.1),
            serde_json::json!([-3.0, 0.0]),
            serde_json::json!([0.5, -0.5]),
        ] {
            assert!(list(temperature, 0.0).is_err_and(|error| error.contains("temperature")));
        }
        assert!(list(serde_json::json!(0.0), -0.1).is_err_and(|error| error.contains("offset")));
    }

    #[test]
    fn dynamic_checkerboard_alternates_custom_biomes() {
        crate::biome::custom::register(212, "custom:tile_a");
        crate::biome::custom::register(213, "custom:tile_b");
        let cb = DynamicCheckerboardBiomeSupplier::from_json(
            &serde_json::json!(["custom:tile_a", "custom:tile_b"]),
            Some(0),
        )
        .expect("build checkerboard");
        assert_eq!(cb.biome_id(0, 0), 212);
        assert_eq!(cb.biome_id(1, 0), 213);
        assert_eq!(cb.biome_id(1, 1), 212);
    }
}
