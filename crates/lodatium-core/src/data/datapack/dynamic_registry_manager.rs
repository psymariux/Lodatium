use std::collections::{HashMap, HashSet};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use lodatium_data::packet::CURRENT_MC_VERSION;
use lodatium_data::registry::{Registry, RegistryEntryData};
use lodatium_protocol::KnownPack;
use lodatium_util::version::JavaMinecraftVersion;

use super::KnownPackData;

/// Represents a single dynamic registry holding all its entries in canonical network order.
#[derive(Clone, Debug, Default)]
pub struct DynamicRegistry {
    pub registry_id: String,
    pub entries: Vec<RegistryEntryData>,
    pub id_to_index: HashMap<String, usize>,
}

impl DynamicRegistry {
    #[must_use]
    pub fn new(registry_id: String, entries: Vec<RegistryEntryData>) -> Self {
        let mut id_to_index = HashMap::with_capacity(entries.len() * 2);
        for (i, entry) in entries.iter().enumerate() {
            id_to_index.insert(entry.entry_id.clone(), i);
            if let Some(stripped) = entry.entry_id.strip_prefix("minecraft:") {
                id_to_index.insert(stripped.to_string(), i);
            } else if !entry.entry_id.contains(':') {
                id_to_index.insert(format!("minecraft:{}", entry.entry_id), i);
            }
        }
        Self {
            registry_id,
            entries,
            id_to_index,
        }
    }

    #[must_use]
    pub fn get_raw_id(&self, entry_id: &str) -> Option<u32> {
        if let Some(&idx) = self.id_to_index.get(entry_id) {
            return u32::try_from(idx).ok();
        }
        if let Some(stripped) = entry_id.strip_prefix("minecraft:") {
            if let Some(&idx) = self.id_to_index.get(stripped) {
                return u32::try_from(idx).ok();
            }
        } else if let Some(&idx) = self.id_to_index.get(&format!("minecraft:{entry_id}")) {
            return u32::try_from(idx).ok();
        }
        None
    }

    #[must_use]
    pub fn get_entry_id(&self, raw_id: u32) -> Option<&str> {
        self.entries
            .get(raw_id as usize)
            .map(|e| e.entry_id.as_str())
    }

    #[must_use]
    pub fn get_entry_data(&self, entry_id: &str) -> Option<&[u8]> {
        let idx = self.get_raw_id(entry_id)? as usize;
        self.entries.get(idx).and_then(|e| e.data.as_deref())
    }

    #[must_use]
    pub fn get_entry_data_by_raw_id(&self, raw_id: u32) -> Option<&[u8]> {
        self.entries
            .get(raw_id as usize)
            .and_then(|e| e.data.as_deref())
    }

