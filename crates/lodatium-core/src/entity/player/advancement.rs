mod disk;
pub mod predicate;
pub mod trigger;
mod visibility_evaluator;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::read;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use indexmap::IndexMap;
use lodatium_data::advancement_data::{AdvancementProgressData, AdvancementRequirement, Criteria};
use lodatium_data::translation;
use lodatium_protocol::bedrock::server::text::SText;
use lodatium_protocol::java::client::play::{
    CRecipeBookAddFiltered, CSelectAdvancementsTab, CSystemChatMessage, CUpdateAdvancements,
    NetworkAdvancement,
};
use lodatium_util::identifier::Identifier;
use lodatium_util::math::vector2::Vector2;
use lodatium_util::text::TextComponent;
use lodatium_util::translation::Locale;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tracing::error;
use uuid::Uuid;

use crate::command::CommandSender;
use crate::data::advancement_data::{
    AdvancementManager, DynamicAdvancementTree, write_advancements,
};
use crate::data::datapack::advancement_loader::{DynamicAdvancement, DynamicAdvancementReward};
use crate::entity::EntityBase;
use crate::entity::player::Player;
use crate::world::loot::LootContextParameters;

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub struct CriterionProgress(pub Option<SystemTime>);

impl CriterionProgress {
    pub fn grant(&mut self) {
        self.0 = Some(SystemTime::now());
    }

    pub const fn revoke(&mut self) {
        self.0 = None;
    }

    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.0.is_some()
    }
}

/// Represents the progress of a given advancement for a player.
#[derive(Debug, Clone, Default)]
pub struct AdvancementProgress {
    /// Progress of each criterion (timestamp when achieved, or `None`).
    pub criteria: HashMap<Arc<str>, CriterionProgress>,
    /// The requirements needed for the advancement to be marked complete.
    pub requirements: AdvancementRequirement,
}

impl AdvancementProgress {
    /// Returns `true` if the advancement is done.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.requirements.test(|s| self.is_criterion_done(s))
    }

    /// Check if a criterion is marked as complete.
    #[must_use]
    pub fn is_criterion_done(&self, criterion: &str) -> bool {
        self.criteria
            .get(criterion)
            .is_some_and(CriterionProgress::is_done)
    }

    /// Returns `true` if the advancement has any progress.
    #[must_use]
    pub fn has_progress(&self) -> bool {
        self.criteria.values().any(CriterionProgress::is_done)
    }

    pub fn grant_progress(&mut self, name: &str) -> bool {
        if let Some(value) = self.criteria.get_mut(name)
            && !value.is_done()
        {
            value.grant();
            true
        } else {
            false
        }
    }

    pub fn revoke_progress(&mut self, name: &str) -> bool {
        if let Some(value) = self.criteria.get_mut(name)
            && value.is_done()
        {
            value.revoke();
            true
        } else {
            false
        }
    }

    pub fn update(&mut self, requirements: AdvancementRequirement) {
        let names = requirements.names();
        self.criteria.retain(|key, _criterion| names.contains(key));
        for name in names {
            self.criteria.entry(name).or_default();
        }
        self.requirements = requirements;
    }

    #[inline]
    pub fn get_remaining_criteria(&self) -> impl Iterator<Item = Arc<str>> {
        self.criteria
            .iter()
            .filter(|&(_id, criterion)| !criterion.is_done())
            .map(|(id, _criterion)| id.clone())
    }

    #[inline]
    pub fn get_completed_criteria(&self) -> impl Iterator<Item = Arc<str>> {
        self.criteria
            .iter()
            .filter(|&(_id, criterion)| criterion.is_done())
            .map(|(id, _criterion)| id.clone())
    }
}

impl Serialize for AdvancementProgress {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let map: HashMap<&Arc<str>, &CriterionProgress> = self
            .criteria
            .iter()
            .filter(|(_key, criteria)| criteria.is_done())
            .collect();
        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for AdvancementProgress {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let criteria = HashMap::<Arc<str>, CriterionProgress>::deserialize(deserializer)?;
        Ok(Self {
            criteria,
            requirements: AdvancementRequirement::default(),
        })
    }
}

#[derive(Clone, Default)]
pub struct AdvancementProgressMap {
    pub map: IndexMap<Identifier, AdvancementProgress>,
}

impl AdvancementProgressMap {
    /// Gets a mutable reference to the current progress for a given advancement, creating it
    /// from the advancement's requirements if missing.
    pub fn get_mut_or_start_progress(
        &mut self,
        advancement: &DynamicAdvancement,
    ) -> &mut AdvancementProgress {
        self.map.entry(advancement.id.clone()).or_insert_with(|| {
            let mut progress = AdvancementProgress::default();
            progress.update(advancement.requirements.clone());
            progress
        })
    }

    #[must_use]
    #[inline]
    pub fn get(&self, id: &Identifier) -> Option<&AdvancementProgress> {
        self.map.get(id)
    }

    #[inline]
    pub fn clear(&mut self) {
        self.map.clear();
    }

    #[inline]
    pub fn insert(&mut self, id: Identifier, progress: AdvancementProgress) {
        self.map.insert(id, progress);
    }

    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[must_use]
    #[inline]
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// An active listener for an incomplete advancement criterion.
#[derive(Clone)]
pub struct ActiveCriterionListener {
    pub advancement_id: Identifier,
    pub criterion: Arc<str>,
    pub conditions: Arc<predicate::CriterionConditions>,
}

impl std::fmt::Debug for ActiveCriterionListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveCriterionListener")
            .field("advancement_id", &self.advancement_id)
            .field("criterion", &self.criterion)
            .field("conditions", &self.conditions)
            .finish()
    }
}

