//! Pack layering, overlay root resolution, and `filter.block` suppression tracking.
//!
//! Mirrors vanilla `MultiPackResourceManager`:
//! - Each enabled pack contributes its base directory followed by any format-compatible overlays.
//! - A pack's `filter.block` rules suppress matching `(namespace, path)` resources from every
//!   lower-priority pack (including built-in `vanilla`), while leaving the filtering pack's own
//!   resources and higher-priority packs visible.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::pack_meta::{PackFilterPattern, PackFormatVersion, PackMetadata};

/// Active resource roots and filter patterns for a single enabled pack.
#[derive(Clone, Debug)]
pub struct PackLayer {
    pub id: String,
    pub name: String,
    pub base_root: PathBuf,
    /// Ordered resource roots: `[base_root, base_root/<overlay_1>, ...]`.
    /// Later roots override earlier ones within the same pack.
    pub roots: Vec<PathBuf>,
    pub filters: Vec<PackFilterPattern>,
}

impl PackLayer {
    #[must_use]
    pub fn from_metadata(
        id: String,
        name: String,
        base_root: PathBuf,
        meta: &PackMetadata,
        current_format: PackFormatVersion,
    ) -> Self {
        let mut roots = vec![base_root.clone()];
        for overlay_dir in meta.applicable_overlays(current_format) {
            let overlay_root = base_root.join(overlay_dir);
            if overlay_root.is_dir() {
                roots.push(overlay_root);
            }
        }
        Self {
            id,
            name,
            base_root,
            roots,
            filters: meta.filter.clone(),
        }
    }
}

/// Tracks whether built-in `vanilla` resources are disabled or suppressed by higher-priority
/// packs' `filter.block` rules.
#[derive(Clone, Debug, Default)]
pub struct VanillaResourceFilter {
    /// True when the `vanilla` pack is not in the enabled pack list.
    pub vanilla_disabled: bool,
    /// Filter patterns from packs loaded *after* `vanilla` in priority order.
    pub patterns_after_vanilla: Vec<PackFilterPattern>,
}

impl VanillaResourceFilter {
    #[must_use]
    pub fn is_suppressed(&self, namespace: &str, resource_path: &str) -> bool {
        if self.vanilla_disabled {
            return true;
        }
        self.patterns_after_vanilla
            .iter()
            .any(|pattern| pattern.matches(namespace, resource_path))
    }

    #[must_use]
    pub fn is_vanilla_entry_suppressed(&self, category_dir: &str, full_id: &str) -> bool {
        if self.vanilla_disabled {
            return true;
        }
        if self.patterns_after_vanilla.is_empty() {
            return false;
        }
        let (namespace, path) = split_resource_id(full_id);
        let rel_path = format!("{category_dir}/{path}.json");
        self.is_suppressed(namespace, &rel_path)
    }

    #[must_use]
    pub fn is_vanilla_tag_suppressed(&self, category: &str, full_tag_id: &str) -> bool {
        if self.vanilla_disabled {
            return true;
        }
        if self.patterns_after_vanilla.is_empty() {
            return false;
        }
        let (namespace, path) = split_resource_id(full_tag_id);
        let rel_path = format!("tags/{category}/{path}.json");
        self.is_suppressed(namespace, &rel_path)
    }
}

/// Splits `"namespace:path"` into `(namespace, path)`, defaulting namespace to `"minecraft"`.
#[must_use]
pub fn split_resource_id(id: &str) -> (&str, &str) {
    id.split_once(':').unwrap_or(("minecraft", id))
}

/// Normalizes an identifier to `"namespace:path"`, defaulting namespace to `"minecraft"`.
#[must_use]
pub fn normalize_resource_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// Removes entries from a `HashMap<String, V>` whose `(namespace, "<dir>/<path>.<ext>")` matches
/// any pattern in `filters`.
pub fn filter_map_entries<V, S: std::hash::BuildHasher>(
    map: &mut HashMap<String, V, S>,
    filters: &[PackFilterPattern],
    category_dir: &str,
    extension: &str,
) {
    if filters.is_empty() || map.is_empty() {
        return;
    }
    map.retain(|id, _| {
        let (ns, path) = split_resource_id(id);
        let rel = format!("{category_dir}/{path}.{extension}");
        !filters.iter().any(|p| p.matches(ns, &rel))
    });
}

/// Returns true if any filter in `filters` suppresses `(namespace, path)`.
#[must_use]
pub fn matches_any_filter(filters: &[PackFilterPattern], namespace: &str, path: &str) -> bool {
    filters.iter().any(|p| p.matches(namespace, path))
}

/// Returns all existing `data/` directories inside `pack_roots` in priority order.
#[must_use]
pub fn existing_data_dirs(pack_roots: &[PathBuf]) -> Vec<PathBuf> {
    pack_roots
        .iter()
        .map(|root| root.join("data"))
        .filter(|dir| dir.is_dir())
        .collect()
}

/// Resolves the highest-priority existing file at `relative_under_data` across a list of pack layers
/// (iterating packs in reverse, and within each pack overlays in reverse before base).
#[must_use]
pub fn find_highest_priority_file(
    layers: &[PackLayer],
    namespace: &str,
    relative_under_namespace: &str,
) -> Option<PathBuf> {
    let mut active_filters: Vec<&PackFilterPattern> = Vec::new();
    for layer in layers.iter().rev() {
        if active_filters
            .iter()
            .any(|p| p.matches(namespace, relative_under_namespace))
        {
            // Suppressed by a higher-priority pack's filter; lower packs are also suppressed.
            return None;
        }
        for root in layer.roots.iter().rev() {
            let candidate = root
                .join("data")
                .join(namespace)
                .join(relative_under_namespace);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        active_filters.extend(layer.filters.iter());
    }
    None
}

/// Helper to read a file inside a pack root safely.
#[must_use]
pub fn pack_data_dir(root: &Path) -> PathBuf {
    root.join("data")
}
