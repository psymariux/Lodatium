//! Vanilla files datapacks build on, embedded so that a server runs without the repository.

use std::collections::HashMap;

use lodatium_macros::embed_dir;
use serde_json::Value;

/// Files of a folder by their path in it.
pub type Files = &'static [(&'static str, &'static [u8])];

/// The registries terrain is made of, which datapack entries refer to by id.
const WORLDGEN: [(&str, Files); 5] = [
    (
        "noise",
        embed_dir!("../../assets/datapack/data/minecraft/worldgen/noise"),
    ),
    (
        "density_function",
        embed_dir!("../../assets/datapack/data/minecraft/worldgen/density_function"),
    ),
    (
        "material_rule",
        embed_dir!("../../assets/datapack/data/minecraft/worldgen/material_rule"),
    ),
    (
        "material_condition",
        embed_dir!("../../assets/datapack/data/minecraft/worldgen/material_condition"),
    ),
    (
        "noise_settings",
        embed_dir!("../../assets/datapack/data/minecraft/worldgen/noise_settings"),
    ),
];

/// The vanilla jar's `data/minecraft/datapacks`.
const FEATURE_PACKS: Files = embed_dir!("../../assets/datapack/data/minecraft/datapacks");

/// The embedded vanilla worldgen registries, by folder name.
pub fn worldgen() -> impl Iterator<Item = (&'static str, HashMap<String, Value>)> {
    WORLDGEN.into_iter().map(|(registry, files)| {
        let entries = files.iter().filter_map(|(path, json)| {
            let id = format!("minecraft:{}", path.strip_suffix(".json")?);
            Some((id, serde_json::from_slice(json).ok()?))
        });
        (registry, entries.collect())
    })
}

/// Id and `pack.mcmeta` of every feature pack.
pub fn feature_packs() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    FEATURE_PACKS
        .iter()
        .filter_map(|&(path, content)| Some((path.strip_suffix("/pack.mcmeta")?, content)))
}

/// The files of a feature pack, by their path in it.
pub fn feature_pack_files(id: &str) -> impl Iterator<Item = (&'static str, &'static [u8])> {
    FEATURE_PACKS.iter().filter_map(move |&(path, content)| {
        let path = path.strip_prefix(id)?.strip_prefix('/')?;
        Some((path, content))
    })
}