    #[must_use]
    pub fn contains(&self, entry_id: &str) -> bool {
        if self.id_to_index.contains_key(entry_id) {
            return true;
        }
        entry_id.strip_prefix("minecraft:").map_or_else(
            || {
                self.id_to_index
                    .contains_key(&format!("minecraft:{entry_id}"))
            },
            |stripped| self.id_to_index.contains_key(stripped),
        )
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Java `RegistryDataLoader.SYNCHRONIZED_REGISTRIES`.
const SYNCHRONIZED_REGISTRIES: [&str; 34] = [
    "worldgen/biome",
    "chat_type",
    "trim_pattern",
    "trim_material",
    "wolf_variant",
    "wolf_sound_variant",
    "pig_variant",
    "pig_sound_variant",
    "frog_variant",
    "cat_variant",
    "cat_sound_variant",
    "cow_variant",
    "cow_sound_variant",
    "chicken_variant",
    "chicken_sound_variant",
    "zombie_nautilus_variant",
    "painting_variant",
    "sulfur_cube_archetype",
    "dimension_type",
    "damage_type",
    "banner_pattern",
    "enchantment",
    "jukebox_song",
    "instrument",
    "test_environment",
    "test_instance",
    "dialog",
    "world_clock",
    "timeline",
    "decorated_pot_pattern",
    "block_transformer",
    "worldgen/block_state_provider",
    "block_sound_set",
    "dispense_behavior",
];

/// Whether clients are told about a registry that a pack or plugin adds. Vanilla keeps its
/// other registries, such as world generation features, on the server.
fn is_synchronized(registry_id: &str) -> bool {
    registry_id
        .strip_prefix("minecraft:")
        .is_none_or(|name| SYNCHRONIZED_REGISTRIES.contains(&name))
}

/// Manages all dynamic registries (vanilla base registries and datapack additions/overrides).
/// Provides fast bidirectional lookup between resource IDs and raw network IDs.
#[derive(Debug)]
pub struct DynamicRegistryManager {
    // Lock order: `registries`, then `synced_order`.
    registries: RwLock<HashMap<String, DynamicRegistry>>,
    synced_order: RwLock<Vec<String>>,
    /// Set on the first runtime registration, under the registry write lock.
    has_runtime_entries: AtomicBool,
    /// Set once any client received the registries. A client only gets them during
    /// configuration, so it would never learn about entries added later.
    sent_to_client: AtomicBool,
    base_registries: HashMap<String, DynamicRegistry>,
    base_synced_order: Vec<String>,
    /// Tracks `(normalized_registry_id, normalized_entry_id)` for entries that were added or
    /// overridden by datapacks or runtime plugins, mapped to the `KnownPackData` identifiers
    /// declared by the supplying pack (empty if unknown to clients, requiring full NBT payload).
    /// Entries NOT in this map are unmodified vanilla `minecraft:core` entries.
    custom_entry_provenance: RwLock<HashMap<(String, String), Vec<KnownPackData>>>,
}

/// Why [`DynamicRegistryManager::register_entry`] refused an entry.
#[derive(Debug, PartialEq, Eq)]
pub enum RegisterEntryError {
    /// A client already received the registries.
    SentToClient,
    /// A new entry would get a raw ID above the limit.
    RawIdLimit,
}

impl Default for DynamicRegistryManager {
    fn default() -> Self {
        Self::new(CURRENT_MC_VERSION)
    }
}

impl DynamicRegistryManager {
    #[must_use]
    pub fn new(version: JavaMinecraftVersion) -> Self {
        let mut registries = HashMap::new();
        let mut synced_order = Vec::new();

        let base_regs = lodatium_data::registry::Registry::get_synced(version);
        for reg in base_regs {
            let reg_id = if reg.registry_id.contains(':') {
                reg.registry_id.clone()
            } else {
                format!("minecraft:{}", reg.registry_id)
            };
            let dyn_reg = DynamicRegistry::new(reg_id.clone(), reg.registry_entries);
            registries.insert(reg_id.clone(), dyn_reg);
            synced_order.push(reg_id);
        }

        Self {
            base_registries: registries.clone(),
            base_synced_order: synced_order.clone(),
            registries: RwLock::new(registries),
            synced_order: RwLock::new(synced_order),
            has_runtime_entries: AtomicBool::new(false),
            sent_to_client: AtomicBool::new(false),
            custom_entry_provenance: RwLock::new(HashMap::new()),
        }
    }

    fn normalize_id(id: &str) -> String {
        if id.contains(':') {
            id.to_owned()
        } else {
            format!("minecraft:{id}")
        }
    }

    /// Merges custom datapack entries into the dynamic registries.
    /// Existing entries update in-place preserving their network ID;
    /// new entries are appended sequentially; new registries are registered.
    #[cfg(test)]
    pub(super) fn apply_custom_registries(
        &self,
        custom_registries: HashMap<String, HashMap<String, RegistryEntryData>>,
        publish: impl FnOnce(HashMap<String, HashMap<String, RegistryEntryData>>),
    ) -> Result<(), RegisterEntryError> {
        self.apply_custom_registries_with_provenance(custom_registries, &HashMap::new(), publish)
    }

    /// Same as [`Self::apply_custom_registries`], additionally recording per-entry known-pack
    /// provenance for client/server `CKnownPacks` / `SKnownPacks` negotiation.
    pub(super) fn apply_custom_registries_with_provenance(
        &self,
        custom_registries: HashMap<String, HashMap<String, RegistryEntryData>>,
        entry_known_packs: &HashMap<(String, String), Vec<KnownPackData>>,
        publish: impl FnOnce(HashMap<String, HashMap<String, RegistryEntryData>>),
    ) -> Result<(), RegisterEntryError> {
        let mut reg_guard = self
            .registries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.sent_to_client.load(Ordering::SeqCst)
            || self.has_runtime_entries.load(Ordering::Relaxed)
        {
            return Ok(());
        }

        let mut order_guard = self
            .synced_order
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut merged_registries = self.base_registries.clone();
        let mut order = self.base_synced_order.clone();
        let mut provenance: HashMap<(String, String), Vec<KnownPackData>> = HashMap::new();

        for (raw_reg_id, custom_entries) in &custom_registries {
            let reg_id = Self::normalize_id(raw_reg_id);
            for entry_key in custom_entries.keys() {
                let norm_entry = Self::normalize_id(entry_key);
                let kp = entry_known_packs
                    .get(&(reg_id.clone(), norm_entry.clone()))
                    .or_else(|| entry_known_packs.get(&(raw_reg_id.clone(), entry_key.clone())))
                    .cloned()
                    .unwrap_or_default();
                provenance.insert((reg_id.clone(), norm_entry), kp);
            }

            if let Some(existing) = merged_registries.get_mut(&reg_id) {
                let merged = super::dynamic_registry_loader::merge_dynamic_registry_entries(
                    &existing.entries,
                    custom_entries,
                );
                *existing = DynamicRegistry::new(reg_id.clone(), merged);
            } else {
                let mut entries: Vec<RegistryEntryData> = custom_entries
                    .values()
                    .map(|e| RegistryEntryData {
                        entry_id: e.entry_id.clone(),
                        data: e.data.clone(),
                    })
                    .collect();
                entries.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
                let dyn_reg = DynamicRegistry::new(reg_id.clone(), entries);
                merged_registries.insert(reg_id.clone(), dyn_reg);
                if is_synchronized(&reg_id) {
                    order.push(reg_id);
                }
            }
        }

        if let Some(biomes) = merged_registries.get("minecraft:worldgen/biome") {
            if biomes.len() > usize::from(u8::MAX) + 1 {
                return Err(RegisterEntryError::RawIdLimit);
            }
            let custom_biomes: Vec<(u8, &str)> = biomes
                .entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let id = u8::try_from(index).ok()?;
                    lodatium_data::biome::Biome::from_id(id)
                        .is_none()
                        .then_some((id, entry.entry_id.as_str()))
                })
                .collect();
            lodatium_world::biome::custom::replace(custom_biomes.iter().copied());
            lodatium_command::argument_types::resource_or_tag::replace_custom_biomes(
                custom_biomes.into_iter(),
            );
        }
        *reg_guard = merged_registries;
        *order_guard = order;
        *self
            .custom_entry_provenance
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = provenance;
        publish(custom_registries);
        Ok(())
    }