/// Manages a player's collection of advancements across both vanilla and datapack trees.
pub struct PlayerAdvancement {
    pub progress: AdvancementProgressMap,
    pub is_first_packet: bool,
    pub roots_to_update: HashSet<Identifier>,
    pub visible: HashSet<Identifier>,
    pub progress_changed: HashSet<Identifier>,
    pub manager: Arc<AdvancementManager>,
    pub path: PathBuf,
    load_failed: bool,
    unloaded_progress: BTreeMap<Identifier, disk::Progress>,
    pub last_selected_tab: Option<Identifier>,
    /// A weak reference to the player who owns these advancements.
    pub player: Weak<Player>,
    /// Active criteria listeners keyed by trigger identifier (e.g. `minecraft:inventory_changed`).
    pub active_listeners: HashMap<Arc<str>, Vec<ActiveCriterionListener>>,
}

/// The state changes produced by awarding an advancement criterion.
///
/// Completion side effects are deliberately deferred until after the caller releases the
/// player's advancement lock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[must_use]
pub struct AdvancementAward {
    awarded: bool,
    completed: bool,
}

impl AdvancementAward {
    #[must_use]
    pub const fn awarded(self) -> bool {
        self.awarded
    }

    #[must_use]
    pub const fn completed(self) -> bool {
        self.completed
    }

    pub const fn combine(self, other: Self) -> Self {
        Self {
            awarded: self.awarded || other.awarded,
            completed: self.completed || other.completed,
        }
    }
}

/// Errors that can occur when saving or loading advancement data.
#[derive(Debug, thiserror::Error)]
pub enum AdvancementDataError {
    #[error("IO error: {0}")]
    Io(std::io::Error),
    #[error("JSON error: {0}")]
    Json(serde_json::Error),
    #[error("Unsupported advancement data version: {0}")]
    Version(i32),
}

impl PlayerAdvancement {
    /// Creates a new instance of `PlayerAdvancement`.
    #[must_use]
    pub fn new(manager: Arc<AdvancementManager>, uuid: Uuid) -> Self {
        let mut pa = Self {
            progress: AdvancementProgressMap::default(),
            path: manager.advancement_path.join(format!("{uuid}.json")),
            load_failed: false,
            unloaded_progress: BTreeMap::new(),
            manager,
            player: Weak::new(),
            is_first_packet: true,
            roots_to_update: HashSet::default(),
            visible: HashSet::default(),
            progress_changed: HashSet::default(),
            last_selected_tab: None,
            active_listeners: HashMap::default(),
        };
        pa.register_all_listeners();
        pa
    }

    /// Associates the `PlayerAdvancement` data with the given player.
    pub fn set_player(&mut self, player: &Arc<Player>) {
        self.player = Arc::downgrade(player);
    }

    /// Registers active listeners for all incomplete criteria across all active advancements.
    pub fn register_all_listeners(&mut self) {
        self.active_listeners.clear();
        if !self.manager.enabled {
            return;
        }
        let tree = self.manager.tree();
        for node in &tree.nodes_vector {
            self.register_listeners(&node.value);
        }
    }

    /// Registers listeners for any incomplete criteria of the given advancement.
    pub fn register_listeners(&mut self, advancement: &DynamicAdvancement) {
        if !self.manager.enabled {
            return;
        }
        if let Some(progress) = self.progress.map.get(&advancement.id) {
            if !progress.is_done() {
                for criterion_def in &advancement.criteria_definitions {
                    if !progress.is_criterion_done(&criterion_def.name) {
                        self.active_listeners
                            .entry(criterion_def.trigger.clone())
                            .or_default()
                            .push(ActiveCriterionListener {
                                advancement_id: advancement.id.clone(),
                                criterion: criterion_def.name.clone(),
                                conditions: criterion_def.conditions.clone(),
                            });
                    }
                }
            }
        } else {
            for criterion_def in &advancement.criteria_definitions {
                self.active_listeners
                    .entry(criterion_def.trigger.clone())
                    .or_default()
                    .push(ActiveCriterionListener {
                        advancement_id: advancement.id.clone(),
                        criterion: criterion_def.name.clone(),
                        conditions: criterion_def.conditions.clone(),
                    });
            }
        }
    }

    /// Unregisters listeners for completed criteria or for a completed advancement.
    pub fn unregister_listeners(&mut self, advancement: &DynamicAdvancement) {
        let Some(progress) = self.progress.map.get(&advancement.id) else {
            return;
        };
        let adv_done = progress.is_done();
        for criterion_def in &advancement.criteria_definitions {
            if (adv_done || progress.is_criterion_done(&criterion_def.name))
                && let Some(listeners) = self.active_listeners.get_mut(&criterion_def.trigger)
            {
                listeners.retain(|l| {
                    !(l.advancement_id == advancement.id && l.criterion == criterion_def.name)
                });
            }
        }
    }

