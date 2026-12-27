use std::collections::{BTreeMap, HashMap};
use std::fs::create_dir_all;
use std::path::PathBuf;
use std::slice;
use std::sync::{Arc, LazyLock};

use arc_swap::ArcSwap;
use lodatium_data::{ADVANCEMENT_TREE, Advancement};
use lodatium_util::identifier::Identifier;
use lodatium_world::chunk::io::write_file_atomically;
use tracing::{error, warn};
use uuid::Uuid;

use crate::data::datapack::DatapackSnapshot;
use crate::data::datapack::advancement_loader::{DynamicAdvancement, DynamicAdvancementDefinition};
use crate::data::datapack::pack_resources::VanillaResourceFilter;
use crate::entity::player::Player;
use crate::entity::player::advancement::predicate::CriterionConditions;
use crate::entity::player::advancement::{AdvancementDataError, PlayerAdvancement};

/// Pre-parsed vanilla advancement criterion conditions cached once for fast tree builds.
pub static VANILLA_CONDITIONS_CACHE: LazyLock<
    HashMap<(&'static Advancement, &'static str), Arc<CriterionConditions>>,
> = LazyLock::new(|| {
    let mut map = HashMap::new();
    for node in &ADVANCEMENT_TREE.nodes_vector {
        for crit in node.value.criteria_definitions {
            let parsed = Arc::new(CriterionConditions::from(crit.conditions));
            map.insert((node.value, crit.name), parsed);
        }
    }
    map
});

/// A node in [`DynamicAdvancementTree`].
#[derive(Clone)]
pub struct DynamicAdvancementNode {
    pub value: Arc<DynamicAdvancement>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

impl DynamicAdvancementNode {
    #[must_use]
    pub fn has_display(&self) -> bool {
        self.value.display.is_some()
    }
}

/// Unified runtime advancement tree merging vanilla advancements and enabled datapacks.
#[derive(Clone, Default)]
pub struct DynamicAdvancementTree {
    pub nodes: BTreeMap<Identifier, usize>,
    pub nodes_vector: Vec<DynamicAdvancementNode>,
    pub roots: Vec<usize>,
}

static VANILLA_DYNAMIC_TREE: LazyLock<Arc<DynamicAdvancementTree>> = LazyLock::new(|| {
    Arc::new(DynamicAdvancementTree::from_datapacks(
        &HashMap::new(),
        false,
        &VanillaResourceFilter::default(),
    ))
});

impl DynamicAdvancementTree {
    /// Returns the default vanilla-only runtime advancement tree (cached).
    #[must_use]
    pub fn vanilla() -> Arc<Self> {
        Arc::clone(&VANILLA_DYNAMIC_TREE)
    }

    /// Builds a unified advancement tree from vanilla advancements (when enabled and not
    /// filtered) merged with datapack advancement definitions.
    #[must_use]
    pub fn from_datapacks(
        datapack_advancements: &HashMap<String, DynamicAdvancementDefinition>,
        vanilla_disabled: bool,
        vanilla_filter: &VanillaResourceFilter,
    ) -> Self {
        let mut by_id: BTreeMap<Identifier, Arc<DynamicAdvancement>> = BTreeMap::new();

        if !vanilla_disabled {
            for node in &ADVANCEMENT_TREE.nodes_vector {
                let full_id = node.value.id.to_string();
                if vanilla_filter.is_vanilla_entry_suppressed("advancement", &full_id) {
                    continue;
                }
                let dynamic =
                    DynamicAdvancement::from_static(node.value, &VANILLA_CONDITIONS_CACHE);
                by_id.insert(dynamic.id.clone(), Arc::new(dynamic));
            }
        }

        // Datapack advancements override vanilla by identical Identifier or add new ones.
        for def in datapack_advancements.values() {
            by_id.insert(def.advancement.id.clone(), Arc::clone(&def.advancement));
        }

        // Vanilla-style multi-pass insertion so parents are always inserted before children
        // and cycles / dangling parent references are rejected safely.
        let mut nodes: BTreeMap<Identifier, usize> = BTreeMap::new();
        let mut nodes_vector: Vec<DynamicAdvancementNode> = Vec::with_capacity(by_id.len());
        let mut roots: Vec<usize> = Vec::new();
        let mut pending: Vec<Arc<DynamicAdvancement>> = by_id.into_values().collect();

        loop {
            let mut made_progress = false;
            let mut still_pending = Vec::new();
            for adv in pending {
                match &adv.parent {
                    None => {
                        let idx = nodes_vector.len();
                        nodes.insert(adv.id.clone(), idx);
                        nodes_vector.push(DynamicAdvancementNode {
                            value: adv,
                            parent: None,
                            children: Vec::new(),
                        });
                        roots.push(idx);
                        made_progress = true;
                    }
                    Some(parent_id) => {
                        if let Some(&parent_idx) = nodes.get(parent_id) {
                            let idx = nodes_vector.len();
                            nodes.insert(adv.id.clone(), idx);
                            nodes_vector.push(DynamicAdvancementNode {
                                value: adv,
                                parent: Some(parent_idx),
                                children: Vec::new(),
                            });
                            nodes_vector[parent_idx].children.push(idx);
                            made_progress = true;
                        } else {
                            still_pending.push(adv);
                        }
                    }
                }
            }
            if still_pending.is_empty() {
                break;
            }
            if !made_progress {
                for orphan in still_pending {
                    warn!(
                        "Dropping advancement '{}' with unresolved/cyclic parent '{:?}'",
                        orphan.id, orphan.parent
                    );
                }
                break;
            }
            pending = still_pending;
        }

        let mut tree = Self {
            nodes,
            nodes_vector,
            roots,
        };
        tree.layout_custom_roots();
        tree
    }