    /// Registers or updates a single entry in a synced dynamic registry (e.g.
    /// `"minecraft:worldgen/biome"`) and returns its assigned network raw ID.
    ///
    /// Fails without changing the registry once a client received the registries, or if a new
    /// entry would get a raw ID above `max_raw_id`.
    pub fn register_entry(
        &self,
        registry_id: &str,
        entry_id: String,
        data: Box<[u8]>,
        max_raw_id: u32,
    ) -> Result<u32, RegisterEntryError> {
        let reg_id = if registry_id.contains(':') {
            registry_id.to_string()
        } else {
            format!("minecraft:{registry_id}")
        };
        let normalized_entry = if entry_id.contains(':') {
            entry_id
        } else {
            format!("minecraft:{entry_id}")
        };

        let mut reg_guard = self
            .registries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut order_guard = self
            .synced_order
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Checked under the write lock, see `get_synced_registries_for_client`.
        if self.sent_to_client.load(Ordering::SeqCst) {
            return Err(RegisterEntryError::SentToClient);
        }

        let raw_id = Self::insert_entry(
            &mut reg_guard,
            &mut order_guard,
            &reg_id,
            &normalized_entry,
            data,
            max_raw_id,
        )
        .ok_or(RegisterEntryError::RawIdLimit)?;

        if reg_id == "minecraft:worldgen/biome"
            && let Ok(id) = u8::try_from(raw_id)
        {
            lodatium_world::biome::custom::register(id, &normalized_entry);
            lodatium_command::argument_types::resource_or_tag::register_custom_biome(
                id,
                &normalized_entry,
            );
        }
        self.custom_entry_provenance
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((reg_id, normalized_entry), Vec::new());
        self.has_runtime_entries.store(true, Ordering::Relaxed);
        Ok(raw_id)
    }