    /// Unregisters a single criterion listener for the given advancement.
    pub fn unregister_criterion_listener(
        &mut self,
        advancement: &DynamicAdvancement,
        criterion: &str,
    ) {
        if let Some(criterion_def) = advancement.get_criterion(criterion) {
            if let Some(listeners) = self.active_listeners.get_mut(&criterion_def.trigger) {
                listeners.retain(|l| {
                    !(l.advancement_id == advancement.id && l.criterion.as_ref() == criterion)
                });
            }
        } else {
            for listeners in self.active_listeners.values_mut() {
                listeners.retain(|l| {
                    !(l.advancement_id == advancement.id && l.criterion.as_ref() == criterion)
                });
            }
        }
    }

    /// Returns whether advancement saving is enabled for this player.
    #[must_use]
    #[inline]
    pub fn is_save_enabled(&self) -> bool {
        self.manager.save_enabled
    }

    /// Reloads the player's advancements from disk against the current tree.
    pub fn reload(&mut self) -> Result<(), AdvancementDataError> {
        self.active_listeners.clear();
        self.progress.clear();
        self.visible.clear();
        self.roots_to_update.clear();
        self.progress_changed.clear();
        self.is_first_packet = true;
        self.last_selected_tab = None;
        self.load()
    }

    /// Reconciles live player progress against a newly reloaded [`DynamicAdvancementTree`]
    /// and pushes a reset sync packet to the client without showing completion toasts.
    pub fn sync_after_datapack_reload(&mut self, player: &Player) {
        let tree = self.manager.tree();

        // Snapshot all current active progress + previously unloaded progress together.
        let mut combined = std::mem::take(&mut self.unloaded_progress);
        for (id, progress) in std::mem::take(&mut self.progress.map) {
            if !progress.has_progress() && !combined.contains_key(&id) {
                continue;
            }
            let is_done = progress.is_done();
            let entry = combined.entry(id).or_default();
            entry.criteria.extend(
                progress
                    .criteria
                    .into_iter()
                    .filter_map(|(name, crit)| crit.0.map(|date| (name, disk::Date(date)))),
            );
            entry.done = is_done;
        }

        // Re-bind progress to the new tree, preserving entries for unloaded/removed packs.
        for (id, mut record) in combined {
            if let Some(adv) = tree.get(&id) {
                let mut progress = AdvancementProgress::default();
                progress.update(adv.requirements.clone());
                record.criteria.retain(|name, date| {
                    if let Some(criterion) = progress.criteria.get_mut(name) {
                        criterion.0 = Some(date.0);
                        false
                    } else {
                        true
                    }
                });
                if !record.criteria.is_empty() {
                    self.unloaded_progress.insert(id.clone(), record);
                }
                self.progress.insert(id.clone(), progress);
                self.progress_changed.insert(id);
            } else {
                self.unloaded_progress.insert(id, record);
            }
        }

        self.visible.clear();
        self.roots_to_update.clear();
        for &root_idx in &tree.roots {
            self.roots_to_update
                .insert(tree.nodes_vector[root_idx].value.id.clone());
        }
        if let Some(ref tab) = self.last_selected_tab
            && tree.get(tab).is_none()
        {
            self.last_selected_tab = None;
        }
        self.is_first_packet = true;
        self.register_all_listeners();
        self.flush_dirty(player, false);
    }

    pub(crate) fn serialize_for_save(&self) -> Result<Option<String>, AdvancementDataError> {
        if !self.is_save_enabled() || self.load_failed {
            return Ok(None);
        }
        let mut records = self.unloaded_progress.clone();
        for (id, progress) in &self.progress.map {
            if !progress.has_progress() && !records.contains_key(id) {
                continue;
            }
            let entry = records.entry(id.clone()).or_default();
            entry
                .criteria
                .extend(progress.criteria.iter().filter_map(|(name, criterion)| {
                    criterion.0.map(|date| (name.clone(), disk::Date(date)))
                }));
            entry.done = progress.is_done();
        }
        disk::encode(records).map(Some)
    }