    /// Computes simple non-overlapping `(x, y)` coordinates for any root subtree containing
    /// datapack advancements (preserving exact vanilla coordinates for unmodified trees).
    fn layout_custom_roots(&mut self) {
        let roots = self.roots.clone();
        for root_idx in roots {
            if self.subtree_has_custom(root_idx) {
                let mut next_y = 0.0f32;
                self.assign_positions(root_idx, 0.0, &mut next_y);
            }
        }
    }

    fn subtree_has_custom(&self, idx: usize) -> bool {
        let node = &self.nodes_vector[idx];
        if node.value.is_custom {
            return true;
        }
        node.children
            .iter()
            .any(|&child| self.subtree_has_custom(child))
    }

    fn assign_positions(&mut self, idx: usize, depth_x: f32, next_y: &mut f32) -> f32 {
        let children = self.nodes_vector[idx].children.clone();
        let y = if children.is_empty() {
            let assigned = *next_y;
            *next_y += 1.0;
            assigned
        } else {
            let mut first_y = 0.0f32;
            let mut last_y = 0.0f32;
            for (i, child) in children.into_iter().enumerate() {
                let child_y = self.assign_positions(child, depth_x + 1.0, next_y);
                if i == 0 {
                    first_y = child_y;
                }
                last_y = child_y;
            }
            f32::midpoint(first_y, last_y)
        };

        if let Some(ref mut display) = Arc::make_mut(&mut self.nodes_vector[idx].value).display {
            display.x = depth_x;
            display.y = y;
        }
        y
    }

    #[must_use]
    pub fn get_idx(&self, id: &Identifier) -> Option<usize> {
        self.nodes.get(id).copied()
    }

    #[must_use]
    pub fn get_node_from_id(&self, id: &Identifier) -> Option<&DynamicAdvancementNode> {
        self.nodes
            .get(id)
            .and_then(|&idx| self.nodes_vector.get(idx))
    }

    #[must_use]
    pub fn get_node_from_idx(&self, idx: usize) -> Option<&DynamicAdvancementNode> {
        self.nodes_vector.get(idx)
    }

    #[must_use]
    pub fn get(&self, id: &Identifier) -> Option<&Arc<DynamicAdvancement>> {
        self.get_node_from_id(id).map(|n| &n.value)
    }

    #[must_use]
    pub fn get_by_str(&self, raw: &str) -> Option<&Arc<DynamicAdvancement>> {
        let id = Identifier::parse(raw).ok()?;
        self.get(&id)
    }

    #[must_use]
    pub fn root_idx_of(&self, mut idx: usize) -> usize {
        while let Some(parent) = self.nodes_vector[idx].parent {
            idx = parent;
        }
        idx
    }

    #[must_use]
    pub fn root_id_of(&self, id: &Identifier) -> Option<Identifier> {
        let idx = self.get_idx(id)?;
        let root_idx = self.root_idx_of(idx);
        Some(self.nodes_vector[root_idx].value.id.clone())
    }

    #[must_use]
    pub fn all_ids(&self) -> Vec<Identifier> {
        self.nodes.keys().cloned().collect()
    }

    #[must_use]
    pub fn all_advancements(&self) -> Vec<Arc<DynamicAdvancement>> {
        self.nodes_vector
            .iter()
            .map(|n| Arc::clone(&n.value))
            .collect()
    }

    #[must_use]
    pub fn collect_related(
        &self,
        target: &Arc<DynamicAdvancement>,
        include_parents: bool,
        include_children: bool,
    ) -> Vec<Arc<DynamicAdvancement>> {
        let Some(target_idx) = self.get_idx(&target.id) else {
            return vec![Arc::clone(target)];
        };
        let mut out = Vec::new();
        if include_parents {
            let mut parent = self.nodes_vector[target_idx].parent;
            while let Some(parent_idx) = parent {
                let current = &self.nodes_vector[parent_idx];
                out.push(Arc::clone(&current.value));
                parent = current.parent;
            }
        }
        out.push(Arc::clone(&self.nodes_vector[target_idx].value));
        if include_children {
            self.collect_descendants(target_idx, &mut out);
        }
        out
    }