    fn insert_entry(
        reg_guard: &mut HashMap<String, DynamicRegistry>,
        order_guard: &mut Vec<String>,
        reg_id: &str,
        normalized_entry: &str,
        data: Box<[u8]>,
        max_raw_id: u32,
    ) -> Option<u32> {
        let reg = reg_guard.entry(reg_id.to_string()).or_insert_with(|| {
            if is_synchronized(reg_id) {
                order_guard.push(reg_id.to_string());
            }
            DynamicRegistry::new(reg_id.to_string(), Vec::new())
        });

        if let Some(existing_id) = reg.get_raw_id(normalized_entry) {
            if existing_id > max_raw_id {
                return None;
            }
            if let Some(slot) = reg.entries.get_mut(existing_id as usize) {
                slot.data = Some(data);
            }
            return Some(existing_id);
        }

        let new_idx = reg.entries.len();
        if u32::try_from(new_idx).map_or(true, |id| id > max_raw_id) {
            return None;
        }
        reg.entries.push(RegistryEntryData {
            entry_id: normalized_entry.to_string(),
            data: Some(data),
        });
        reg.id_to_index
            .insert(normalized_entry.to_string(), new_idx);
        if let Some(stripped) = normalized_entry.strip_prefix("minecraft:") {
            reg.id_to_index.insert(stripped.to_string(), new_idx);
        }
        Some(new_idx as u32)
    }