    /// Saves the player's advancement progress to disk as JSON.
    pub async fn save(&self) -> Result<(), AdvancementDataError> {
        let Some(json) = self.serialize_for_save()? else {
            return Ok(());
        };
        let Some(parent) = self.path.parent() else {
            return Ok(());
        };
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            error!("Failed to create player advancement directory : {e}");
            return Err(AdvancementDataError::Io(e));
        }
        write_advancements(self.path.clone(), json).await
    }

    /// Loads the player's advancement progress from disk.
    pub fn load(&mut self) -> Result<(), AdvancementDataError> {
        if !self.is_save_enabled() {
            self.register_all_listeners();
            return Ok(());
        }

        // Don't replace data we couldn't read or understand.
        self.load_failed = true;
        let json = match read(&self.path) {
            Ok(json) => json,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.load_failed = false;
                self.unloaded_progress.clear();
                self.register_all_listeners();
                return Ok(());
            }
            Err(error) => return Err(AdvancementDataError::Io(error)),
        };

        let loaded_data = disk::decode(&json)?;
        self.load_failed = false;

        let tree = self.manager.tree();
        self.progress.clear();
        self.unloaded_progress.clear();
        for (id, mut record) in loaded_data {
            if let Some(advancement) = tree.get(&id) {
                let mut progress = AdvancementProgress::default();
                progress.update(advancement.requirements.clone());
                record.criteria.retain(|name, date| {
                    if let Some(criterion) = progress.criteria.get_mut(name) {
                        criterion.0 = Some(date.0);
                        false
                    } else {
                        true
                    }
                });
                if !record.criteria.is_empty() {
                    self.unloaded_progress.insert(id.clone(), record);
                }
                self.progress.insert(id.clone(), progress);
                self.progress_changed.insert(id.clone());
                self.mark_for_visibility_update_in(&tree, &id);
            } else {
                self.unloaded_progress.insert(id, record);
            }
        }
        self.register_all_listeners();
        Ok(())
    }

    fn mark_for_visibility_update(&mut self, id: &Identifier) {
        let tree = self.manager.tree();
        self.mark_for_visibility_update_in(&tree, id);
    }

    fn mark_for_visibility_update_in(&mut self, tree: &DynamicAdvancementTree, id: &Identifier) {
        if let Some(root_id) = tree.root_id_of(id) {
            self.roots_to_update.insert(root_id);
        }
    }

    fn update_tree_visibility(
        &mut self,
        tree: &DynamicAdvancementTree,
        root_idx: usize,
        added: &mut Vec<NetworkAdvancement>,
        removed: &mut Vec<Identifier>,
    ) {
        visibility_evaluator::evaluate_visibility(
            tree,
            root_idx,
            self,
            &mut |player_advancement, node| {
                player_advancement
                    .progress
                    .get_mut_or_start_progress(&node.value)
                    .is_done()
            },
            &mut move |player_advancement, node, should_be_visible| {
                let id = &node.value.id;
                if should_be_visible {
                    if player_advancement.visible.insert(id.clone()) {
                        added.push(node.value.to_network_advancement());
                        if player_advancement.progress.map.contains_key(id) {
                            player_advancement.progress_changed.insert(id.clone());
                        }
                    }
                } else if player_advancement.visible.remove(id) {
                    removed.push(id.clone());
                }
            },
        );
    }

    /// Flushes any pending advancement state down to the client.
    pub fn flush_dirty(&mut self, player: &Player, show_advancement: bool) {
        if !self.manager.enabled {
            return;
        }
        if self.is_first_packet
            || !self.roots_to_update.is_empty()
            || !self.progress_changed.is_empty()
        {
            let tree = self.manager.tree();
            let mut progress: HashMap<Identifier, &AdvancementProgress> = HashMap::new();
            let mut added: Vec<NetworkAdvancement> = Vec::new();
            let mut removed: Vec<Identifier> = Vec::new();
            let roots: Vec<Identifier> = self.roots_to_update.drain().collect();
            for root_id in roots {
                if let Some(root_idx) = tree.get_idx(&root_id) {
                    self.update_tree_visibility(&tree, root_idx, &mut added, &mut removed);
                }
            }
            let changed: Vec<Identifier> = self.progress_changed.drain().collect();
            for id in changed {
                if self.visible.contains(&id)
                    && let Some(prog) = self.progress.map.get(&id)
                {
                    progress.insert(id, prog);
                }
            }
            if self.is_first_packet
                || !progress.is_empty()
                || !added.is_empty()
                || !removed.is_empty()
            {
                let parsed_progress: Vec<AdvancementProgressData> = progress
                    .into_iter()
                    .map(|(key, val)| AdvancementProgressData {
                        id: key,
                        progress: val
                            .criteria
                            .iter()
                            .map(|(key, val)| Criteria {
                                criterion_id: key.clone(),
                                achieve_date: val.0.map(|time| {
                                    time.duration_since(UNIX_EPOCH)
                                        .map_or(0, |d| d.as_millis() as i64)
                                }),
                            })
                            .collect(),
                    })
                    .collect();
                player.try_send_client_packet(&CUpdateAdvancements::new(
                    self.is_first_packet,
                    added,
                    parsed_progress,
                    removed,
                    show_advancement,
                ));
            }
        }
        self.is_first_packet = false;
    }

    /// Grants all rewards (experience, recipes, loot tables, and function) associated with
    /// completing an advancement.
    pub fn grant_reward(player: &Arc<Player>, reward: &DynamicAdvancementReward) {
        if reward.experience != 0 {
            player.add_experience_points(reward.experience);
        }

        let world = player.world();
        let server = world.server.upgrade();

        // Unlock recipes via recipe book packet + trigger `recipe_unlocked`.
        if !reward.recipes.is_empty()
            && let Some(ref srv) = server
        {
            let all_dynamic = srv.recipe_manager.get_dynamic_recipes_internal();
            let matched: Vec<_> = all_dynamic
                .into_iter()
                .filter(|r| {
                    r.recipe_id().is_some_and(|rid| {
                        let clean_rid = rid.strip_prefix("minecraft:").unwrap_or(rid);
                        reward.recipes.iter().any(|target| {
                            target == rid
                                || target.strip_prefix("minecraft:").unwrap_or(target) == clean_rid
                        })
                    })
                })
                .collect();
            let added: std::collections::HashSet<String> = player
                .recipe_book
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .award_recipes(&reward.recipes)
                .into_iter()
                .collect();
            if !matched.is_empty() && !added.is_empty() {
                player.try_send_client_packet(&CRecipeBookAddFiltered::new(
                    false, &matched, &added, &added,
                ));
            }
            for recipe_id in &reward.recipes {
                player.trigger_advancement(trigger::AdvancementTrigger::RecipeUnlocked {
                    recipe_id: recipe_id.clone(),
                });
            }
        }

        // Roll reward loot tables and give/drop the items to the player.
        if !reward.loot.is_empty() {
            let world_time = world.level_time.lock().map_or(0, |t| t.world_age as u64);
            let params = LootContextParameters {
                world: Some(&world),
                this_entity: Some(player.as_ref()),
                position: Some(player.position()),
                world_time,
                is_raining: Some(world.is_raining()),
                is_thundering: Some(world.is_thunderstorm()),
                ..Default::default()
            };
            for loot_id in &reward.loot {
                if let Some(table) = world.get_loot_table(loot_id) {
                    let seed: i64 = rand::random();
                    for mut stack in table.generate_loot_with_context(seed, &params) {
                        if stack.is_empty() {
                            continue;
                        }
                        if !player.inventory.insert_stack_anywhere(&mut stack) && !stack.is_empty()
                        {
                            player.drop_item(stack);
                        }
                    }
                }
            }
        }

        // Run reward function as the player, at the player's position/rotation, silently with OP privileges.
        if let Some(ref func_id) = reward.function
            && let Some(ref srv) = server
        {
            let entity = player.get_entity();
            let source = CommandSender::Console
                .into_source(srv)
                .with_world(world)
                .with_entity(player.clone())
                .with_position(player.position())
                .with_rotation(Vector2::new(entity.yaw.load(), entity.pitch.load()))
                .with_silent();
            let _ = srv.datapack_manager.execute_function(srv, &source, func_id);
        }
    }

    /// Records a criterion award while the player's advancement state is locked.
    ///
    /// Call [`Self::finish_award`] after releasing the lock so completion events and rewards can
    /// safely re-enter advancement APIs.
    pub fn award(&mut self, advancement: &DynamicAdvancement, criterion: &str) -> AdvancementAward {
        let mut result = AdvancementAward::default();
        if !self.manager.enabled {
            return result;
        }
        let (granted, now_done) = {
            let progress = self.progress.get_mut_or_start_progress(advancement);
            let was_done = progress.is_done();
            let granted = progress.grant_progress(criterion);
            let now_done = !was_done && progress.is_done();
            (granted, now_done)
        };

        if granted {
            self.unregister_criterion_listener(advancement, criterion);
            result.awarded = true;
            self.progress_changed.insert(advancement.id.clone());
            if now_done {
                result.completed = true;
                self.unregister_listeners(advancement);
            }
        }
        if now_done {
            self.mark_for_visibility_update(&advancement.id);
        }
        result
    }

    /// Convenience helper to award a criterion by static vanilla advancement reference.
    pub fn award_static(
        &mut self,
        advancement: &'static lodatium_data::Advancement,
        criterion: &str,
    ) -> (Option<Arc<DynamicAdvancement>>, AdvancementAward) {
        let Some(dynamic) = self.manager.get_advancement(&advancement.id) else {
            return (None, AdvancementAward::default());
        };
        let result = self.award(&dynamic, criterion);
        (Some(dynamic), result)
    }

    /// Runs the callback-producing side effects of a completed award.
    ///
    /// This must only be called after releasing the player's advancement lock.
    pub fn finish_award(
        player: &Arc<Player>,
        advancement: &DynamicAdvancement,
        result: AdvancementAward,
    ) {
        if !result.completed {
            return;
        }

        if let Some(server) = player.world().server.upgrade() {
            let event =
                crate::plugin::api::events::player::player_advancement_done::PlayerAdvancementDoneEvent::new(
                    player.clone(),
                    advancement.id.to_string(),
                );
            server.plugin_manager.fire_blocking(&server, event);
        }
        Self::grant_reward(player, &advancement.reward);
        if let Some(ref display) = advancement.display
            && display.announce_to_chat
            && player
                .world()
                .level_info
                .load()
                .game_rules
                .show_advancement_messages
        {
            let player_name = player.get_display_name();
            let je_component = TextComponent::translate(
                display.frame_type.get_translation(),
                [player_name.clone(), advancement.name()],
            );
            let je_packet = CSystemChatMessage::new(&je_component, false);

            let be_packet = SText::translation(
                translation::bedrock::CHAT_TYPE_ACHIEVEMENT.to_string(),
                vec![
                    player_name.0.to_bedrock_string(),
                    format!("{}§r", advancement.name().0.to_bedrock_legacy(Locale::EnUs)),
                ],
            );

            player.world().broadcast_editioned(&je_packet, &be_packet);
        }
    }

    /// Revokes a previously awarded advancement criterion, clearing its progress state.
    pub fn revoke(&mut self, advancement: &DynamicAdvancement, criterion: &str) -> bool {
        let mut result = false;
        let (revoked, became_incomplete) = {
            let progress = self.progress.get_mut_or_start_progress(advancement);
            let was_done = progress.is_done();
            let revoked = progress.revoke_progress(criterion);
            let became_incomplete = was_done && !progress.is_done();
            (revoked, became_incomplete)
        };

        if revoked {
            self.register_listeners(advancement);
            self.progress_changed.insert(advancement.id.clone());
            result = true;
        }

        if became_incomplete {
            self.mark_for_visibility_update(&advancement.id);
        }
        result
    }

    /// Sets the selected advancement tab of the player.
    pub fn set_selected_tab(&mut self, advancement: Option<&DynamicAdvancement>) {
        let old = self.last_selected_tab.clone();
        if let Some(value) = advancement
            && value.is_root()
            && value.display.is_some()
        {
            self.last_selected_tab = Some(value.id.clone());
        } else {
            self.last_selected_tab = None;
        }
        if old != self.last_selected_tab
            && let Some(player) = self.player.upgrade()
        {
            let tab_id = self.last_selected_tab.clone();
            player.try_send_client_packet(&CSelectAdvancementsTab::new(tab_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::advancement_data::AdvancementManager;
    use lodatium_data::Advancement;
    use tempfile::tempdir;

    fn dyn_adv(manager: &AdvancementManager, adv: &'static Advancement) -> Arc<DynamicAdvancement> {
        manager
            .get_advancement(&adv.id)
            .expect("vanilla advancement must exist in tree")
    }

    #[test]
    fn advancement_progress() {
        let mut criteria = HashMap::new();
        criteria.insert(Arc::from("testCriteria"), CriterionProgress::default());
        criteria.insert(Arc::from("testCriteria2"), CriterionProgress::default());
        let requirements = AdvancementRequirement {
            requirements: vec![
                vec![Arc::from("testCriteria")],
                vec![Arc::from("testCriteria2")],
            ],
        };
        let mut progress = AdvancementProgress {
            criteria,
            requirements,
        };
        assert!(!progress.is_done());
        assert!(!progress.has_progress());
        progress.grant_progress("testCriteria");
        assert!(!progress.is_done());
        assert!(progress.has_progress());
        progress.grant_progress("testCriteria2");
        assert!(progress.is_done());
        assert!(progress.has_progress());
    }

    #[test]
    fn new_player_advancement() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let id = Uuid::new_v4();
        let pa = PlayerAdvancement::new(manager, id);
        assert!(pa.is_save_enabled());
        assert!(pa.is_first_packet);
        assert!(pa.roots_to_update.is_empty());
        assert!(pa.progress.is_empty());
    }

    #[test]
    fn get_or_start_progress() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);
        let progress = pa.progress.get_mut_or_start_progress(&adv);
        assert!(
            !progress.is_done(),
            "New progress should not be marked done by default"
        );
    }

    #[tokio::test]
    async fn disabled_advancements_preserve_saved_progress_and_reject_awards() {
        let temp_dir = tempdir().unwrap();
        let id = Uuid::new_v4();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let mut enabled = PlayerAdvancement::new(manager, id);
        assert!(enabled.award(&adv, "crafting_table").completed);
        enabled.save().await.unwrap();
        let saved = std::fs::read(&enabled.path).unwrap();

        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), false, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let mut disabled = PlayerAdvancement::new(manager, id);
        disabled.load().unwrap();
        disabled.register_listeners(&adv);
        assert!(disabled.active_listeners.is_empty());
        assert!(disabled.progress.is_empty());
        assert!(!disabled.award(&adv, "crafting_table").awarded);
        assert!(disabled.progress.is_empty());
        disabled.save().await.unwrap();
        assert_eq!(std::fs::read(&disabled.path).unwrap(), saved);
    }

    #[test]
    fn revoke_advancement() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);
        {
            let progress_mut = pa.progress.get_mut_or_start_progress(&adv);
            progress_mut.grant_progress("crafting_table");
        };
        assert!(pa.progress.get_mut_or_start_progress(&adv).is_done());
        pa.revoke(&adv, "crafting_table");
        assert!(!pa.progress.get_mut_or_start_progress(&adv).is_done());
    }

    #[tokio::test]
    async fn save_advancement_progress() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);

        {
            let progress_mut = pa.progress.get_mut_or_start_progress(&adv);
            progress_mut.grant_progress("crafting_table");
        };

        assert!(pa.save().await.is_ok(), "Save should succeed");
        assert!(pa.path.exists(), "Saved file should exist");

        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&pa.path).unwrap()).unwrap();
        assert_eq!(
            file["DataVersion"],
            lodatium_data::game_version::WORLD_VERSION
        );
        let progress = &file["minecraft:story/root"];
        assert_eq!(progress["done"], true);
        assert!(progress["criteria"]["crafting_table"].is_string());
    }

    #[tokio::test]
    async fn failed_load_preserves_advancement_file() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let mut pa = PlayerAdvancement::new(manager, Uuid::new_v4());
        let unreadable = format!(
            r#"{{
  "minecraft:adventure/adventuring_time": {{
    "criteria": {{"minecraft:taiga": "not a timestamp"}},
    "done": false
  }},
  "DataVersion": {}
}}"#,
            lodatium_data::game_version::WORLD_VERSION
        );
        std::fs::write(&pa.path, &unreadable).unwrap();

        assert!(matches!(pa.load(), Err(AdvancementDataError::Json(_))));
        assert!(pa.award(&adv, "crafting_table").awarded);
        pa.save().await.unwrap();

        assert_eq!(std::fs::read(&pa.path).unwrap(), unreadable.as_bytes());

        std::fs::write(&pa.path, b"{}").unwrap();
        pa.reload().unwrap();
        assert!(pa.award(&adv, "crafting_table").awarded);
        pa.save().await.unwrap();

        pa.reload().unwrap();
        assert!(
            pa.progress
                .map
                .get(&Advancement::STORY_ROOT.id)
                .is_some_and(AdvancementProgress::is_done)
        );
    }

    #[tokio::test]
    async fn vanilla_advancements_round_trip_with_unloaded_progress() {
        let dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(dir.path(), true, true));
        let story_root = dyn_adv(&manager, Advancement::STORY_ROOT);
        let adv = dyn_adv(&manager, Advancement::ADVENTURE_ADVENTURING_TIME);
        let mut pa = PlayerAdvancement::new(manager, Uuid::new_v4());
        std::fs::write(
            &pa.path,
            format!(
                r#"{{
          "minecraft:adventure/adventuring_time": {{
            "criteria": {{"minecraft:taiga": "2026-12-16 02:05:20 +0100", "pack:extra": "2026-12-16 01:05:20 +0000"}},
            "done": true
          }},
          "pack:custom": {{"criteria": {{"criterion": "2026-12-16 03:05:20 +0200"}}, "done": true}},
          "DataVersion": {}
        }}"#,
                lodatium_data::game_version::WORLD_VERSION
            ),
        )
        .unwrap();

        pa.load().unwrap();
        let progress = &pa.progress.map[&adv.id];
        assert!(progress.is_criterion_done("minecraft:taiga"));
        assert!(!progress.is_done());
        pa.revoke(&adv, "minecraft:taiga");
        assert!(pa.award(&story_root, "crafting_table").awarded());
        pa.save().await.unwrap();

        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&pa.path).unwrap()).unwrap();
        let partial = &json["minecraft:adventure/adventuring_time"];
        assert_eq!(
            partial["criteria"],
            serde_json::json!({"pack:extra": "2026-12-16 01:05:20 +0000"})
        );
        assert_eq!(partial["done"], false);
        assert_eq!(
            json["pack:custom"]["criteria"]["criterion"],
            "2026-12-16 01:05:20 +0000"
        );
        assert_eq!(json["pack:custom"]["done"], true);
        pa.reload().unwrap();
        assert!(pa.progress.map[&story_root.id].is_done());
        assert!(!pa.progress.map[&adv.id].is_criterion_done("minecraft:taiga"));
    }

    #[tokio::test]
    async fn legacy_advancement_file_is_migrated_to_vanilla_format() {
        let dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(dir.path(), true, true));
        let mut pa = PlayerAdvancement::new(manager, Uuid::new_v4());
        std::fs::write(&pa.path, br#"{
          "minecraft:story/root": {"crafting_table": {"secs_since_epoch": 4, "nanos_since_epoch": 500000000}}
        }"#).unwrap();
        pa.load().unwrap();
        assert!(pa.progress.map[&Advancement::STORY_ROOT.id].is_done());
        pa.save().await.unwrap();

        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&pa.path).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "DataVersion": lodatium_data::game_version::WORLD_VERSION,
                "minecraft:story/root": {
                    "criteria": {"crafting_table": "1970-01-01 00:00:04 +0000"},
                    "done": true
                }
            })
        );
    }

    #[tokio::test]
    async fn older_advancement_file_is_upgraded() {
        let dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(dir.path(), true, true));
        let mut pa = PlayerAdvancement::new(manager, Uuid::new_v4());
        // Renamed at data version 4769, one of them into another folder.
        std::fs::write(
            &pa.path,
            r#"{
          "minecraft:recipes/building_blocks/quartz_slab_from_stonecutting": {
            "criteria": {"has_quartz_block": "2026-01-02 03:04:05 +0000"}, "done": true
          },
          "minecraft:recipes/building_blocks/mossy_stone_brick_wall_from_mossy_stone_brick_stonecutting": {
            "criteria": {"has_mossy_stone_bricks": "2026-01-02 03:04:05 +0000"}, "done": true
          },
          "minecraft:story/root": {
            "criteria": {"crafting_table": "2026-01-02 03:04:05 +0000"}, "done": true
          },
          "pack:custom": {"criteria": {"criterion": "2026-01-02 03:04:05 +0000"}, "done": true},
          "DataVersion": 4671
        }"#,
        )
        .unwrap();

        pa.load().unwrap();
        let renamed = [
            "minecraft:recipes/building_blocks/quartz_slab_from_quartz_block_stonecutting",
            "minecraft:recipes/decorations/mossy_stone_brick_wall_from_mossy_stone_bricks_stonecutting",
        ];
        for id in renamed {
            let progress = pa.progress.map.get(&Identifier::parse(id).unwrap());
            assert!(progress.is_some_and(AdvancementProgress::is_done), "{id}");
        }
        assert!(pa.progress.map[&Advancement::STORY_ROOT.id].is_done());
        pa.save().await.unwrap();

        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&pa.path).unwrap()).unwrap();
        assert_eq!(
            json["DataVersion"],
            lodatium_data::game_version::WORLD_VERSION
        );
        assert_eq!(json.as_object().unwrap().len(), 5);
        for id in renamed {
            assert_eq!(json[id]["done"], true, "{id}");
        }
        assert_eq!(json["pack:custom"]["done"], true);
    }

    #[tokio::test]
    async fn unreadable_advancement_file_is_never_overwritten() {
        let dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let mut pa = PlayerAdvancement::new(manager, Uuid::new_v4());
        let versioned = |version: i32| format!(r#"{{"DataVersion": {version}}}"#);
        for content in [
            // Newer than this server, and older than the worlds it loads.
            versioned(lodatium_data::game_version::WORLD_VERSION + 1),
            versioned(4670),
            // Cut off in the middle.
            r#"{"DataVersion": 4671, "minecraft:story/root": {"criteria": {"#.to_string(),
        ] {
            std::fs::write(&pa.path, &content).unwrap();
            assert!(pa.reload().is_err(), "{content}");
            assert!(pa.award(&adv, "crafting_table").awarded(), "{content}");
            pa.save().await.unwrap();
            assert_eq!(std::fs::read_to_string(&pa.path).unwrap(), content);
        }
    }

    #[tokio::test]
    async fn save_disabled() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, false));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);

        {
            let progress_mut = pa.progress.get_mut_or_start_progress(&adv);
            progress_mut.grant_progress("crafting_table");
        };

        assert!(
            pa.save().await.is_ok(),
            "Save with disabled saving should return Ok"
        );
        assert!(
            !pa.path.exists(),
            "File should not be created when saving is disabled"
        );
    }

    #[tokio::test]
    async fn load_nonexistent_file() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);

        assert!(
            pa.load().is_ok(),
            "Loading from nonexistent file should return Ok"
        );
        assert!(pa.progress.is_empty(), "Advancements should remain empty");
    }

    #[tokio::test]
    async fn load_advancement_progress() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);

        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);
        let mut progress = AdvancementProgress::default();
        progress.update(adv.requirements.clone());
        progress.grant_progress("crafting_table");
        let data = serde_json::json!({ adv.id.to_string(): progress });
        std::fs::write(&pa.path, data.to_string()).unwrap();

        assert!(pa.load().is_ok(), "Load should succeed");

        let loaded_progress = pa.progress.get_mut_or_start_progress(&adv);
        assert!(
            loaded_progress.is_done(),
            "Loaded advancement should be marked complete"
        );
    }

    #[tokio::test]
    async fn save_load_roundtrip() {
        let temp_dir = tempdir().unwrap();

        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv = dyn_adv(&manager, Advancement::STORY_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager.clone(), id);

        {
            let progress_mut = pa.progress.get_mut_or_start_progress(&adv);
            progress_mut.grant_progress("crafting_table");
        };

        assert!(pa.save().await.is_ok(), "Save should succeed");

        let mut pa_loaded = PlayerAdvancement::new(manager, id);
        assert!(pa_loaded.load().is_ok(), "Load should succeed");

        let loaded_progress = pa_loaded.progress.get_mut_or_start_progress(&adv);
        assert!(
            loaded_progress.is_done(),
            "Loaded progress should match saved progress"
        );
        assert_eq!(
            pa_loaded.progress.len(),
            pa.progress.len(),
            "Loaded advancements count should match"
        );
    }

    #[tokio::test]
    async fn load_invalid_advancement_id() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));

        let mut criteria = HashMap::new();
        criteria.insert(Arc::from("testCriteria"), CriterionProgress::default());
        let requirements = AdvancementRequirement {
            requirements: vec![vec![Arc::from("testCriteria")]],
        };
        let progress = AdvancementProgress {
            criteria,
            requirements,
        };
        let data = serde_json::json!({
            "invalid_advancement_id_12345": progress
        });
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);
        std::fs::write(&pa.path, data.to_string()).unwrap();

        assert!(
            pa.load().is_ok(),
            "Load should succeed even with invalid IDs"
        );
        assert!(
            pa.progress.is_empty(),
            "Invalid advancements should be skipped"
        );
    }

    #[tokio::test]
    async fn save_multiple_advancements() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let adv1 = dyn_adv(&manager, Advancement::STORY_ROOT);
        let adv2 = dyn_adv(&manager, Advancement::NETHER_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);

        {
            let progress_mut1 = pa.progress.get_mut_or_start_progress(&adv1);
            progress_mut1.grant_progress("crafting_table");
        };
        {
            let progress_mut2 = pa.progress.get_mut_or_start_progress(&adv2);
            progress_mut2.grant_progress("entered_nether");
        };

        assert!(pa.save().await.is_ok(), "Save should succeed");

        let content = std::fs::read_to_string(&pa.path).unwrap();
        let saved_data = disk::decode(content.as_bytes()).unwrap();
        assert_eq!(saved_data.len(), 2, "Should have saved both advancements");
    }

    #[tokio::test]
    async fn ignore_loading() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, false));

        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);
        let adv = Advancement::STORY_ROOT;
        let data = serde_json::json!({ adv.id.to_string(): { "complete": true } });
        std::fs::write(&pa.path, data.to_string()).unwrap();

        assert!(pa.load().is_ok(), "Load should succeed");
        assert!(
            pa.progress.is_empty(),
            "The advancement shouldn't have been loaded"
        );
    }

    #[test]
    fn active_listeners_lifecycle() {
        let temp_dir = tempdir().unwrap();
        let manager = Arc::new(AdvancementManager::new(temp_dir.path(), true, true));
        let story_root = dyn_adv(&manager, Advancement::STORY_ROOT);
        let id = Uuid::new_v4();
        let mut pa = PlayerAdvancement::new(manager, id);

        assert!(!pa.active_listeners.is_empty());
        assert!(
            pa.active_listeners
                .contains_key("minecraft:inventory_changed")
        );

        let _ = pa.award(&story_root, "crafting_table");
        let listeners = pa
            .active_listeners
            .get("minecraft:inventory_changed")
            .unwrap();
        let still_has_crafting_table = listeners.iter().any(|l| {
            l.advancement_id == Advancement::STORY_ROOT.id
                && l.criterion.as_ref() == "crafting_table"
        });
        assert!(!still_has_crafting_table);

        pa.revoke(&story_root, "crafting_table");
        let listeners = pa
            .active_listeners
            .get("minecraft:inventory_changed")
            .unwrap();
        let has_crafting_table_again = listeners.iter().any(|l| {
            l.advancement_id == Advancement::STORY_ROOT.id
                && l.criterion.as_ref() == "crafting_table"
        });
        assert!(has_crafting_table_again);
    }
}