    fn collect_descendants(&self, idx: usize, out: &mut Vec<Arc<DynamicAdvancement>>) {
        for &child in &self.nodes_vector[idx].children {
            out.push(Arc::clone(&self.nodes_vector[child].value));
            self.collect_descendants(child, out);
        }
    }
}

/// Replaces an advancement file without leaving a half-written one after a crash.
pub(crate) async fn write_advancements(
    path: PathBuf,
    json: impl AsRef<[u8]> + Send + 'static,
) -> Result<(), AdvancementDataError> {
    tokio::task::spawn_blocking(move || write_file_atomically(&path, json.as_ref(), false))
        .await
        .map_err(std::io::Error::other)
        .flatten()
        .map_err(AdvancementDataError::Io)
}

/// Manages player advancements, including data creation, datapack tree sync, and saving.
pub struct AdvancementManager {
    pub advancement_path: PathBuf,
    pub enabled: bool,
    pub save_enabled: bool,
    tree: ArcSwap<DynamicAdvancementTree>,
}

impl AdvancementManager {
    /// Creates a new instance of `AdvancementManager` using the player data path.
    pub fn new(player_data_path: impl Into<PathBuf>, enabled: bool, save_enabled: bool) -> Self {
        let path = player_data_path.into().join("advancements");
        if !path.exists()
            && let Err(e) = create_dir_all(&path)
        {
            error!(
                "Failed to create player data directory at {}: {e}",
                path.display()
            );
        }
        Self {
            advancement_path: path,
            enabled,
            save_enabled: enabled && save_enabled,
            tree: ArcSwap::new(DynamicAdvancementTree::vanilla()),
        }
    }

    /// Returns the currently active advancement tree snapshot (vanilla + datapacks).
    #[must_use]
    pub fn tree(&self) -> Arc<DynamicAdvancementTree> {
        self.tree.load_full()
    }

    /// Rebuilds and atomically swaps the active advancement tree from a committed
    /// [`DatapackSnapshot`].
    pub fn sync_from_datapacks(&self, snapshot: &DatapackSnapshot) {
        let built = DynamicAdvancementTree::from_datapacks(
            &snapshot.advancements,
            snapshot.vanilla_filter.vanilla_disabled,
            &snapshot.vanilla_filter,
        );
        self.tree.store(Arc::new(built));
    }

    /// Retrieves a single advancement by identifier from the active tree.
    #[must_use]
    pub fn get_advancement(&self, id: &Identifier) -> Option<Arc<DynamicAdvancement>> {
        self.tree.load().get(id).cloned()
    }

    /// Retrieves a single advancement by string key (with or without `minecraft:` prefix).
    #[must_use]
    pub fn get_advancement_by_str(&self, id: &str) -> Option<Arc<DynamicAdvancement>> {
        self.tree.load().get_by_str(id).cloned()
    }

    /// Retrieves the list of all available advancements in the active tree.
    #[must_use]
    #[inline]
    pub fn get_advancements(&self) -> Vec<Identifier> {
        self.tree.load().all_ids()
    }

    /// Creates and returns a new instance of `PlayerAdvancement` with the configured path.
    #[inline]
    #[must_use]
    pub fn new_player_advancement(self: Arc<Self>, owner: Uuid) -> PlayerAdvancement {
        PlayerAdvancement::new(self, owner)
    }

    /// Saves the advancements of all provided players.
    pub async fn save_all_players(
        &self,
        players: &[Arc<Player>],
    ) -> Result<(), AdvancementDataError> {
        if !self.save_enabled {
            return Ok(());
        }
        let mut to_write = Vec::with_capacity(players.len());
        for player in players
            .iter()
            .filter(|player| player.client.can_save_player_data())
        {
            let guard = player
                .advancements
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(json) = guard.serialize_for_save()? {
                to_write.push((guard.path.clone(), json));
            }
        }
        if to_write.is_empty() {
            return Ok(());
        }

        if let Err(e) = tokio::fs::create_dir_all(&self.advancement_path).await {
            error!("Failed to create player advancement directory : {e}");
            return Err(AdvancementDataError::Io(e));
        }
        for (path, json) in to_write {
            write_advancements(path, json).await?;
        }
        Ok(())
    }

    /// Saves the advancements of a specific player.
    pub async fn save_player(&self, player: &Arc<Player>) -> Result<(), AdvancementDataError> {
        self.save_all_players(slice::from_ref(player)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn advancement_manager_new() {
        let path = PathBuf::from("test_data");
        let manager = AdvancementManager::new(path, true, true);
        assert_eq!(
            manager.advancement_path,
            PathBuf::from("test_data/advancements")
        );
    }

    #[test]
    fn get_advancement_path() {
        let path = PathBuf::from("world/playerdata");
        let manager = AdvancementManager::new(path, true, true);
        let advancement_path = manager.advancement_path;
        assert!(advancement_path.ends_with("advancements"));
    }
}