    fn find_registry<'a>(
        reg_guard: &'a HashMap<String, DynamicRegistry>,
        registry_id: &str,
    ) -> Option<&'a DynamicRegistry> {
        if let Some(reg) = reg_guard.get(registry_id) {
            return Some(reg);
        }
        registry_id.strip_prefix("minecraft:").map_or_else(
            || reg_guard.get(&format!("minecraft:{registry_id}")),
            |stripped| reg_guard.get(stripped),
        )
    }

    #[must_use]
    pub fn get_raw_id(&self, registry_id: &str, entry_id: &str) -> Option<u32> {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reg = Self::find_registry(&reg_guard, registry_id)?;
        reg.get_raw_id(entry_id)
    }

    #[must_use]
    pub fn get_entry_id(&self, registry_id: &str, raw_id: u32) -> Option<String> {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reg = Self::find_registry(&reg_guard, registry_id)?;
        reg.get_entry_id(raw_id).map(str::to_string)
    }

    #[must_use]
    pub fn get_entry_data(&self, registry_id: &str, entry_id: &str) -> Option<Box<[u8]>> {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reg = Self::find_registry(&reg_guard, registry_id)?;
        reg.get_entry_data(entry_id)
            .map(|b| b.to_vec().into_boxed_slice())
    }

    #[must_use]
    pub fn contains_entry(&self, registry_id: &str, entry_id: &str) -> bool {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::find_registry(&reg_guard, registry_id).is_some_and(|r| r.contains(entry_id))
    }

    #[must_use]
    pub fn has_custom_entries(&self, registry_id: &str) -> bool {
        let norm = Self::normalize_id(registry_id);
        self.custom_entry_provenance
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .any(|(reg, _)| reg == &norm)
    }

    #[must_use]
    pub fn get_registry_entries(&self, registry_id: &str) -> Vec<RegistryEntryData> {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::find_registry(&reg_guard, registry_id).map_or_else(Vec::new, |r| r.entries.clone())
    }

    #[must_use]
    pub fn get_all_entry_ids(&self, registry_id: &str) -> Vec<String> {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::find_registry(&reg_guard, registry_id).map_or_else(Vec::new, |r| {
            r.entries.iter().map(|e| e.entry_id.clone()).collect()
        })
    }

    /// The synced registries as sent to a client without known-pack elision.
    /// No entries can be registered after this.
    #[must_use]
    pub fn get_synced_registries_for_client(&self) -> Vec<Registry> {
        // A registration that saw the flag unset still holds the write lock, so the snapshot
        // below waits for it and includes its entry.
        self.sent_to_client.store(true, Ordering::SeqCst);
        self.get_synced_registries()
    }

    /// The synced registries tailored to the client's `SKnownPacks` response.
    ///
    /// Entries whose supplying pack was confirmed by the client (matching exact
    /// `(namespace, id, version)`) and that were not overridden by an unknown pack have their
    /// NBT payload omitted (`data: None`), matching vanilla `RegistryDataLoader`.
    /// Entries that are custom, overridden, or from unconfirmed/mismatched packs always include
    /// their full NBT payload.
    #[must_use]
    pub fn get_synced_registries_for_client_with_known_packs(
        &self,
        client_known_packs: &[KnownPack<'_>],
        server_version: &str,
    ) -> Vec<Registry> {
        self.sent_to_client.store(true, Ordering::SeqCst);
        self.get_synced_registries_filtered(client_known_packs, server_version)
    }

    #[must_use]
    pub fn get_synced_registries_filtered(
        &self,
        client_known_packs: &[KnownPack<'_>],
        server_version: &str,
    ) -> Vec<Registry> {
        if client_known_packs.is_empty() {
            return self.get_synced_registries();
        }

        let client_set: HashSet<(&str, &str, &str)> = client_known_packs
            .iter()
            .map(|kp| (kp.namespace, kp.id, kp.version))
            .collect();
        let client_has_vanilla_core = client_set.contains(&("minecraft", "core", server_version));

        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let order_guard = self
            .synced_order
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let provenance_guard = self
            .custom_entry_provenance
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut result = Vec::with_capacity(order_guard.len());
        for id in order_guard.iter() {
            if let Some(dyn_reg) = reg_guard.get(id) {
                let norm_reg = Self::normalize_id(&dyn_reg.registry_id);
                let entries = dyn_reg
                    .entries
                    .iter()
                    .map(|entry| {
                        let norm_entry = Self::normalize_id(&entry.entry_id);
                        // Our own chat type is in no client's files.
                        let is_vanilla =
                            norm_reg != "minecraft:chat_type" || norm_entry != "minecraft:raw";
                        let client_already_has = provenance_guard
                            .get(&(norm_reg.clone(), norm_entry))
                            .map_or(client_has_vanilla_core && is_vanilla, |pack_kps| {
                                pack_kps.iter().any(|kp| {
                                    client_set.contains(&(
                                        kp.namespace.as_str(),
                                        kp.id.as_str(),
                                        kp.version.as_str(),
                                    ))
                                })
                            });
                        RegistryEntryData {
                            entry_id: entry.entry_id.clone(),
                            data: if client_already_has {
                                None
                            } else {
                                entry.data.clone()
                            },
                        }
                    })
                    .collect();
                result.push(Registry {
                    registry_id: dyn_reg.registry_id.clone(),
                    registry_entries: entries,
                });
            }
        }
        result
    }

    #[must_use]
    pub fn get_synced_registries(&self) -> Vec<Registry> {
        let reg_guard = self
            .registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let order_guard = self
            .synced_order
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut result = Vec::with_capacity(order_guard.len());
        for id in order_guard.iter() {
            if let Some(dyn_reg) = reg_guard.get(id) {
                result.push(Registry {
                    registry_id: dyn_reg.registry_id.clone(),
                    registry_entries: dyn_reg.entries.clone(),
                });
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client that confirms the core pack reads the entries sent without data from its own files,
    /// and disconnects when one is missing.
    #[test]
    fn entries_sent_without_data_exist_in_the_client() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let core = [KnownPack {
            namespace: "minecraft",
            id: "core",
            version: "26.4.1",
        }];
        let files = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/datapack/data/minecraft");
        let mut omitted = 0;
        for registry in manager.get_synced_registries_filtered(&core, "26.4.1") {
            let folder = files.join(registry.registry_id.trim_start_matches("minecraft:"));
            for entry in &registry.registry_entries {
                if entry.data.is_none() {
                    let name = entry.entry_id.trim_start_matches("minecraft:");
                    let file = folder.join(format!("{name}.json"));
                    assert!(file.is_file(), "{}: {name}", registry.registry_id);
                    omitted += 1;
                }
            }
        }
        assert!(omitted > 500);
    }

    #[test]
    fn dynamic_registry_manager_initializes_with_vanilla() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let synced = manager.get_synced_registries();
        assert!(synced.len() >= 30);

        // Verify painting_variant has alban at raw_id 0
        let alban_id = manager.get_raw_id("minecraft:painting_variant", "alban");
        assert_eq!(alban_id, Some(0));
        let alban_full = manager.get_raw_id("minecraft:painting_variant", "minecraft:alban");
        assert_eq!(alban_full, Some(0));

        let name = manager.get_entry_id("minecraft:painting_variant", 0);
        assert_eq!(name, Some("minecraft:alban".to_string()));

        // Verify wolf_variant has ashen at raw_id 0 and pale at raw_id 3
        let ashen_id = manager.get_raw_id("minecraft:wolf_variant", "ashen");
        assert_eq!(ashen_id, Some(0));
        let pale_id = manager.get_raw_id("minecraft:wolf_variant", "pale");
        assert_eq!(pale_id, Some(3));
    }

    #[test]
    fn register_entry_stops_at_max_raw_id_and_updates_existing() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let registry = "minecraft:worldgen/biome";
        let next_id = manager.get_registry_entries(registry).len() as u32;

        let first = manager.register_entry(registry, "test:first".into(), Box::new([1]), next_id);
        assert_eq!(first, Ok(next_id));

        let over_limit =
            manager.register_entry(registry, "test:second".into(), Box::new([2]), next_id);
        assert_eq!(over_limit, Err(RegisterEntryError::RawIdLimit));
        assert_eq!(manager.get_raw_id(registry, "test:second"), None);

        let updated = manager.register_entry(registry, "test:first".into(), Box::new([3]), next_id);
        assert_eq!(updated, Ok(next_id));
        assert_eq!(
            manager.get_registry_entries(registry)[next_id as usize]
                .data
                .as_deref(),
            Some(&[3][..])
        );

        let below_existing =
            manager.register_entry(registry, "test:first".into(), Box::new([4]), next_id - 1);
        assert_eq!(below_existing, Err(RegisterEntryError::RawIdLimit));
        assert_eq!(
            manager.get_registry_entries(registry)[next_id as usize]
                .data
                .as_deref(),
            Some(&[3][..])
        );
    }

    #[test]
    fn oversized_biome_datapack_leaves_the_current_registry_intact() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let registry = "minecraft:worldgen/biome";
        let initial = manager.get_registry_entries(registry).len();
        let entries = (initial..=256)
            .map(|i| {
                let entry_id = format!("test:biome_{i}");
                (
                    entry_id.clone(),
                    RegistryEntryData {
                        entry_id,
                        data: None,
                    },
                )
            })
            .collect();
        let mut published = false;
        let result =
            manager.apply_custom_registries(HashMap::from([(registry.into(), entries)]), |_| {
                published = true;
            });
        assert_eq!(result, Err(RegisterEntryError::RawIdLimit));
        assert!(!published);
        assert_eq!(manager.get_registry_entries(registry).len(), initial);
    }

    #[test]
    fn runtime_registration_freezes_datapack_raw_ids() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let registry = "minecraft:worldgen/biome";
        let id = manager.register_entry(registry, "test:kept".into(), Box::new([1]), u32::MAX);

        let mut published = false;
        let custom = HashMap::from([(
            registry.to_string(),
            HashMap::from([(
                "test:datapack".to_string(),
                RegistryEntryData {
                    entry_id: "test:datapack".to_string(),
                    data: None,
                },
            )]),
        )]);
        assert_eq!(
            manager.apply_custom_registries(custom, |_| published = true),
            Ok(())
        );

        assert!(!published);
        assert!(!manager.contains_entry(registry, "test:datapack"));
        assert_eq!(manager.get_raw_id(registry, "test:kept"), id.ok());
    }

    #[test]
    fn register_entry_refuses_after_clients_got_registries() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let _ = manager.get_synced_registries_for_client();

        let result = manager.register_entry(
            "minecraft:worldgen/biome",
            "test:late".into(),
            Box::new([1]),
            u32::MAX,
        );

        assert_eq!(result, Err(RegisterEntryError::SentToClient));
    }

    #[test]
    fn dynamic_registry_manager_applies_custom_entries() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let base_count = manager
            .get_registry_entries("minecraft:painting_variant")
            .len();

        let mut custom = HashMap::new();
        let mut custom_paintings = HashMap::new();
        custom_paintings.insert(
            "custom:mona_lisa".to_string(),
            RegistryEntryData {
                entry_id: "custom:mona_lisa".to_string(),
                data: Some(vec![1, 2, 3].into_boxed_slice()),
            },
        );
        custom.insert("minecraft:painting_variant".to_string(), custom_paintings);

        assert_eq!(manager.apply_custom_registries(custom, |_| {}), Ok(()));

        let new_entries = manager.get_registry_entries("minecraft:painting_variant");
        assert_eq!(new_entries.len(), base_count + 1);

        let custom_id = manager.get_raw_id("minecraft:painting_variant", "custom:mona_lisa");
        assert_eq!(custom_id, Some(base_count as u32));

        let custom_name = manager.get_entry_id("minecraft:painting_variant", base_count as u32);
        assert_eq!(custom_name, Some("custom:mona_lisa".to_string()));

        let custom_data = manager.get_entry_data("minecraft:painting_variant", "custom:mona_lisa");
        assert_eq!(custom_data, Some(vec![1, 2, 3].into_boxed_slice()));
    }

    #[test]
    fn dynamic_registry_manager_creates_new_custom_registry() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);

        let mut custom = HashMap::new();
        let mut custom_magic = HashMap::new();
        custom_magic.insert(
            "custom:fire_spell".to_string(),
            RegistryEntryData {
                entry_id: "custom:fire_spell".to_string(),
                data: None,
            },
        );
        custom.insert("custom:spells".to_string(), custom_magic);

        assert_eq!(manager.apply_custom_registries(custom, |_| {}), Ok(()));

        let spell_id = manager.get_raw_id("custom:spells", "custom:fire_spell");
        assert_eq!(spell_id, Some(0));

        let synced = manager.get_synced_registries();
        assert!(synced.iter().any(|r| r.registry_id == "custom:spells"));
    }

    #[test]
    fn server_side_registries_are_not_sent() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let entries = |id: &str| {
            let entry = RegistryEntryData {
                entry_id: id.to_string(),
                data: None,
            };
            HashMap::from([(id.to_string(), entry)])
        };
        let custom = HashMap::from([
            (
                "minecraft:worldgen/placed_feature".to_string(),
                entries("test:tree"),
            ),
            ("minecraft:enchantment".to_string(), entries("test:magic")),
        ]);
        assert_eq!(manager.apply_custom_registries(custom, |_| {}), Ok(()));

        assert!(manager.contains_entry("minecraft:worldgen/placed_feature", "test:tree"));
        let synced = manager.get_synced_registries();
        assert!(
            synced
                .iter()
                .all(|r| r.registry_id != "minecraft:worldgen/placed_feature")
        );
        assert!(synced.iter().any(|r| {
            r.registry_id == "minecraft:enchantment"
                && r.registry_entries
                    .iter()
                    .any(|e| e.entry_id == "test:magic")
        }));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn known_packs_negotiation_omits_confirmed_and_sends_custom_or_overridden() {
        let manager = DynamicRegistryManager::new(CURRENT_MC_VERSION);
        let version_str = CURRENT_MC_VERSION.to_string();

        let mut custom = HashMap::new();
        let mut paintings = HashMap::new();
        // Override vanilla `minecraft:alban` without a known pack -> must ALWAYS send full NBT.
        paintings.insert(
            "minecraft:alban".to_string(),
            RegistryEntryData {
                entry_id: "minecraft:alban".to_string(),
                data: Some(vec![9, 9, 9].into_boxed_slice()),
            },
        );
        // Add custom entry with declared known pack `example:art:1.0`.
        paintings.insert(
            "example:starry".to_string(),
            RegistryEntryData {
                entry_id: "example:starry".to_string(),
                data: Some(vec![7, 7, 7].into_boxed_slice()),
            },
        );
        // Add custom entry with NO known pack -> must always send full NBT.
        paintings.insert(
            "custom:local".to_string(),
            RegistryEntryData {
                entry_id: "custom:local".to_string(),
                data: Some(vec![5, 5, 5].into_boxed_slice()),
            },
        );
        custom.insert("minecraft:painting_variant".to_string(), paintings);

        let mut provenance = HashMap::new();
        provenance.insert(
            (
                "minecraft:painting_variant".to_string(),
                "example:starry".to_string(),
            ),
            vec![KnownPackData {
                namespace: "example".to_string(),
                id: "art".to_string(),
                version: "1.0".to_string(),
            }],
        );
        assert_eq!(
            manager.apply_custom_registries_with_provenance(custom, &provenance, |_| {}),
            Ok(())
        );

        let find_painting = |regs: &[Registry], id: &str| -> Option<Box<[u8]>> {
            regs.iter()
                .find(|r| r.registry_id == "minecraft:painting_variant")
                .unwrap()
                .registry_entries
                .iter()
                .find(|e| e.entry_id == id)
                .unwrap()
                .data
                .clone()
        };

        // 1. Client sends empty known packs -> EVERY entry has full NBT payload.
        let empty = manager.get_synced_registries_filtered(&[], &version_str);
        assert!(find_painting(&empty, "minecraft:aztec").is_some());
        assert_eq!(
            find_painting(&empty, "minecraft:alban").as_deref(),
            Some(&[9, 9, 9][..])
        );
        assert_eq!(
            find_painting(&empty, "example:starry").as_deref(),
            Some(&[7, 7, 7][..])
        );

        // 2. Client confirms `minecraft:core:<current>` only (plus an unrelated/wrong-version entry).
        let core_only = manager.get_synced_registries_filtered(
            &[
                KnownPack {
                    namespace: "minecraft",
                    id: "core",
                    version: &version_str,
                },
                KnownPack {
                    namespace: "example",
                    id: "art",
                    version: "0.9-wrong",
                },
                KnownPack {
                    namespace: "unknown",
                    id: "bogus",
                    version: "999",
                },
            ],
            &version_str,
        );
        // Untouched vanilla entry omitted!
        assert!(find_painting(&core_only, "minecraft:aztec").is_none());
        // Overridden vanilla entry still sends full NBT!
        assert_eq!(
            find_painting(&core_only, "minecraft:alban").as_deref(),
            Some(&[9, 9, 9][..])
        );
        // Version-mismatched custom pack entry still sends full NBT!
        assert_eq!(
            find_painting(&core_only, "example:starry").as_deref(),
            Some(&[7, 7, 7][..])
        );
        // Unknown custom entry sends full NBT!
        assert_eq!(
            find_painting(&core_only, "custom:local").as_deref(),
            Some(&[5, 5, 5][..])
        );

        // 3. Client confirms BOTH `minecraft:core` AND exact `example:art:1.0`.
        let both = manager.get_synced_registries_for_client_with_known_packs(
            &[
                KnownPack {
                    namespace: "minecraft",
                    id: "core",
                    version: &version_str,
                },
                KnownPack {
                    namespace: "example",
                    id: "art",
                    version: "1.0",
                },
            ],
            &version_str,
        );
        assert!(find_painting(&both, "minecraft:aztec").is_none());
        assert!(find_painting(&both, "example:starry").is_none());
        assert_eq!(
            find_painting(&both, "minecraft:alban").as_deref(),
            Some(&[9, 9, 9][..])
        );
        assert_eq!(
            find_painting(&both, "custom:local").as_deref(),
            Some(&[5, 5, 5][..])
        );
    }
}
