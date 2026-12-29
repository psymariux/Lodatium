pub mod advancement_loader;
mod bundled;
pub mod context_provider_loader;
pub mod damage_type_loader;
mod dimension_type;
pub mod dynamic_registry_loader;
pub mod dynamic_registry_manager;
mod filter_regex;
pub mod function_loader;
pub mod item_modifier_loader;
pub mod loot_table_loader;
pub mod pack_meta;
pub mod pack_resources;
pub mod predicate_loader;
pub mod recipe_loader;
pub mod runtime_registries;
pub mod slot_source_loader;
pub mod structure_loader;
pub mod tag_loader;
pub mod test_loader;
pub mod trade_loader;
mod zip_pack;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use arc_swap::ArcSwap;
use lodatium_data::tag_runtime::RuntimeTagSnapshot;
use lodatium_util::text::TextComponent;
use lodatium_world::world_info::{
    DEFAULT_ENABLED_DATA_PACK, Dimensions, GeneratorSettings, LevelData, WorldInfoError,
    feature_flags,
};
use std::sync::{Arc, RwLock};
use tracing::{error, info, warn};

use lodatium_data::damage::DamageType;
use lodatium_data::registry::RegistryEntryData;
use lodatium_nbt::tag::NbtTag;
use lodatium_nbt::{NbtCompound, nbt_compress::read_gzip_compound_tag};
use lodatium_protocol::codec::recipe::DynamicRecipe;
use lodatium_util::loot_table::DynamicLootTable;

use crate::command::context::command_source::{CommandSource, ReturnValue};
use crate::server::Server;
use crate::server::recipe::{RecipeManager, RecipeSnapshot};
use crate::world::loot::LootTableHandle;

use self::context_provider_loader::ContextProviderRegistry;
use self::damage_type_loader::{DamageTypeDefinition, DamageTypeEntry, DamageTypeRegistry};
use self::pack_meta::{
    PackCompatibility, PackFilterPattern, PackFormatRange, PackMetaError, current_data_pack_format,
    parse_pack_mcmeta, parse_pack_mcmeta_str,
};
use self::pack_resources::{
    PackLayer, VanillaResourceFilter, filter_map_entries, find_highest_priority_file,
    normalize_resource_id, split_resource_id,
};
use self::test_loader::{
    TestInstance, TestInstanceRegistry, load_test_instances_from_dir, to_registry_entry,
};
use self::trade_loader::{DynamicVillagerTradeSet, TradeRegistry};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownPackData {
    pub namespace: String,
    pub id: String,
    pub version: String,
}

#[derive(Clone, Debug)]
pub struct LoadedDatapack {
    pub id: String,
    pub name: String,
    pub description: String,
    pub description_component: TextComponent,
    pub pack_format: u32,
    pub format_range: Option<PackFormatRange>,
    pub compatibility: PackCompatibility,
    pub root_path: PathBuf,
    pub overlay_roots: Vec<PathBuf>,
    pub filters: Vec<PackFilterPattern>,
    pub diagnostics: Vec<String>,
    pub recipe_count: usize,
    pub function_count: usize,
    pub known_packs: Vec<KnownPackData>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatapackInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub pack_format: u32,
    pub is_enabled: bool,
    pub recipe_count: usize,
    pub function_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DatapackEnablePosition {
    First,
    Last,
    Before(String),
    After(String),
}

/// Reason why a transactional `/reload` failed and kept the previous active snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadError {
    PackMetadata { pack_id: String, reason: String },
    TagValidation(Vec<String>),
}

impl fmt::Display for ReloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackMetadata { pack_id, reason } => {
                write!(f, "Invalid metadata in pack '{pack_id}': {reason}")
            }
            Self::TagValidation(errors) => {
                write!(f, "Tag validation failed: {}", errors.join("; "))
            }
        }
    }
}

impl std::error::Error for ReloadError {}

/// Immutable snapshot of all reloadable datapack resources.
/// Swapped atomically via [`ArcSwap`] so concurrent ticks never observe half-reloaded state.
#[derive(Clone, Default)]
pub struct DatapackSnapshot {
    pub loaded_packs: Vec<LoadedDatapack>,
    pub functions: HashMap<String, Arc<[String]>>,
    pub function_tags: HashMap<String, Vec<String>>,
    pub test_instances: TestInstanceRegistry,
    pub context_int_providers: ContextProviderRegistry,
    pub context_float_providers: ContextProviderRegistry,
    pub loot_tables: HashMap<String, Arc<DynamicLootTable>>,
    pub trade_registry: TradeRegistry,
    pub advancements: HashMap<String, advancement_loader::DynamicAdvancementDefinition>,
    pub predicates: HashMap<String, serde_json::Value>,
    pub item_modifiers: HashMap<String, serde_json::Value>,
    pub slot_sources: HashMap<String, serde_json::Value>,
    pub tags: HashMap<String, HashMap<String, tag_loader::DynamicTagEntry>>,
    pub runtime_tags: Arc<RuntimeTagSnapshot>,
    pub vanilla_filter: VanillaResourceFilter,
    pub environment_registry: Arc<crate::world::environment::datapack::EnvironmentRegistry>,
}

pub struct DatapackManager {
    snapshot: ArcSwap<DatapackSnapshot>,
    damage_types: RwLock<DamageTypeRegistry>,
    dynamic_registries: RwLock<HashMap<String, HashMap<String, RegistryEntryData>>>,
    pub dynamic_registry_manager: Arc<dynamic_registry_manager::DynamicRegistryManager>,
}

fn share_function_bodies(
    functions: HashMap<String, Vec<String>>,
) -> HashMap<String, Arc<[String]>> {
    functions
        .into_iter()
        .map(|(name, lines)| (name, lines.into()))
        .collect()
}

/// Maximum nested functions per command chain. Far below vanilla's `maxCommandChainLength`
/// (65536): each level costs stack frames and a Rust stack overflow aborts the process.
pub const MAX_FUNCTION_CHAIN_DEPTH: usize = 256;

/// Maximum dispatched commands per chain (vanilla `maxCommandChainLength` default).
/// Depth alone cannot bound a fanning chain, which grows exponentially without nesting deep.
pub const MAX_FUNCTION_CHAIN_COMMANDS: usize = 65536;

/// Per-function frame return status for `/return <value>`, `/return fail`, and `/return run`.
#[derive(Clone, Copy, Debug)]
struct FunctionReturnFrame {
    returned: bool,
    value: ReturnValue,
}

thread_local! {
    /// How many functions the current thread is currently executing, nested.
    static FUNCTION_CHAIN_DEPTH: Cell<usize> = const { Cell::new(0) };
    /// How many command lines the current chain has dispatched so far.
    static FUNCTION_CHAIN_COMMANDS: Cell<usize> = const { Cell::new(0) };
    /// Depth limit tripped somewhere in the chain; tells every level to stop.
    static FUNCTION_CHAIN_HIT_DEPTH_LIMIT: Cell<bool> = const { Cell::new(false) };
    /// Command budget tripped somewhere in the chain; tells every level to stop.
    static FUNCTION_CHAIN_HIT_COMMAND_LIMIT: Cell<bool> = const { Cell::new(false) };
    /// Stack of active function frames on this thread so `/return` stops only the current function.
    static FUNCTION_RETURN_STACK: RefCell<Vec<FunctionReturnFrame>> = const { RefCell::new(Vec::new()) };
    /// Overrides the next `CommandSource::call_result` (used by `/return fail` and functions
    /// exiting via `/return fail` so `execute store success` records 0 without printing an error).
    static OVERRIDE_NEXT_CALL_RESULT: Cell<Option<ReturnValue>> = const { Cell::new(None) };
}

/// Records an explicit `/return` result on the innermost executing function frame.
pub fn set_current_function_return(value: ReturnValue) {
    FUNCTION_RETURN_STACK.with(|stack| {
        if let Some(frame) = stack.borrow_mut().last_mut() {
            frame.returned = true;
            frame.value = value;
        }
    });
}

/// Overrides the [`ReturnValue`] reported to the next `CommandSource::call_result`.
pub fn override_next_call_result(value: ReturnValue) {
    OVERRIDE_NEXT_CALL_RESULT.with(|cell| cell.set(Some(value)));
}

/// Consumes any pending [`ReturnValue`] override set by `/return fail` or `/function`.
#[must_use]
pub fn take_override_call_result() -> Option<ReturnValue> {
    OVERRIDE_NEXT_CALL_RESULT.with(Cell::take)
}

/// Result of executing a function or function tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionExecutionResult {
    /// Number of commands actually dispatched.
    pub executed_commands: usize,
    /// Explicit return value produced by `/return`, if the function returned early.
    pub return_value: Option<ReturnValue>,
}

/// Why a function could not be executed.
#[derive(Debug, PartialEq, Eq)]
pub enum FunctionRunError {
    /// The function or function tag does not exist, or could not be read.
    Unknown(String),
    /// A macro function was invoked without providing a compound argument.
    MacroArgumentsRequired(String),
    /// Macro variable substitution failed (e.g. missing key or forbidden characters).
    MacroSubstitution(String),
    /// The command chain already nested [`MAX_FUNCTION_CHAIN_DEPTH`] functions.
    ChainLimitExceeded,
    /// The command chain dispatched [`MAX_FUNCTION_CHAIN_COMMANDS`] commands.
    CommandChainLimitExceeded,
}

impl fmt::Display for FunctionRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(reason)
            | Self::MacroArgumentsRequired(reason)
            | Self::MacroSubstitution(reason) => f.write_str(reason),
            Self::ChainLimitExceeded => write!(
                f,
                "Maximum number of nested function calls reached ({MAX_FUNCTION_CHAIN_DEPTH})"
            ),
            Self::CommandChainLimitExceeded => write!(
                f,
                "Maximum number of commands in a function chain reached ({MAX_FUNCTION_CHAIN_COMMANDS})"
            ),
        }
    }
}

struct FunctionReturnGuard;

impl FunctionReturnGuard {
    fn push() -> Self {
        FUNCTION_RETURN_STACK.with(|stack| {
            stack.borrow_mut().push(FunctionReturnFrame {
                returned: false,
                value: ReturnValue::Success(0),
            });
        });
        Self
    }

    fn current_returned() -> bool {
        FUNCTION_RETURN_STACK.with(|stack| stack.borrow().last().is_some_and(|f| f.returned))
    }

    fn take_result(self) -> Option<ReturnValue> {
        let frame = FUNCTION_RETURN_STACK.with(|stack| stack.borrow_mut().pop());
        std::mem::forget(self);
        frame.and_then(|f| f.returned.then_some(f.value))
    }
}

impl Drop for FunctionReturnGuard {
    fn drop(&mut self) {
        FUNCTION_RETURN_STACK.with(|stack| {
            let _ = stack.borrow_mut().pop();
        });
    }
}

/// Counts nested function entries on this thread; the guard releases its level on drop.
struct FunctionChainGuard;

impl FunctionChainGuard {
    fn enter() -> Result<Self, FunctionRunError> {
        FUNCTION_CHAIN_DEPTH.with(|depth| {
            if depth.get() >= MAX_FUNCTION_CHAIN_DEPTH {
                FUNCTION_CHAIN_HIT_DEPTH_LIMIT.with(|hit| hit.set(true));
                return Err(FunctionRunError::ChainLimitExceeded);
            }
            depth.set(depth.get() + 1);
            Ok(Self)
        })
    }

    /// Records one dispatched line against the chain budget; false means stop the chain.
    fn count_command() -> bool {
        FUNCTION_CHAIN_COMMANDS.with(|commands| {
            let count = commands.get() + 1;
            commands.set(count);
            if count > MAX_FUNCTION_CHAIN_COMMANDS {
                FUNCTION_CHAIN_HIT_COMMAND_LIMIT.with(|hit| hit.set(true));
                return false;
            }
            true
        })
    }
}

impl Drop for FunctionChainGuard {
    fn drop(&mut self) {
        // Only ever dropped after a successful `enter`, so the depth cannot underflow.
        let outermost = FUNCTION_CHAIN_DEPTH.with(|depth| {
            let outer = depth.get() - 1;
            depth.set(outer);
            outer
        });
        if outermost == 0 {
            // Outermost chain ended; reset the budget and fail flags for the next chain.
            FUNCTION_CHAIN_COMMANDS.with(|commands| commands.set(0));
            FUNCTION_CHAIN_HIT_DEPTH_LIMIT.with(|hit| hit.set(false));
            FUNCTION_CHAIN_HIT_COMMAND_LIMIT.with(|hit| hit.set(false));
        }
    }
}

/// True while inside a nested function call; nested calls must not report their own result.
#[must_use]
pub fn is_nested_function_call() -> bool {
    FUNCTION_CHAIN_DEPTH.with(Cell::get) > 0
}

impl Default for DatapackManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DatapackManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            snapshot: ArcSwap::from_pointee(DatapackSnapshot::default()),
            damage_types: RwLock::new(HashMap::new()),
            dynamic_registries: RwLock::new(HashMap::new()),
            dynamic_registry_manager: Arc::new(
                dynamic_registry_manager::DynamicRegistryManager::new(
                    lodatium_data::packet::CURRENT_MC_VERSION,
                ),
            ),
        }
    }

    #[must_use]
    pub fn load_snapshot(&self) -> Arc<DatapackSnapshot> {
        self.snapshot.load_full()
    }

    pub fn load_all(
        &self,
        world_path: &Path,
        enabled_packs: &[String],
        recipe_manager: &RecipeManager,
    ) {
        self.load_all_with_dimensions(world_path, enabled_packs, recipe_manager, None);
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn load_all_with_dimensions(
        &self,
        world_path: &Path,
        enabled_packs: &[String],
        recipe_manager: &RecipeManager,
        dimension_definitions: Option<&mut HashMap<String, serde_json::Value>>,
    ) {
        self.load_all_internal(
            world_path,
            enabled_packs,
            false,
            recipe_manager,
            dimension_definitions,
        );
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn load_all_internal(
        &self,
        world_path: &Path,
        enabled_packs: &[String],
        vanilla_disabled: bool,
        recipe_manager: &RecipeManager,
        dimension_definitions: Option<&mut HashMap<String, serde_json::Value>>,
    ) {
        if let Err(err) = self.stage_and_commit(
            world_path,
            enabled_packs,
            vanilla_disabled,
            recipe_manager,
            dimension_definitions,
            false,
        ) {
            error!("Datapack load encountered errors: {err}");
        }
    }

    /// Transactional reload pipeline used by `/reload` and pack enable/disable:
    /// discovers packs, validates metadata, resolves all tags/resources into a fresh staging
    /// snapshot, and commits atomically ONLY if validation succeeds; on failure, the previous
    /// working snapshot, recipes, runtime tags, and worldgen caches stay untouched.
    pub fn try_reload(
        &self,
        world_path: &Path,
        enabled_packs: &[String],
        vanilla_disabled: bool,
        recipe_manager: &RecipeManager,
    ) -> Result<(), ReloadError> {
        self.stage_and_commit(
            world_path,
            enabled_packs,
            vanilla_disabled,
            recipe_manager,
            None,
            true,
        )
    }

    #[allow(clippy::too_many_lines)]
    fn stage_and_commit(
        &self,
        world_path: &Path,
        enabled_packs: &[String],
        vanilla_disabled: bool,
        recipe_manager: &RecipeManager,
        dimension_definitions: Option<&mut HashMap<String, serde_json::Value>>,
        strict_validation: bool,
    ) -> Result<(), ReloadError> {
        let datapacks_dir = world_path.join("datapacks");
        let mut loaded_packs_vec = Vec::new();
        let mut all_recipes: Vec<DynamicRecipe> = Vec::new();
        let mut all_functions: HashMap<String, Vec<String>> = HashMap::new();
        let function_count = function_loader::load_test_functions(&mut all_functions);
        if function_count > 0 {
            info!("Loaded {function_count} function(s)");
        }
        let mut all_test_instances: TestInstanceRegistry = HashMap::new();
        let mut all_context_int_providers: ContextProviderRegistry = HashMap::new();
        let mut all_context_float_providers: ContextProviderRegistry = HashMap::new();
        let mut all_damage_type_defs: HashMap<String, DamageTypeDefinition> = HashMap::new();
        let mut all_loot_tables: HashMap<String, Arc<DynamicLootTable>> = HashMap::new();

        // Embedded test instances are compile-time constants and always load,
        // so on-disk packs can override them by id.
        let embedded_count = test_loader::load_embedded_test_instances(&mut all_test_instances);
        if embedded_count > 0 {
            info!("Loaded {embedded_count} embedded test instance(s)");
        }
        let (embedded_ints, embedded_floats) =
            context_provider_loader::load_embedded_context_providers(
                &mut all_context_int_providers,
                &mut all_context_float_providers,
            );
        if embedded_ints > 0 || embedded_floats > 0 {
            info!(
                "Loaded {embedded_ints} int and {embedded_floats} float embedded context provider(s)"
            );
        }
        let mut all_dynamic_registries: HashMap<String, HashMap<String, RegistryEntryData>> =
            HashMap::new();
        let environment_count = test_loader::load_test_environments(
            all_dynamic_registries
                .entry("minecraft:test_environment".to_string())
                .or_default(),
        );
        if environment_count > 0 {
            info!("Loaded {environment_count} environment(s)");
        }
        let mut all_trade_registry = TradeRegistry::new();
        let mut all_advancements: HashMap<
            String,
            advancement_loader::DynamicAdvancementDefinition,
        > = HashMap::new();
        let mut all_predicates: HashMap<String, serde_json::Value> = HashMap::new();
        let mut all_item_modifiers: HashMap<String, serde_json::Value> = HashMap::new();
        let mut all_slot_sources: HashMap<String, serde_json::Value> = HashMap::new();
        let mut all_raw_tags: HashMap<String, HashMap<String, tag_loader::RawTagDefinition>> =
            HashMap::new();

        // Stage worldgen structures/pools/processors only on commit when validating strictly,
        // so a failed reload never wipes live worldgen caches.
        let mut acc = PackContentAccumulators {
            recipes: &mut all_recipes,
            functions: &mut all_functions,
            test_instances: &mut all_test_instances,
            damage_types: &mut all_damage_type_defs,
            context_int_providers: &mut all_context_int_providers,
            context_float_providers: &mut all_context_float_providers,
            loot_tables: &mut all_loot_tables,
            dynamic_registries: &mut all_dynamic_registries,
            dimension_definitions,
            trade_registry: &mut all_trade_registry,
            advancements: &mut all_advancements,
            predicates: &mut all_predicates,
            item_modifiers: &mut all_item_modifiers,
            slot_sources: &mut all_slot_sources,
            raw_tags: &mut all_raw_tags,
            load_global_worldgen_caches: !strict_validation,
        };

        if !strict_validation {
            structure_loader::clear_dynamic_worldgen_data();
        }

        let mut all_dynamic_registry_known_packs: HashMap<(String, String), Vec<KnownPackData>> =
            HashMap::new();
        let (vanilla_filter, fatal_meta_error) = load_enabled_packs(
            &datapacks_dir,
            enabled_packs,
            vanilla_disabled,
            &mut acc,
            &mut loaded_packs_vec,
            &mut all_dynamic_registry_known_packs,
        );

        if strict_validation && let Some((pack_id, reason)) = fatal_meta_error {
            return Err(ReloadError::PackMetadata { pack_id, reason });
        }

        let damage_type_registry = build_damage_type_registry(all_damage_type_defs);

        // Compute dynamic registries for tag resolution without mutating live registries if
        // strict reload validation fails later.
        let mut tag_diagnostics = Vec::new();
        let all_function_tags = all_raw_tags
            .get("function")
            .map(|raw_fn_tags| {
                tag_loader::resolve_function_tags(raw_fn_tags, &all_functions, &mut tag_diagnostics)
            })
            .unwrap_or_default();

        for (id, entry) in &damage_type_registry {
            all_dynamic_registries
                .entry("minecraft:damage_type".to_string())
                .or_default()
                .insert(id.clone(), entry.to_registry_entry());
        }

        let resolved_tags = tag_loader::resolve_all_generic_tags(
            &all_raw_tags,
            &vanilla_filter,
            &all_dynamic_registries,
            &self.dynamic_registry_manager,
        );
        tag_diagnostics.extend(resolved_tags.diagnostics);

        if strict_validation {
            let fatal_tag_errors: Vec<String> = tag_diagnostics
                .iter()
                .filter(|d| {
                    d.message.contains("Circular") || d.message.contains("missing required")
                })
                .map(|d| d.message.clone())
                .collect();
            if !fatal_tag_errors.is_empty() {
                for msg in &fatal_tag_errors {
                    error!("{msg}");
                }
                return Err(ReloadError::TagValidation(fatal_tag_errors));
            }
        }

        for diag in &tag_diagnostics {
            warn!("{}", diag.message);
        }

        // Validation succeeded — now commit all registries and snapshots atomically.
        if strict_validation {
            // Pools and processors keep their startup contents, like in vanilla. Templates are
            // replaced one by one: a chunk generating now would lose a structure it cannot find.
            for pack in &loaded_packs_vec {
                let mut roots = vec![pack.root_path.as_path()];
                roots.extend(pack.overlay_roots.iter().map(PathBuf::as_path));
                for root in roots {
                    reload_structure_templates(root);
                }
            }
        }

        // Vanilla only reloads loot, predicates, modifiers, advancements and recipes. Biomes,
        // damage types and the other synced registries keep their startup contents, so the raw
        // IDs clients, chunks and plugins hold stay valid.
        if let Err(err) = self
            .dynamic_registry_manager
            .apply_custom_registries_with_provenance(
                all_dynamic_registries,
                &all_dynamic_registry_known_packs,
                |registries| {
                    register_command_damage_types(&damage_type_registry);
                    *self
                        .damage_types
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = damage_type_registry;
                    *self
                        .dynamic_registries
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = registries;
                },
            )
        {
            tracing::error!("Failed to load dynamic registries (biome limit is 256): {err:?}");
        }

        let recipe_snapshot = Arc::new(RecipeSnapshot::from_datapack_load(
            all_recipes,
            &vanilla_filter,
        ));
        let runtime_tag_snapshot = resolved_tags.runtime_snapshot;
        let publish_snapshot = if runtime_tag_snapshot.is_empty() {
            None
        } else {
            Some(Arc::clone(&runtime_tag_snapshot))
        };

        let mut timeline_tags = HashMap::new();
        if !vanilla_filter.vanilla_disabled {
            for (&tag_id, &static_tag) in
                lodatium_data::tag::get_latest_map(lodatium_data::tag::RegistryKey::Timeline)
                    .entries()
            {
                let full_id = normalize_resource_id(tag_id);
                if !vanilla_filter.is_vanilla_tag_suppressed("timeline", &full_id) {
                    timeline_tags.insert(
                        full_id,
                        static_tag
                            .0
                            .iter()
                            .map(|v| normalize_resource_id(v))
                            .collect(),
                    );
                }
            }
        }
        if let Some(custom_tl_tags) = resolved_tags.dynamic_tags.get("timeline") {
            for (k, v) in custom_tl_tags {
                timeline_tags.insert(normalize_resource_id(k), v.values.clone());
            }
        }
        let environment_registry = Arc::new(
            crate::world::environment::datapack::EnvironmentRegistry::from_datapack_manager(
                self,
                &timeline_tags,
            ),
        );

        let new_snapshot = Arc::new(DatapackSnapshot {
            loaded_packs: loaded_packs_vec,
            functions: share_function_bodies(all_functions),
            function_tags: all_function_tags,
            test_instances: all_test_instances,
            context_int_providers: all_context_int_providers,
            context_float_providers: all_context_float_providers,
            loot_tables: all_loot_tables,
            trade_registry: all_trade_registry,
            advancements: all_advancements,
            predicates: all_predicates,
            item_modifiers: all_item_modifiers,
            slot_sources: all_slot_sources,
            tags: resolved_tags.dynamic_tags,
            runtime_tags: runtime_tag_snapshot,
            vanilla_filter,
            environment_registry,
        });

        // Atomic publication across runtime tags, runtime registries, recipes, worldgen, and datapack snapshot.
        lodatium_data::tag_runtime::set_runtime_tags(publish_snapshot);
        match runtime_registries::build_runtime_registry_snapshot(&self.dynamic_registry_manager) {
            Some(snapshot) => lodatium_data::registry_runtime::publish(snapshot),
            None => lodatium_data::registry_runtime::clear(),
        }
        if !strict_validation {
            let worldgen_snapshot = build_worldgen_snapshot_from_packs(
                &new_snapshot.loaded_packs,
                &self.dynamic_registry_manager,
            );
            lodatium_command::argument_types::resource_or_tag::replace_custom_structures(
                worldgen_snapshot
                    .compiled_structures
                    .keys()
                    .map(String::as_str),
            );
            lodatium_world::generation::datapack_worldgen::set_datapack_worldgen(worldgen_snapshot);
        }
        recipe_manager.apply_snapshot(recipe_snapshot);
        self.snapshot.store(new_snapshot);

        Ok(())
    }

    #[must_use]
    pub fn environment_registry(
        &self,
    ) -> Arc<crate::world::environment::datapack::EnvironmentRegistry> {
        Arc::clone(&self.snapshot.load().environment_registry)
    }

    #[must_use]
    pub fn get_predicate(&self, id: &str) -> Option<serde_json::Value> {
        let full_id = normalize_resource_id(id);
        let snap = self.snapshot.load();
        if let Some(val) = snap
            .predicates
            .get(&full_id)
            .or_else(|| snap.predicates.get(id))
        {
            return Some(val.clone());
        }
        if snap
            .vanilla_filter
            .is_vanilla_entry_suppressed("predicate", &full_id)
        {
            return None;
        }
        lodatium_data::loot_table::get_loot_predicate(&full_id)
            .or_else(|| lodatium_data::loot_table::get_loot_predicate(id))
            .cloned()
    }

    #[must_use]
    pub fn get_predicate_ids(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.predicates.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn get_item_modifier(&self, id: &str) -> Option<serde_json::Value> {
        let snap = self.snapshot.load();
        let full_id = normalize_resource_id(id);
        snap.item_modifiers
            .get(&full_id)
            .or_else(|| snap.item_modifiers.get(id))
            .cloned()
    }

    #[must_use]
    pub fn get_item_modifier_ids(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.item_modifiers.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn get_slot_source(&self, id: &str) -> Option<serde_json::Value> {
        let snap = self.snapshot.load();
        let full_id = normalize_resource_id(id);
        snap.slot_sources
            .get(&full_id)
            .or_else(|| snap.slot_sources.get(id))
            .cloned()
    }

    #[must_use]
    pub fn get_slot_source_ids(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.slot_sources.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn get_tag_values(&self, category: &str, tag_id: &str) -> Option<Vec<String>> {
        let raw_cat = category.strip_prefix("minecraft:").unwrap_or(category);
        let canonical_cat = tag_loader::canonical_tag_category(raw_cat);
        let clean_tag = tag_id.strip_prefix('#').unwrap_or(tag_id);
        let full_id = normalize_resource_id(clean_tag);
        let snap = self.snapshot.load();
        if let Some(cat_map) = snap.tags.get(canonical_cat) {
            return cat_map
                .get(&full_id)
                .or_else(|| cat_map.get(clean_tag))
                .map(|e| e.values.clone());
        }
        if snap
            .vanilla_filter
            .is_vanilla_tag_suppressed(canonical_cat, &full_id)
        {
            return None;
        }
        let key = lodatium_data::tag::RegistryKey::from_string(canonical_cat)?;
        let values = lodatium_data::tag::get_tag_values(key, &full_id)
            .or_else(|| lodatium_data::tag::get_tag_values(key, clean_tag))?;
        Some(values.iter().map(|v| normalize_resource_id(v)).collect())
    }

    #[must_use]
    pub fn get_tags_for_category(&self, category: &str) -> HashMap<String, Vec<String>> {
        let raw_cat = category.strip_prefix("minecraft:").unwrap_or(category);
        let canonical_cat = tag_loader::canonical_tag_category(raw_cat);
        let snap = self.snapshot.load();
        if let Some(cat_map) = snap.tags.get(canonical_cat) {
            return cat_map
                .iter()
                .map(|(k, v)| (k.clone(), v.values.clone()))
                .collect();
        }
        if snap.vanilla_filter.vanilla_disabled {
            return HashMap::new();
        }
        let Some(key) = lodatium_data::tag::RegistryKey::from_string(canonical_cat) else {
            return HashMap::new();
        };
        lodatium_data::tag::get_latest_map(key)
            .entries()
            .filter_map(|(&tag_id, &static_tag)| {
                let full_id = normalize_resource_id(tag_id);
                if snap
                    .vanilla_filter
                    .is_vanilla_tag_suppressed(canonical_cat, &full_id)
                {
                    return None;
                }
                let values = static_tag
                    .0
                    .iter()
                    .map(|v| normalize_resource_id(v))
                    .collect();
                Some((full_id, values))
            })
            .collect()
    }

    #[must_use]
    pub fn get_runtime_tag_snapshot(&self) -> Arc<RuntimeTagSnapshot> {
        Arc::clone(&self.snapshot.load().runtime_tags)
    }

    #[must_use]
    pub fn get_vanilla_filter(&self) -> VanillaResourceFilter {
        self.snapshot.load().vanilla_filter.clone()
    }

    pub fn get_advancement(
        &self,
        id: &str,
    ) -> Option<advancement_loader::DynamicAdvancementDefinition> {
        self.snapshot.load().advancements.get(id).cloned()
    }

    pub fn get_advancement_ids(&self) -> Vec<String> {
        self.snapshot.load().advancements.keys().cloned().collect()
    }

    pub fn get_loaded_packs(&self) -> Vec<LoadedDatapack> {
        self.snapshot.load().loaded_packs.clone()
    }

    pub fn get_functions(&self) -> HashMap<String, Vec<String>> {
        self.snapshot
            .load()
            .functions
            .iter()
            .map(|(name, lines)| (name.clone(), lines.to_vec()))
            .collect()
    }

    pub fn get_test_instance(&self, name: &str) -> Option<TestInstance> {
        self.snapshot.load().test_instances.get(name).cloned()
    }

    pub fn get_test_instance_names(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.test_instances.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn get_context_int_provider(&self, id: &str) -> Option<NbtTag> {
        self.snapshot.load().context_int_providers.get(id).cloned()
    }

    #[must_use]
    pub fn get_context_float_provider(&self, id: &str) -> Option<NbtTag> {
        self.snapshot
            .load()
            .context_float_providers
            .get(id)
            .cloned()
    }

    #[must_use]
    pub fn get_context_int_provider_names(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.context_int_providers.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn get_context_float_provider_names(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.context_float_providers.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn insert_context_int_provider(&self, id: String, tag: NbtTag) {
        self.snapshot.rcu(|snap| {
            let mut next = (**snap).clone();
            next.context_int_providers.insert(id.clone(), tag.clone());
            next
        });
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn insert_context_float_provider(&self, id: String, tag: NbtTag) {
        self.snapshot.rcu(|snap| {
            let mut next = (**snap).clone();
            next.context_float_providers.insert(id.clone(), tag.clone());
            next
        });
    }

    #[must_use]
    pub fn get_loot_table(&self, key: &str) -> Option<LootTableHandle> {
        let full_key = normalize_resource_id(key);
        let snap = self.snapshot.load();

        if let Some(table) = snap
            .loot_tables
            .get(&full_key)
            .or_else(|| snap.loot_tables.get(key))
        {
            return Some(LootTableHandle::Dynamic(table.clone()));
        }

        if snap
            .vanilla_filter
            .is_vanilla_entry_suppressed("loot_table", &full_key)
        {
            return None;
        }

        lodatium_data::loot_table::get_loot_table(key)
            .or_else(|| lodatium_data::loot_table::get_loot_table(&full_key))
            .map(LootTableHandle::Static)
    }

    #[must_use]
    pub fn get_loot_table_names(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names: Vec<_> = snap.loot_tables.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn insert_loot_table(&self, key: String, table: Arc<DynamicLootTable>) {
        self.snapshot.rcu(|snap| {
            let mut next = (**snap).clone();
            next.loot_tables.insert(key.clone(), Arc::clone(&table));
            next
        });
    }

    pub fn remove_loot_table(&self, key: &str) {
        self.snapshot.rcu(|snap| {
            let mut next = (**snap).clone();
            next.loot_tables.remove(key);
            next
        });
    }

    #[cfg(test)]
    #[allow(clippy::needless_pass_by_value)]
    pub(crate) fn insert_function_for_test(&self, id: String, lines: Vec<String>) {
        let lines: Arc<[String]> = lines.into();
        self.snapshot.rcu(|snap| {
            let mut next = (**snap).clone();
            next.functions.insert(id.clone(), Arc::clone(&lines));
            next
        });
    }

    #[cfg(test)]
    #[allow(clippy::needless_pass_by_value)]
    pub(crate) fn insert_function_tag_for_test(&self, id: String, entries: Vec<String>) {
        self.snapshot.rcu(|snap| {
            let mut next = (**snap).clone();
            next.function_tags.insert(id.clone(), entries.clone());
            next
        });
    }

    #[must_use]
    pub fn get_damage_type(&self, id: &str) -> Option<DamageType> {
        let guard = self
            .damage_types
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let full_id = if id.contains(':') {
            id.to_string()
        } else {
            format!("minecraft:{id}")
        };
        guard
            .get(&full_id)
            .or_else(|| guard.get(id))
            .map(|e| e.damage_type)
    }

    #[must_use]
    pub fn get_damage_type_names(&self) -> Vec<String> {
        let guard = self
            .damage_types
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut names: Vec<_> = guard.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn get_damage_type_registry_map(&self) -> HashMap<String, DamageTypeEntry> {
        self.damage_types
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn get_all_damage_type_registry_entries(&self) -> Vec<RegistryEntryData> {
        let guard = self
            .damage_types
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entries: Vec<RegistryEntryData> = guard
            .values()
            .map(DamageTypeEntry::to_registry_entry)
            .collect();
        entries.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
        entries
    }

    #[must_use]
    pub fn merge_damage_type_entries(
        &self,
        vanilla_entries: &[RegistryEntryData],
    ) -> Vec<RegistryEntryData> {
        let guard = self
            .damage_types
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        merge_damage_type_entries(vanilla_entries, &guard)
    }

    #[must_use]
    pub fn merge_registry_entries(
        &self,
        registry_id: &str,
        vanilla_entries: &[RegistryEntryData],
    ) -> Vec<RegistryEntryData> {
        let guard = self
            .dynamic_registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let custom = guard
            .get(registry_id)
            .or_else(|| guard.get(&format!("minecraft:{registry_id}")))
            .or_else(|| {
                registry_id
                    .strip_prefix("minecraft:")
                    .and_then(|r| guard.get(r))
            });
        custom.map_or_else(
            || vanilla_entries.iter().map(clone_registry_entry).collect(),
            |custom| {
                dynamic_registry_loader::merge_dynamic_registry_entries(vanilla_entries, custom)
            },
        )
    }

    #[must_use]
    pub fn get_custom_registry_entry(
        &self,
        registry_id: &str,
        entry_id: &str,
    ) -> Option<RegistryEntryData> {
        let guard = self
            .dynamic_registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let custom_map = guard
            .get(registry_id)
            .or_else(|| guard.get(&format!("minecraft:{registry_id}")))
            .or_else(|| {
                registry_id
                    .strip_prefix("minecraft:")
                    .and_then(|r| guard.get(r))
            })?;
        custom_map.get(entry_id).map(clone_registry_entry)
    }

    #[must_use]
    pub fn get_custom_registry_entries(&self, registry_id: &str) -> Vec<RegistryEntryData> {
        let guard = self
            .dynamic_registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let custom_map = guard
            .get(registry_id)
            .or_else(|| guard.get(&format!("minecraft:{registry_id}")))
            .or_else(|| {
                registry_id
                    .strip_prefix("minecraft:")
                    .and_then(|r| guard.get(r))
            });
        custom_map.map_or_else(Vec::new, |entries| {
            let mut list: Vec<_> = entries.values().map(clone_registry_entry).collect();
            list.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
            list
        })
    }

    /// Applies datapack generator overrides to vanilla dimensions and registers any custom
    /// datapack dimensions (`data/<ns>/dimension/<name>.json`).
    pub(crate) fn resolve_dimensions(
        mut dimensions: Dimensions,
        mut dimension_definitions: HashMap<String, serde_json::Value>,
        enabled: &[lodatium_data::dimension::Dimension],
    ) -> Result<Dimensions, WorldInfoError> {
        let mut enabled_ids: std::collections::HashSet<&str> =
            enabled.iter().map(|d| d.minecraft_name).collect();

        // 1. Apply overrides for enabled vanilla dimensions (both `minecraft:flat` and `minecraft:noise`).
        for dimension in enabled {
            let id = dimension.minecraft_name;
            let Some(definition) = dimension_definitions.remove(id) else {
                continue;
            };
            let invalid = |message| {
                WorldInfoError::DeserializationError(format!(
                    "Datapack dimension '{id}': {message}"
                ))
            };
            let resolved: lodatium_world::world_info::Dimension =
                serde_json::from_value(definition).map_err(|error| invalid(error.to_string()))?;

            match resolved.generator.generator_type.as_str() {
                "minecraft:flat" => {
                    if resolved
                        .generator
                        .settings
                        .as_ref()
                        .and_then(GeneratorSettings::as_flat_settings)
                        .is_none()
                    {
                        return Err(invalid("expected valid minecraft:flat settings".to_owned()));
                    }
                    dimensions.insert(id.to_owned(), resolved);
                }
                "minecraft:noise" | "minecraft:debug" => {
                    dimensions.insert(id.to_owned(), resolved);
                }
                other => {
                    warn!(
                        "Ignoring unsupported generator type '{other}' in datapack dimension '{id}'"
                    );
                }
            }
        }

        // 2. Register any custom datapack dimensions (e.g. `custom:aether`, skipping disabled
        // vanilla dimensions like `minecraft:the_nether` when `allow_nether = false`).
        for (id, definition) in dimension_definitions {
            if matches!(
                id.as_str(),
                "minecraft:overworld" | "minecraft:the_nether" | "minecraft:the_end"
            ) && !enabled_ids.contains(id.as_str())
            {
                continue;
            }
            match serde_json::from_value::<lodatium_world::world_info::Dimension>(definition) {
                Ok(resolved) => {
                    if resolved.generator.generator_type == "minecraft:flat"
                        && resolved
                            .generator
                            .settings
                            .as_ref()
                            .and_then(GeneratorSettings::as_flat_settings)
                            .is_none()
                    {
                        warn!("Skipping custom datapack dimension '{id}': invalid flat settings");
                        continue;
                    }
                    dimensions.insert(id, resolved);
                }
                Err(error) => {
                    warn!("Skipping invalid custom datapack dimension '{id}': {error}");
                }
            }
        }
        enabled_ids.clear();

        Ok(dimensions)
    }

    #[must_use]
    pub fn get_dynamic_registry_ids(&self) -> Vec<String> {
        let guard = self
            .dynamic_registries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut ids: Vec<_> = guard.keys().cloned().collect();
        ids.sort();
        ids
    }

    #[must_use]
    pub fn get_dynamic_registry_raw_id(&self, registry_id: &str, entry_id: &str) -> Option<u32> {
        self.dynamic_registry_manager
            .get_raw_id(registry_id, entry_id)
    }

    #[must_use]
    pub fn get_dynamic_registry_entry_id(&self, registry_id: &str, raw_id: u32) -> Option<String> {
        self.dynamic_registry_manager
            .get_entry_id(registry_id, raw_id)
    }

    #[must_use]
    pub fn get_dynamic_registry_entry_data(
        &self,
        registry_id: &str,
        entry_id: &str,
    ) -> Option<Box<[u8]>> {
        self.dynamic_registry_manager
            .get_entry_data(registry_id, entry_id)
    }

    #[must_use]
    pub fn get_dynamic_registry_entries(&self, registry_id: &str) -> Vec<RegistryEntryData> {
        self.dynamic_registry_manager
            .get_registry_entries(registry_id)
    }

    pub fn register_dynamic_registry_entry(
        &self,
        registry_id: &str,
        entry_id: String,
        data: Box<[u8]>,
        max_raw_id: u32,
    ) -> Result<u32, dynamic_registry_manager::RegisterEntryError> {
        self.dynamic_registry_manager
            .register_entry(registry_id, entry_id, data, max_raw_id)
    }

    #[must_use]
    pub fn has_dynamic_registry_entry(&self, registry_id: &str, entry_id: &str) -> bool {
        self.dynamic_registry_manager
            .contains_entry(registry_id, entry_id)
    }

    #[must_use]
    pub fn get_all_synced_registries(&self) -> Vec<lodatium_data::registry::Registry> {
        let mut registries = self
            .dynamic_registry_manager
            .get_synced_registries_for_client();
        if let Some(test_instances) = registries
            .iter_mut()
            .find(|registry| registry.registry_id == "minecraft:test_instance")
        {
            test_instances.registry_entries = self.get_test_instance_registry_entries();
        }
        registries
    }

    /// Returns synced registries tailored to the client's `SKnownPacks` negotiation response,
    /// omitting NBT data for unmodified entries from packs the client confirmed it has locally.
    #[must_use]
    pub fn get_all_synced_registries_for_client(
        &self,
        client_known_packs: &[lodatium_protocol::KnownPack<'_>],
        server_version: &str,
    ) -> Vec<lodatium_data::registry::Registry> {
        let mut registries = self
            .dynamic_registry_manager
            .get_synced_registries_for_client_with_known_packs(client_known_packs, server_version);
        if let Some(test_instances) = registries
            .iter_mut()
            .find(|registry| registry.registry_id == "minecraft:test_instance")
        {
            test_instances.registry_entries = self.get_test_instance_registry_entries();
        }
        registries
    }

    #[must_use]
    pub fn is_in_tag(&self, category: &str, tag_id: &str, entry_id: &str) -> bool {
        let Some(values) = self.get_tag_values(category, tag_id) else {
            return false;
        };
        let full_entry = normalize_resource_id(entry_id);
        let short_entry = full_entry.strip_prefix("minecraft:").unwrap_or(&full_entry);
        values
            .iter()
            .any(|v| v == &full_entry || v == entry_id || v == short_entry)
    }

    #[must_use]
    pub fn get_tag_entries(&self, category: &str, tag_id: &str) -> Option<Vec<String>> {
        self.get_tag_values(category, tag_id)
    }

    #[must_use]
    pub fn get_villager_trade_set(
        &self,
        profession: &str,
        level: i32,
    ) -> Option<DynamicVillagerTradeSet> {
        self.snapshot
            .load()
            .trade_registry
            .get_villager_trade_set(profession, level)
    }

    #[must_use]
    pub fn get_wandering_trader_trade_set(&self, tier: &str) -> Option<DynamicVillagerTradeSet> {
        self.snapshot
            .load()
            .trade_registry
            .get_wandering_trader_trade_set(tier)
    }

    #[must_use]
    pub fn get_trade_set(&self, key: &str) -> Option<DynamicVillagerTradeSet> {
        self.snapshot.load().trade_registry.resolve_trade_set(key)
    }

    /// Returns datapack test instances in the protocol's synced-registry entry format.
    /// The vanilla Test Instance Block renderer resolves required/padding/base rotation
    /// through this registry using the controller's `data.test` resource key.
    pub fn get_test_instance_registry_entries(&self) -> Vec<RegistryEntryData> {
        let snap = self.snapshot.load();
        let mut entries: Vec<_> = snap
            .test_instances
            .iter()
            .map(|(id, instance)| to_registry_entry(id.clone(), instance))
            .collect();
        entries.sort_unstable_by(|left, right| left.entry_id.cmp(&right.entry_id));
        entries
    }

    /// Returns the list of known packs for client configuration / pack synchronization,
    /// matching vanilla's `server.getResourceManager().listPacks().flatMap(p -> p.location().knownPackInfo().stream())`.
    pub fn get_known_packs<'a>(
        &self,
        server: &Server,
        server_version: &'a str,
        loaded_packs: &'a [LoadedDatapack],
    ) -> Vec<lodatium_protocol::KnownPack<'a>> {
        use lodatium_protocol::KnownPack;

        let mut known_packs = Vec::new();
        let enabled_packs = Self::get_enabled_packs(server);

        // 1. Primary vanilla core pack (advertised when `vanilla` pack is enabled)
        if enabled_packs
            .iter()
            .any(|pack| pack == DEFAULT_ENABLED_DATA_PACK)
        {
            known_packs.push(KnownPack {
                namespace: "minecraft",
                id: "core",
                version: server_version,
            });
        }

        // 2. Built-in feature packs that are enabled, vanilla `KnownPack.vanilla(id)`
        for pack_name in &enabled_packs {
            let Some(feature_pack) = loaded_packs
                .iter()
                .find(|pack| pack.id == *pack_name && !pack.id.starts_with("file/"))
            else {
                continue;
            };
            let pack = KnownPack {
                namespace: "minecraft",
                id: &feature_pack.id,
                version: server_version,
            };
            if !known_packs
                .iter()
                .any(|p| p.namespace == pack.namespace && p.id == pack.id)
            {
                known_packs.push(pack);
            }
        }

        // 3. Loaded packs with known_pack info from pack.mcmeta
        for pack in loaded_packs {
            for kp in &pack.known_packs {
                let p = KnownPack {
                    namespace: &kp.namespace,
                    id: &kp.id,
                    version: &kp.version,
                };
                if !known_packs.iter().any(|existing| {
                    existing.namespace == p.namespace
                        && existing.id == p.id
                        && existing.version == p.version
                }) {
                    known_packs.push(p);
                }
            }
        }

        known_packs
    }

    /// Vanilla `WorldDataConfiguration.enabledFeatures`: fixed when the world loads.
    #[must_use]
    pub fn get_enabled_features(server: &Server) -> Vec<&'static str> {
        server
            .level_info
            .load()
            .enabled_features
            .iter()
            .filter_map(|feature| feature_flags::ALL.iter().find(|flag| **flag == feature))
            .copied()
            .collect()
    }

    #[must_use]
    pub fn is_feature_enabled(server: &Server, feature: &str) -> bool {
        server.level_info.load().is_feature_enabled(feature)
    }

    /// The flags `pack` requests that this world doesn't have; vanilla won't enable it then.
    /// `None` when vanilla can't read the pack at all.
    #[must_use]
    pub fn missing_features(server: &Server, pack: &str) -> Option<Vec<&'static str>> {
        if Self::is_embedded_pack(pack) {
            return Some(Vec::new());
        }
        let available = available_packs(&server.basic_config.get_world_path(), false);
        let pack = available.iter().find(|available| available.id == pack)?;
        Some(missing_flags(
            &pack.requested_features,
            &server.level_info.load().enabled_features,
        ))
    }

    /// Vanilla `DataPackCommand.getPack`: a feature pack that requests flags can't be disabled.
    #[must_use]
    pub fn is_feature_pack(pack: &str) -> bool {
        feature_packs().iter().any(|feature_pack| {
            feature_pack.id == pack && !feature_pack.requested_features.is_empty()
        })
    }

    /// Vanilla `MinecraftServer.configurePackRepository`: the packs and features `level` runs
    /// with. A new world allows every feature, an existing one only the features it was saved
    /// with, which it also keeps.
    pub fn configure_world_packs(world_path: &Path, level: &mut LevelData, new_world: bool) {
        let available = available_packs(world_path, true);
        let legacy = !new_world && level.enabled_features_missing;
        if legacy {
            enable_legacy_pack_features(level, &available);
        }
        let saved: Vec<&'static str> = level
            .enabled_features
            .iter()
            .filter_map(|feature| {
                let flag = feature_flags::ALL.iter().find(|flag| **flag == feature);
                if flag.is_none() {
                    warn!("Unknown feature flag: {feature}");
                }
                flag.copied()
            })
            .collect();
        let allowed: Vec<&'static str> = if new_world {
            feature_flags::ALL.to_vec()
        } else {
            saved.clone()
        };
        let forced = if new_world { Vec::new() } else { saved };

        let features_of = |id: &str| {
            available
                .iter()
                .find(|pack| pack.id == id)
                .map(|pack| pack.requested_features.as_slice())
        };
        let mut selected: Vec<String> = Vec::new();
        for id in &level.data_packs.enabled {
            if selected.contains(id) {
                continue;
            }
            if features_of(id).is_some() {
                selected.push(id.clone());
            } else if let Some(pack) = legacy_feature_pack(id, &available).filter(|_| legacy) {
                // Takes the alias's place, so the pack keeps its load order.
                if !selected.contains(&pack.id) {
                    info!("Using feature pack {} for data pack {id}", pack.id);
                    selected.push(pack.id.clone());
                }
            } else if !Self::is_embedded_pack(id) {
                warn!("Missing data pack {id}");
            }
        }
        for pack in &available {
            let id = &pack.id;
            if level.data_packs.disabled.contains(id) {
                continue;
            }
            let is_selected = selected.contains(id);
            let missing = missing_flags(&pack.requested_features, &allowed);
            if !is_selected && pack.source.should_add_automatically() {
                if missing.is_empty() {
                    info!("Found new data pack {id}, loading it automatically");
                    selected.push(id.clone());
                } else {
                    info!(
                        "Found new data pack {id}, but can't load it due to missing features {}",
                        missing.join(", ")
                    );
                }
            }
            if is_selected && !missing.is_empty() {
                warn!(
                    "Pack {id} requires features {} that are not enabled for this world, disabling pack.",
                    missing.join(", ")
                );
                selected.retain(|pack| pack != id);
            }
        }
        if selected.is_empty() {
            info!("No datapacks selected, forcing vanilla");
            selected.push(DEFAULT_ENABLED_DATA_PACK.to_owned());
        }

        enable_forced_feature_packs(&mut selected, &forced, &available);

        let mut features = vec![feature_flags::VANILLA];
        for feature in selected
            .iter()
            .filter_map(|id| features_of(id))
            .flatten()
            .chain(&forced)
        {
            if !features.contains(feature) {
                features.push(feature);
            }
        }
        // Vanilla `getSelectedPacks` with `disableInactive`.
        let disabled = available
            .iter()
            .map(|pack| &pack.id)
            .filter(|id| !selected.contains(id))
            .chain(unreadable_disabled_zips(world_path, level, &available))
            .cloned()
            .collect();
        level.data_packs.disabled = disabled;
        level.data_packs.enabled = selected;
        level.enabled_features = features.into_iter().map(str::to_owned).collect();
    }

    /// Loads a Java Edition structure NBT from generated data or enabled datapacks.
    ///
    /// Structure identifiers are resource locations such as
    /// `minecraft:village/plains/houses/plains_small_house_1`. Both the current
    /// `structure` directory and the legacy `structures` directory are checked.
    pub async fn load_structure(
        &self,
        world_path: &Path,
        resource_location: &str,
    ) -> Result<NbtCompound, String> {
        let (namespace, path) = parse_structure_resource_location(resource_location)?;
        let generated_root = world_path.join("generated");
        let snap = self.snapshot.load();
        let pack_layers: Vec<PackLayer> = snap
            .loaded_packs
            .iter()
            .map(|pack| {
                let mut roots = vec![pack.root_path.clone()];
                roots.extend(pack.overlay_roots.iter().cloned());
                PackLayer {
                    id: pack.id.clone(),
                    name: pack.name.clone(),
                    base_root: pack.root_path.clone(),
                    roots,
                    filters: pack.filters.clone(),
                }
            })
            .collect();
        let vanilla_filter = snap.vanilla_filter.clone();
        let namespace = namespace.to_string();
        let path = path.to_string();
        let resource_location = resource_location.to_string();

        tokio::task::spawn_blocking(move || {
            let candidate = generated_root
                .join(&namespace)
                .join("structure")
                .join(format!("{path}.nbt"));
            if candidate.is_file() {
                let display_path = candidate.display();
                let file = fs::File::open(&candidate).map_err(|error| {
                    format!("Failed to open structure '{display_path}': {error}")
                })?;
                return read_gzip_compound_tag(file).map_err(|error| {
                    format!("Failed to parse structure '{display_path}': {error}")
                });
            }
            // Runtime datapacks (with overlays and filter.block) override embedded resources.
            for structure_dir in ["structure", "structures"] {
                let rel = format!("{structure_dir}/{path}.nbt");
                if let Some(candidate) = find_highest_priority_file(&pack_layers, &namespace, &rel) {
                    let display_path = candidate.display();
                    let file = fs::File::open(&candidate).map_err(|error| {
                        format!("Failed to open structure '{display_path}': {error}")
                    })?;

                    return read_gzip_compound_tag(file).map_err(|error| {
                        format!("Failed to parse structure '{display_path}': {error}")
                    });
                }
            }

            // Fall back to compile-time embedded structures unless suppressed by a higher pack's filter.
            let structure_rel = format!("structure/{path}.nbt");
            if !vanilla_filter.is_suppressed(&namespace, &structure_rel) {
                let structure_id = format!("{namespace}:{path}");
                if let Some(template) =
                    lodatium_world::generation::structure::template::get_template(&structure_id)
                {
                    return Ok(template.save());
                }
            }

            Err(format!(
                "Structure '{resource_location}' was not found in any enabled datapack or embedded resources"
            ))
        })
        .await
        .map_err(|error| format!("Structure loader task failed: {error}"))?
    }

    /// Saves a structure NBT under the world's generated data directory.
    pub async fn save_generated_structure(
        &self,
        world_path: &Path,
        resource_location: &str,
        structure: NbtCompound,
    ) -> Result<PathBuf, String> {
        let (namespace, path) = parse_structure_resource_location(resource_location)?;
        let file_path = world_path
            .join("generated")
            .join(namespace)
            .join("structure")
            .join(format!("{path}.nbt"));
        tokio::task::spawn_blocking(move || {
            let parent = file_path
                .parent()
                .ok_or_else(|| "Structure has no parent directory".to_string())?;
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            let bytes = lodatium_nbt::nbt_compress::write_gzip_compound_tag_to_bytes(structure)
                .map_err(|error| error.to_string())?;
            fs::write(&file_path, bytes).map_err(|error| error.to_string())?;
            Ok(file_path)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub fn get_function_names(&self) -> Vec<String> {
        let snap = self.snapshot.load();
        let mut names = Vec::with_capacity(snap.functions.len() + snap.function_tags.len());
        names.extend(snap.functions.keys().cloned());
        for tag in snap.function_tags.keys() {
            names.push(format!("#{tag}"));
        }
        names
    }

    /// Returns `true` if `name` refers to a macro function (containing `$` template lines).
    #[must_use]
    pub fn is_macro_function(&self, name: &str) -> bool {
        if name.starts_with('#') {
            return false;
        }
        let snap = self.snapshot.load();
        let normalized = normalize_resource_id(name);
        snap.functions
            .get(&normalized)
            .or_else(|| snap.functions.get(name))
            .is_some_and(|lines| function_loader::is_macro_function(lines))
    }

    /// Runs every line of a function or function tag; also the single place chains are bounded.
    pub fn execute_function(
        &self,
        server: &Arc<Server>,
        source: &CommandSource,
        name: &str,
    ) -> Result<usize, FunctionRunError> {
        self.execute_function_with_args(server, source, name, None)
            .map(|res| res.executed_commands)
    }

    #[inline(never)]
    #[allow(clippy::type_complexity)]
    fn prepare_function_execution(
        &self,
        source: &CommandSource,
        name: &str,
        macro_args: Option<&NbtCompound>,
    ) -> Result<(Vec<Arc<[String]>>, Box<CommandSource>), FunctionRunError> {
        let snap = self.snapshot.load();
        let (functions_to_run, is_tag) = if let Some(tag_name) = name.strip_prefix('#') {
            let normalized = normalize_resource_id(tag_name);
            let Some(fns) = snap
                .function_tags
                .get(&normalized)
                .or_else(|| snap.function_tags.get(tag_name))
            else {
                return Err(FunctionRunError::Unknown(format!(
                    "Unknown function tag: #{tag_name}"
                )));
            };
            (fns.clone(), true)
        } else {
            (vec![normalize_resource_id(name)], false)
        };

        let mut resolved_functions: Vec<(String, Arc<[String]>)> =
            Vec::with_capacity(functions_to_run.len());
        for fn_id in functions_to_run {
            let Some(lines) = snap
                .functions
                .get(&fn_id)
                .or_else(|| snap.functions.get(name))
            else {
                if !is_tag {
                    return Err(FunctionRunError::Unknown(format!(
                        "Unknown function: {fn_id}"
                    )));
                }
                continue;
            };
            resolved_functions.push((fn_id, Arc::clone(lines)));
        }
        drop(snap);

        // Pre-instantiate macro lines before dispatching any command, matching vanilla's
        // `MacroFunction.instantiate` (which errors upfront if an argument is missing).
        let mut instantiated: Vec<Arc<[String]>> = Vec::with_capacity(resolved_functions.len());
        for (fn_id, lines) in resolved_functions {
            if function_loader::is_macro_function(&lines) {
                let Some(args) = macro_args else {
                    return Err(FunctionRunError::MacroArgumentsRequired(format!(
                        "Function '{fn_id}' requires macro arguments"
                    )));
                };
                let mut expanded_lines = Vec::with_capacity(lines.len());
                for line in lines.iter() {
                    if line.starts_with('$') {
                        let expanded =
                            function_loader::expand_macro_line(line, args).map_err(|err| {
                                FunctionRunError::MacroSubstitution(format!(
                                    "Failed to instantiate macro function '{fn_id}': {err}"
                                ))
                            })?;
                        if !expanded.is_empty() && !expanded.starts_with('#') {
                            expanded_lines.push(expanded);
                        }
                    } else {
                        expanded_lines.push(line.clone());
                    }
                }
                instantiated.push(Arc::from(expanded_lines));
            } else {
                instantiated.push(lines);
            }
        }

        // Strip the caller's `command_result_taker` while running inner commands so individual
        // lines don't overwrite the caller's `/execute store` callback (only the function's own
        // final result or `/return` value is reported back to the caller). Every vanilla caller
        // also suppresses the output of the commands inside.
        let inner_source = Box::new(source.clone().with_silent().with_command_result_taker(
            crate::command::context::command_source::ResultValueTaker::new(),
        ));
        Ok((instantiated, inner_source))
    }

    /// Runs a function or function tag with optional macro compound arguments, enforcing
    /// chain depth/command limits and respecting `/return` early termination and return values.
    pub fn execute_function_with_args(
        &self,
        server: &Arc<Server>,
        source: &CommandSource,
        name: &str,
        macro_args: Option<&NbtCompound>,
    ) -> Result<FunctionExecutionResult, FunctionRunError> {
        let Ok(_guard) = FunctionChainGuard::enter() else {
            return Err(FunctionRunError::ChainLimitExceeded);
        };

        let (instantiated, inner_source) =
            self.prepare_function_execution(source, name, macro_args)?;

        let mut total_executed = 0usize;
        let mut last_return: Option<ReturnValue> = None;

        for lines in instantiated {
            if let Some(error) = Self::boundary_limit() {
                return Err(error);
            }
            let frame_guard = FunctionReturnGuard::push();
            for line in lines.iter() {
                if let Some(error) = Self::boundary_limit() {
                    return Err(error);
                }
                if !FunctionChainGuard::count_command() {
                    return Err(FunctionRunError::CommandChainLimitExceeded);
                }
                server
                    .command_dispatcher
                    .load()
                    .handle_command(&inner_source, line);
                total_executed += 1;
                if let Some(error) = Self::boundary_limit() {
                    return Err(error);
                }
                if FunctionReturnGuard::current_returned() {
                    break;
                }
            }
            if let Some(ret) = frame_guard.take_result() {
                last_return = Some(ret);
            }
        }

        Ok(FunctionExecutionResult {
            executed_commands: total_executed,
            return_value: last_return,
        })
    }

    #[cfg(test)]
    fn visit_function_lines(
        &self,
        name: &str,
        mut visit: impl FnMut(&str),
    ) -> Result<usize, FunctionRunError> {
        let snap = self.snapshot.load();
        let (functions_to_run, is_tag) = if let Some(tag_name) = name.strip_prefix('#') {
            let normalized = normalize_resource_id(tag_name);
            let Some(fns) = snap
                .function_tags
                .get(&normalized)
                .or_else(|| snap.function_tags.get(tag_name))
            else {
                return Err(FunctionRunError::Unknown(format!(
                    "Unknown function tag: #{tag_name}"
                )));
            };
            (fns.clone(), true)
        } else {
            (vec![normalize_resource_id(name)], false)
        };

        let mut functions = Vec::with_capacity(functions_to_run.len());
        for fn_id in functions_to_run {
            let Some(lines) = snap
                .functions
                .get(&fn_id)
                .or_else(|| snap.functions.get(name))
            else {
                if !is_tag {
                    return Err(FunctionRunError::Unknown(format!(
                        "Unknown function: {fn_id}"
                    )));
                }
                continue;
            };
            functions.push(Arc::clone(lines));
        }
        drop(snap);

        let mut total_executed = 0;
        for lines in functions {
            if let Some(error) = Self::boundary_limit() {
                return Err(error);
            }
            for line in lines.iter() {
                if let Some(error) = Self::boundary_limit() {
                    return Err(error);
                }
                if !FunctionChainGuard::count_command() {
                    return Err(FunctionRunError::CommandChainLimitExceeded);
                }
                visit(line);
                total_executed += 1;
                if let Some(error) = Self::boundary_limit() {
                    return Err(error);
                }
            }
        }

        Ok(total_executed)
    }

    fn boundary_limit() -> Option<FunctionRunError> {
        if FUNCTION_CHAIN_HIT_COMMAND_LIMIT.with(Cell::get) {
            return Some(FunctionRunError::CommandChainLimitExceeded);
        }
        if FUNCTION_CHAIN_HIT_DEPTH_LIMIT.with(Cell::get) {
            return Some(FunctionRunError::ChainLimitExceeded);
        }
        None
    }

    #[must_use]
    pub fn is_embedded_pack(name: &str) -> bool {
        // `vanilla` is a toggleable built-in pack matching vanilla JE; only internal compile-time
        // test packs (such as `lodatium-unit-test`) are non-disableable embedded packs.
        name != DEFAULT_ENABLED_DATA_PACK
            && lodatium_world::generation::structure::template::all_embedded_datapack_names()
                .contains(&name)
    }

    pub fn get_all_known_packs(server: &Server) -> Vec<String> {
        let mut packs: Vec<String> = Vec::new();
        for pack in available_packs(&server.basic_config.get_world_path(), false) {
            if !packs.contains(&pack.id) {
                packs.push(pack.id);
            }
        }
        for &name in lodatium_world::generation::structure::template::all_embedded_datapack_names()
        {
            if name != DEFAULT_ENABLED_DATA_PACK && !packs.iter().any(|p| p == name) {
                packs.push(name.to_owned());
            }
        }
        packs
    }

    pub fn get_enabled_packs(server: &Server) -> Vec<String> {
        let mut packs: Vec<String> = server.level_info.load().data_packs.enabled.clone();
        for &name in lodatium_world::generation::structure::template::all_embedded_datapack_names()
        {
            if name != DEFAULT_ENABLED_DATA_PACK && !packs.iter().any(|existing| existing == name) {
                packs.push(name.to_owned());
            }
        }
        packs
    }

    pub fn get_available_packs(server: &Server) -> Vec<String> {
        let enabled = Self::get_enabled_packs(server);
        let level_info = server.level_info.load();
        // Vanilla lists only packs this world's features allow.
        available_packs(&server.basic_config.get_world_path(), false)
            .into_iter()
            .filter(|pack| {
                !enabled.contains(&pack.id)
                    && missing_flags(&pack.requested_features, &level_info.enabled_features)
                        .is_empty()
            })
            .map(|pack| pack.id)
            .collect()
    }

    /// Returns all disabled packs (both feature-compatible available packs that are not enabled
    /// and packs explicitly recorded in `DataPacks.Disabled`).
    pub fn get_disabled_packs(server: &Server) -> Vec<String> {
        let enabled = Self::get_enabled_packs(server);
        let mut disabled: Vec<String> = server
            .level_info
            .load()
            .data_packs
            .disabled
            .iter()
            .filter(|id| !enabled.contains(*id))
            .cloned()
            .collect();
        for pack in Self::get_available_packs(server) {
            if !disabled.contains(&pack) {
                disabled.push(pack);
            }
        }
        disabled
    }

    pub fn find_pack_name(server: &Server, input: &str) -> Option<String> {
        Self::resolve_pack_name(&Self::get_all_known_packs(server), input)
    }

    /// The pack `/datapack disable` targets. Vanilla drops a pack that became unreadable from the
    /// selection on reload, but Lodatium keeps it in `DataPacks.Enabled`, so it stays removable.
    pub fn find_pack_to_disable(server: &Server, input: &str) -> Option<String> {
        Self::find_pack_name(server, input)
            .or_else(|| Self::resolve_pack_name(&Self::get_enabled_packs(server), input))
    }

    /// Resolves `input` to one of `known`, also matching a world pack's name without `file/`.
    fn resolve_pack_name(known: &[String], input: &str) -> Option<String> {
        if let Some(p) = known.iter().find(|p| *p == input) {
            return Some(p.clone());
        }
        let file_input = format!("file/{input}");
        if let Some(p) = known.iter().find(|p| **p == file_input) {
            return Some(p.clone());
        }
        if let Some(p) = known
            .iter()
            .find(|p| p.strip_prefix("file/") == Some(input))
        {
            return Some(p.clone());
        }
        None
    }

    pub fn get_pack_info(server: &Server, name_or_id: &str) -> Option<DatapackInfo> {
        let resolved_name = Self::find_pack_name(server, name_or_id)?;
        let enabled_packs = Self::get_enabled_packs(server);
        let loaded = server.datapack_manager.get_loaded_packs();
        Some(Self::pack_info(
            server,
            &resolved_name,
            &enabled_packs,
            &loaded,
        ))
    }

    /// Details of the known pack `resolved_name`.
    fn pack_info(
        server: &Server,
        resolved_name: &str,
        enabled_packs: &[String],
        loaded: &[LoadedDatapack],
    ) -> DatapackInfo {
        let is_enabled = enabled_packs.iter().any(|pack| pack == resolved_name);
        if let Some(pack) = loaded.iter().find(|p| p.id == resolved_name) {
            return DatapackInfo {
                id: pack.id.clone(),
                name: pack.name.clone(),
                description: pack.description.clone(),
                pack_format: pack.pack_format,
                is_enabled,
                recipe_count: pack.recipe_count,
                function_count: pack.function_count,
            };
        }

        let (id, name, description, pack_format) = if resolved_name == "vanilla" {
            (
                "vanilla".to_string(),
                "vanilla".to_string(),
                "The default data pack".to_string(),
                lodatium_data::game_version::DATA_PACK_FORMAT_MAJOR as u32,
            )
        } else if Self::is_embedded_pack(resolved_name) {
            (
                resolved_name.to_owned(),
                resolved_name.to_owned(),
                format!("Embedded datapack: {resolved_name}"),
                lodatium_data::game_version::DATA_PACK_FORMAT_MAJOR as u32,
            )
        } else if let Some(stripped) = resolved_name.strip_prefix("file/") {
            let datapacks_dir = server.basic_config.get_world_path().join("datapacks");
            let mut pack_path = datapacks_dir.join(stripped);
            // A zip pack is read from its extracted copy.
            if pack_path.is_file() {
                pack_path = datapacks_dir.join(zip_pack::CACHE_DIR).join(stripped);
            }
            let (desc, format, _) = read_pack_mcmeta(&pack_path);
            (resolved_name.to_owned(), stripped.to_string(), desc, format)
        } else {
            (
                resolved_name.to_owned(),
                resolved_name.to_owned(),
                format!("Bundled datapack: {resolved_name}"),
                lodatium_data::game_version::DATA_PACK_FORMAT_MAJOR as u32,
            )
        };

        DatapackInfo {
            id,
            name,
            description,
            pack_format,
            is_enabled,
            recipe_count: 0,
            function_count: 0,
        }
    }

    /// Details of `packs`, already resolved ids, without rescanning the packs per entry.
    fn pack_infos(server: &Server, packs: &[String]) -> Vec<DatapackInfo> {
        let enabled_packs = Self::get_enabled_packs(server);
        let loaded = server.datapack_manager.get_loaded_packs();
        packs
            .iter()
            .map(|pack| Self::pack_info(server, pack, &enabled_packs, &loaded))
            .collect()
    }

    pub fn list_all_packs(server: &Server) -> Vec<DatapackInfo> {
        Self::pack_infos(server, &Self::get_all_known_packs(server))
    }

    pub fn list_enabled_packs(server: &Server) -> Vec<DatapackInfo> {
        Self::pack_infos(server, &Self::get_enabled_packs(server))
    }

    pub fn list_available_packs(server: &Server) -> Vec<DatapackInfo> {
        Self::pack_infos(server, &Self::get_available_packs(server))
    }

    pub fn list_disabled_packs(server: &Server) -> Vec<DatapackInfo> {
        Self::pack_infos(server, &Self::get_disabled_packs(server))
    }

    pub fn is_pack_enabled(server: &Server, name: &str) -> bool {
        let Some(resolved) = Self::find_pack_name(server, name) else {
            return false;
        };
        Self::get_enabled_packs(server).contains(&resolved)
    }

    pub fn enable_pack(
        server: &Arc<Server>,
        name: &str,
        position: DatapackEnablePosition,
    ) -> Result<(), String> {
        let Some(resolved_name) = Self::find_pack_name(server, name) else {
            return Err(format!("Unknown datapack '{name}'"));
        };

        let enabled = Self::get_enabled_packs(server);
        if enabled.contains(&resolved_name) {
            return Err(format!("Datapack '{resolved_name}' is already enabled"));
        }
        let Some(missing) = Self::missing_features(server, &resolved_name) else {
            return Err(format!("Unknown datapack '{resolved_name}'"));
        };
        if !missing.is_empty() {
            return Err(no_flags_error(&resolved_name, &missing));
        }

        let previous_packs = server.level_info.load().data_packs.clone();
        let target = resolved_name;
        match position {
            DatapackEnablePosition::First => {
                server.level_info.rcu(|level_info| {
                    let mut new_info = (**level_info).clone();
                    new_info.data_packs.disabled.retain(|p| p != &target);
                    new_info.data_packs.enabled.retain(|p| p != &target);
                    new_info.data_packs.enabled.insert(0, target.clone());
                    new_info
                });
            }
            DatapackEnablePosition::Last => {
                server.level_info.rcu(|level_info| {
                    let mut new_info = (**level_info).clone();
                    new_info.data_packs.disabled.retain(|p| p != &target);
                    new_info.data_packs.enabled.retain(|p| p != &target);
                    new_info.data_packs.enabled.push(target.clone());
                    new_info
                });
            }
            DatapackEnablePosition::Before(existing_name) => {
                let Some(existing_pack) = Self::find_pack_name(server, &existing_name) else {
                    return Err(format!("Unknown existing datapack '{existing_name}'"));
                };
                if !enabled.contains(&existing_pack) {
                    return Err(format!("Datapack '{existing_pack}' is not enabled"));
                }
                server.level_info.rcu(|level_info| {
                    let mut new_info = (**level_info).clone();
                    new_info.data_packs.disabled.retain(|p| p != &target);
                    new_info.data_packs.enabled.retain(|p| p != &target);
                    if let Some(idx) = new_info
                        .data_packs
                        .enabled
                        .iter()
                        .position(|p| p == &existing_pack)
                    {
                        new_info.data_packs.enabled.insert(idx, target.clone());
                    } else {
                        new_info.data_packs.enabled.push(target.clone());
                    }
                    new_info
                });
            }
            DatapackEnablePosition::After(existing_name) => {
                let Some(existing_pack) = Self::find_pack_name(server, &existing_name) else {
                    return Err(format!("Unknown existing datapack '{existing_name}'"));
                };
                if !enabled.contains(&existing_pack) {
                    return Err(format!("Datapack '{existing_pack}' is not enabled"));
                }
                server.level_info.rcu(|level_info| {
                    let mut new_info = (**level_info).clone();
                    new_info.data_packs.disabled.retain(|p| p != &target);
                    new_info.data_packs.enabled.retain(|p| p != &target);
                    if let Some(idx) = new_info
                        .data_packs
                        .enabled
                        .iter()
                        .position(|p| p == &existing_pack)
                    {
                        new_info.data_packs.enabled.insert(idx + 1, target.clone());
                    } else {
                        new_info.data_packs.enabled.push(target.clone());
                    }
                    new_info
                });
            }
        }

        if let Err(err) = server.reload_datapacks_because(server, "plugin") {
            server.level_info.rcu(|level_info| {
                let mut restored = (**level_info).clone();
                restored.data_packs = previous_packs.clone();
                restored
            });
            return Err(err);
        }

        if let Err(err) = server.save_world_info() {
            tracing::error!("Failed to save world info: {err}");
        }
        Ok(())
    }

    pub fn disable_pack(server: &Arc<Server>, name: &str) -> Result<(), String> {
        let Some(target_pack) = Self::find_pack_to_disable(server, name) else {
            return Err(format!("Unknown datapack '{name}'"));
        };

        let enabled = Self::get_enabled_packs(server);
        if !enabled.contains(&target_pack) {
            return Err(format!("Datapack '{target_pack}' is not enabled"));
        }

        if Self::is_embedded_pack(&target_pack) {
            return Err(format!(
                "Cannot disable embedded datapack '{target_pack}' because it is compiled into the server"
            ));
        }
        if Self::is_feature_pack(&target_pack) {
            return Err(format!(
                "Pack '{target_pack}' cannot be disabled, since it is part of an enabled flag!"
            ));
        }
        // Vanilla `DataPackCommand.getPack` checks the flags when disabling too.
        if let Some(missing) = Self::missing_features(server, &target_pack)
            && !missing.is_empty()
        {
            return Err(no_flags_error(&target_pack, &missing));
        }

        let previous_packs = server.level_info.load().data_packs.clone();
        let target = target_pack;
        server.level_info.rcu(|level_info| {
            let mut new_info = (**level_info).clone();
            new_info.data_packs.enabled.retain(|p| p != &target);
            if !new_info.data_packs.disabled.contains(&target) {
                new_info.data_packs.disabled.push(target.clone());
            }
            new_info
        });

        if let Err(err) = server.reload_datapacks_because(server, "plugin") {
            server.level_info.rcu(|level_info| {
                let mut restored = (**level_info).clone();
                restored.data_packs = previous_packs.clone();
                restored
            });
            return Err(err);
        }

        if let Err(err) = server.save_world_info() {
            tracing::error!("Failed to save world info: {err}");
        }
        Ok(())
    }

    pub fn reload(server: &Arc<Server>) -> Result<(), String> {
        server.reload_datapacks_because(server, "plugin")
    }

    pub fn execute_function_from_console(
        server: &Arc<Server>,
        name: &str,
    ) -> Result<usize, String> {
        let source = crate::command::CommandSender::Console.into_source(server);
        server
            .datapack_manager
            .execute_function(server, &source, name)
            .map_err(|error| error.to_string())
    }
}

fn parse_structure_resource_location(resource_location: &str) -> Result<(&str, &str), String> {
    let (namespace, raw_path) = resource_location
        .split_once(':')
        .unwrap_or(("minecraft", resource_location));

    if namespace.is_empty()
        || namespace.bytes().all(|byte| byte == b'.')
        || !namespace.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.')
        })
    {
        return Err(format!(
            "Invalid structure namespace in '{resource_location}'"
        ));
    }

    let path = raw_path.strip_suffix(".nbt").unwrap_or(raw_path);
    if path.is_empty()
        || path
            .split('/')
            .any(|segment| segment.is_empty() || segment.bytes().all(|byte| byte == b'.'))
        || !path.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'_' | b'-' | b'.' | b'/')
        })
    {
        return Err(format!("Invalid structure path in '{resource_location}'"));
    }

    Ok((namespace, path))
}

fn build_damage_type_registry(
    mut all_damage_type_defs: HashMap<String, DamageTypeDefinition>,
) -> DamageTypeRegistry {
    let mut damage_type_registry: DamageTypeRegistry = HashMap::new();
    let mut next_custom_id = 51u8;

    let mut sorted_ids: Vec<String> = all_damage_type_defs.keys().cloned().collect();
    sorted_ids.sort();

    for id in sorted_ids {
        let Some(def) = all_damage_type_defs.remove(&id) else {
            continue;
        };
        let path = id.split_once(':').map_or(id.as_str(), |(_, p)| p);
        let numeric_id = lodatium_data::damage::DamageType::from_name(path)
            .or_else(|| lodatium_data::damage::DamageType::from_name(&id))
            .map_or_else(
                || {
                    let nid = next_custom_id;
                    next_custom_id = next_custom_id.saturating_add(1);
                    nid
                },
                |vanilla_dt| vanilla_dt.id,
            );

        let dt = damage_type_loader::to_damage_type(numeric_id, &def);
        let nbt_data = damage_type_loader::to_registry_nbt_bytes(&def);

        damage_type_registry.insert(
            id.clone(),
            DamageTypeEntry {
                id,
                numeric_id,
                definition: def,
                damage_type: dt,
                nbt_data,
            },
        );
    }

    damage_type_registry
}

fn register_command_damage_types(registry: &DamageTypeRegistry) {
    let mut names: Vec<_> = registry.keys().cloned().collect();
    names.sort();
    let mut static_map: HashMap<String, &'static DamageType> = HashMap::new();
    for id in &names {
        let path = id.split_once(':').map_or(id.as_str(), |(_, p)| p);
        let damage_type = Box::leak(Box::new(registry[id].damage_type));
        static_map.insert(id.clone(), damage_type);
        static_map.insert(path.to_string(), damage_type);
    }

    lodatium_command::argument_types::resource::register_dynamic_damage_types(
        Box::new(move |req_id: &str| static_map.get(req_id).copied()),
        names,
    );
}

struct PackContentAccumulators<'a> {
    recipes: &'a mut Vec<DynamicRecipe>,
    functions: &'a mut HashMap<String, Vec<String>>,
    test_instances: &'a mut TestInstanceRegistry,
    damage_types: &'a mut HashMap<String, DamageTypeDefinition>,
    context_int_providers: &'a mut ContextProviderRegistry,
    context_float_providers: &'a mut ContextProviderRegistry,
    loot_tables: &'a mut HashMap<String, Arc<DynamicLootTable>>,
    dynamic_registries: &'a mut HashMap<String, HashMap<String, RegistryEntryData>>,
    dimension_definitions: Option<&'a mut HashMap<String, serde_json::Value>>,
    trade_registry: &'a mut TradeRegistry,
    advancements: &'a mut HashMap<String, advancement_loader::DynamicAdvancementDefinition>,
    predicates: &'a mut HashMap<String, serde_json::Value>,
    item_modifiers: &'a mut HashMap<String, serde_json::Value>,
    slot_sources: &'a mut HashMap<String, serde_json::Value>,
    raw_tags: &'a mut HashMap<String, HashMap<String, tag_loader::RawTagDefinition>>,
    load_global_worldgen_caches: bool,
}

impl PackContentAccumulators<'_> {
    /// Suppresses previously loaded lower-priority pack entries matching a higher-priority pack's
    /// `filter.block` rules (vanilla `MultiPackResourceManager` semantics).
    fn apply_filter(&mut self, filters: &[PackFilterPattern]) {
        if filters.is_empty() {
            return;
        }
        self.recipes.retain(|recipe| {
            let Some(id) = recipe.recipe_id() else {
                return true;
            };
            let (ns, path) = split_resource_id(id);
            let rel = format!("recipe/{path}.json");
            !filters.iter().any(|p| p.matches(ns, &rel))
        });
        filter_map_entries(self.functions, filters, "function", "mcfunction");
        filter_map_entries(self.test_instances, filters, "test_instance", "json");
        filter_map_entries(self.damage_types, filters, "damage_type", "json");
        filter_map_entries(
            self.context_int_providers,
            filters,
            "context_int_provider",
            "json",
        );
        filter_map_entries(
            self.context_float_providers,
            filters,
            "context_float_provider",
            "json",
        );
        filter_map_entries(self.loot_tables, filters, "loot_table", "json");
        for (registry_id, entries) in self.dynamic_registries.iter_mut() {
            let reg_dir = registry_id
                .strip_prefix("minecraft:")
                .unwrap_or(registry_id);
            filter_map_entries(entries, filters, reg_dir, "json");
        }
        if let Some(dimensions) = self.dimension_definitions.as_deref_mut() {
            filter_map_entries(dimensions, filters, "dimension", "json");
        }
        filter_map_entries(
            &mut self.trade_registry.trade_sets,
            filters,
            "trade_set",
            "json",
        );
        filter_map_entries(
            &mut self.trade_registry.trades,
            filters,
            "villager_trade",
            "json",
        );
        filter_map_entries(
            &mut self.trade_registry.trade_tags,
            filters,
            "tags/villager_trade",
            "json",
        );
        filter_map_entries(self.advancements, filters, "advancement", "json");
        filter_map_entries(self.predicates, filters, "predicate", "json");
        filter_map_entries(self.item_modifiers, filters, "item_modifier", "json");
        filter_map_entries(self.slot_sources, filters, "slot_source", "json");
        tag_loader::filter_raw_tags(self.raw_tags, filters);
    }
}

#[derive(Default, Clone, Copy)]
struct PackContentCounts {
    recipes: usize,
    functions: usize,
    test_instances: usize,
    damage_types: usize,
    int_providers: usize,
    float_providers: usize,
    loot_tables: usize,
    structures: usize,
    template_pools: usize,
    processor_lists: usize,
    dynamic_registries: usize,
    trade_sets: usize,
    trades: usize,
    trade_tags: usize,
    advancements: usize,
    predicates: usize,
    item_modifiers: usize,
    slot_sources: usize,
    tags: usize,
}

impl PackContentCounts {
    const fn add(&mut self, other: Self) {
        self.recipes += other.recipes;
        self.functions += other.functions;
        self.test_instances += other.test_instances;
        self.damage_types += other.damage_types;
        self.int_providers += other.int_providers;
        self.float_providers += other.float_providers;
        self.loot_tables += other.loot_tables;
        self.structures += other.structures;
        self.template_pools += other.template_pools;
        self.processor_lists += other.processor_lists;
        self.dynamic_registries += other.dynamic_registries;
        self.trade_sets += other.trade_sets;
        self.trades += other.trades;
        self.trade_tags += other.trade_tags;
        self.advancements += other.advancements;
        self.predicates += other.predicates;
        self.item_modifiers += other.item_modifiers;
        self.slot_sources += other.slot_sources;
        self.tags += other.tags;
    }
}

/// The packs in a world's `datapacks` directory by file name, with the folder each is read from.
fn world_pack_dirs(datapacks_dir: &Path) -> Vec<(String, PathBuf)> {
    if !datapacks_dir.is_dir() {
        return Vec::new();
    }
    let entries = match fs::read_dir(datapacks_dir) {
        Ok(entries) => entries,
        Err(error) => {
            warn!(
                "Failed to read datapacks directory '{}': {error}",
                datapacks_dir.display()
            );
            return Vec::new();
        }
    };
    let mut packs = Vec::new();
    let mut zips = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            packs.push((name, path));
        } else if zip_pack::is_zip_name(&name) && path.is_file() {
            zips.push((name, path));
        }
    }
    packs.extend(zip_pack::extract_zip_packs(datapacks_dir, zips));
    packs
}

/// Builds the runtime [`lodatium_world::generation::datapack_worldgen::DatapackWorldgenSnapshot`]
/// from all enabled datapacks (in priority order, including format-compatible overlays and
/// honoring `filter.block` rules) after custom biome raw IDs have been finalized in
/// [`dynamic_registry_manager::DynamicRegistryManager`].
#[allow(clippy::too_many_lines)]
fn build_worldgen_snapshot_from_packs(
    loaded_packs: &[LoadedDatapack],
    registry_manager: &dynamic_registry_manager::DynamicRegistryManager,
) -> lodatium_world::generation::datapack_worldgen::DatapackWorldgenSnapshot {
    use lodatium_world::biome::datapack::DynamicMultiNoiseBiomeSupplier;
    use lodatium_world::generation::datapack_worldgen::{
        DatapackWorldgenSnapshot, parse_biome_json, parse_noise_params_json,
        parse_noise_settings_json,
    };

    let mut snap = DatapackWorldgenSnapshot::default();
    if loaded_packs.is_empty() {
        return snap;
    }

    let mut biome_jsons: HashMap<String, serde_json::Value> = HashMap::new();
    let mut param_list_jsons: HashMap<String, serde_json::Value> = HashMap::new();
    let mut noise_jsons: HashMap<String, serde_json::Value> = HashMap::new();
    let mut noise_settings_jsons: HashMap<String, serde_json::Value> = HashMap::new();

    for pack in loaded_packs {
        if !pack.filters.is_empty() {
            filter_map_entries(&mut biome_jsons, &pack.filters, "worldgen/biome", "json");
            filter_map_entries(
                &mut param_list_jsons,
                &pack.filters,
                "worldgen/multi_noise_biome_source_parameter_list",
                "json",
            );
            filter_map_entries(&mut noise_jsons, &pack.filters, "worldgen/noise", "json");
            filter_map_entries(
                &mut snap.density_functions,
                &pack.filters,
                "worldgen/density_function",
                "json",
            );
            filter_map_entries(
                &mut noise_settings_jsons,
                &pack.filters,
                "worldgen/noise_settings",
                "json",
            );
            for directory in ["worldgen/carver", "worldgen/configured_carver"] {
                filter_map_entries(&mut snap.carvers, &pack.filters, directory, "json");
            }
            filter_map_entries(
                &mut snap.material_rules,
                &pack.filters,
                "worldgen/material_rule",
                "json",
            );
            filter_map_entries(
                &mut snap.material_conditions,
                &pack.filters,
                "worldgen/material_condition",
                "json",
            );
            filter_map_entries(
                &mut snap.configured_features,
                &pack.filters,
                "worldgen/configured_feature",
                "json",
            );
            filter_map_entries(
                &mut snap.configured_features,
                &pack.filters,
                "worldgen/feature",
                "json",
            );
            filter_map_entries(
                &mut snap.block_state_providers,
                &pack.filters,
                "worldgen/block_state_provider",
                "json",
            );
            filter_map_entries(
                &mut snap.placed_features,
                &pack.filters,
                "worldgen/placed_feature",
                "json",
            );
            filter_map_entries(
                &mut snap.structures,
                &pack.filters,
                "worldgen/structure",
                "json",
            );
            filter_map_entries(
                &mut snap.structure_sets,
                &pack.filters,
                "worldgen/structure_set",
                "json",
            );
        }

        let mut roots = vec![pack.root_path.as_path()];
        roots.extend(pack.overlay_roots.iter().map(PathBuf::as_path));
        for root in roots {
            let data_dir = root.join("data");
            let Ok(ns_entries) = fs::read_dir(&data_dir) else {
                continue;
            };
            for ns_entry in ns_entries.flatten() {
                let ns_path = ns_entry.path();
                if !ns_path.is_dir() {
                    continue;
                }
                let ns = ns_entry.file_name().to_string_lossy().to_string();
                let wg_dir = ns_path.join("worldgen");
                if !wg_dir.is_dir() {
                    continue;
                }
                collect_worldgen_json_dir(&ns, &wg_dir.join("biome"), &mut biome_jsons);
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("multi_noise_biome_source_parameter_list"),
                    &mut param_list_jsons,
                );
                collect_worldgen_json_dir(&ns, &wg_dir.join("noise"), &mut noise_jsons);
                for directory in ["configured_carver", "carver"] {
                    collect_worldgen_json_dir(&ns, &wg_dir.join(directory), &mut snap.carvers);
                }
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("density_function"),
                    &mut snap.density_functions,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("noise_settings"),
                    &mut noise_settings_jsons,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("material_rule"),
                    &mut snap.material_rules,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("material_condition"),
                    &mut snap.material_conditions,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("configured_feature"),
                    &mut snap.configured_features,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("feature"),
                    &mut snap.configured_features,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("placed_feature"),
                    &mut snap.placed_features,
                );
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("block_state_provider"),
                    &mut snap.block_state_providers,
                );
                collect_worldgen_json_dir(&ns, &wg_dir.join("structure"), &mut snap.structures);
                collect_worldgen_json_dir(
                    &ns,
                    &wg_dir.join("structure_set"),
                    &mut snap.structure_sets,
                );
            }
        }
    }

    // When any datapack changes terrain data, backfill the vanilla entries it builds on, so
    // references like `minecraft:shift_x` or `minecraft:on_floor` resolve.
    if !snap.density_functions.is_empty()
        || !noise_settings_jsons.is_empty()
        || !noise_jsons.is_empty()
        || !snap.material_rules.is_empty()
        || !snap.material_conditions.is_empty()
    {
        // Built-in dimensions use compiled tables, which a changed vanilla entry does not reach.
        // Reading their settings as data makes them follow it.
        let changes_vanilla = noise_jsons
            .keys()
            .chain(snap.density_functions.keys())
            .chain(snap.material_rules.keys())
            .chain(snap.material_conditions.keys())
            .any(|id| id.starts_with("minecraft:"));
        for (registry, mut vanilla) in bundled::worldgen() {
            if registry == "noise_settings" && !changes_vanilla {
                continue;
            }
            let directory = format!("worldgen/{registry}");
            for pack in loaded_packs {
                filter_map_entries(&mut vanilla, &pack.filters, &directory, "json");
            }
            let entries = match registry {
                "noise" => &mut noise_jsons,
                "density_function" => &mut snap.density_functions,
                "material_rule" => &mut snap.material_rules,
                "noise_settings" => &mut noise_settings_jsons,
                _ => &mut snap.material_conditions,
            };
            for (id, val) in vanilla {
                entries.entry(id).or_insert(val);
            }
        }
    }

    for (id, val) in biome_jsons {
        if let Some(raw_id) = registry_manager
            .get_raw_id("minecraft:worldgen/biome", &id)
            .and_then(|r| u8::try_from(r).ok())
        {
            if let Some(attributes) = val.get("attributes") {
                snap.biome_attributes.insert(raw_id, attributes.clone());
            }
            snap.biomes
                .insert(raw_id, parse_biome_json(raw_id, id, &val));
        }
    }
    for (id, val) in param_list_jsons {
        let Some(biomes_val) = val.get("biomes") else {
            continue;
        };
        match DynamicMultiNoiseBiomeSupplier::from_json_entries(biomes_val) {
            Ok(supplier) => {
                snap.multi_noise_presets.insert(id, Arc::new(supplier));
            }
            Err(error) => warn!("Skipping biome list {id}: {error}"),
        }
    }
    for (id, val) in noise_jsons {
        if let Some(params) = parse_noise_params_json(&val) {
            snap.noises.insert(id, params);
        } else {
            warn!("Skipping noise {id}: its parameters are not valid");
        }
    }
    for (id, val) in noise_settings_jsons {
        match parse_noise_settings_json(id.clone(), &val) {
            Ok(settings) => {
                snap.noise_settings.insert(id, settings);
            }
            Err(error) => warn!("Skipping noise settings {id}: {error}"),
        }
    }
    snap.compile_custom_structures();

    snap
}

fn collect_worldgen_json_dir(
    namespace: &str,
    base_dir: &Path,
    out: &mut HashMap<String, serde_json::Value>,
) {
    if !base_dir.is_dir() {
        return;
    }
    collect_worldgen_json_recursive(namespace, base_dir, base_dir, out);
}

fn collect_worldgen_json_recursive(
    namespace: &str,
    base_dir: &Path,
    current_dir: &Path,
    out: &mut HashMap<String, serde_json::Value>,
) {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_worldgen_json_recursive(namespace, base_dir, &path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            && let Ok(rel_path) = path.strip_prefix(base_dir)
        {
            let mut stem = rel_path.to_string_lossy().to_string();
            if let Some(stripped) = stem.strip_suffix(".json") {
                stem = stripped.to_owned();
            }
            let stem = stem.replace('\\', "/");
            let id = format!("{namespace}:{stem}");
            let parsed = read_json_file(&path)
                .map_err(|error| error.to_string())
                .and_then(|json| serde_json::from_str(&json).map_err(|error| error.to_string()));
            match parsed {
                Ok(json) => {
                    out.insert(id, json);
                }
                Err(error) => warn!("Skipping {}: {error}", path.display()),
            }
        }
    }
}

fn reload_structure_templates(pack_path: &Path) {
    let data_dir = pack_path.join("data");
    let Ok(ns_entries) = fs::read_dir(&data_dir) else {
        return;
    };
    for ns_entry in ns_entries.flatten() {
        let ns_path = ns_entry.path();
        if !ns_path.is_dir() {
            continue;
        }
        let namespace = ns_entry.file_name().to_string_lossy().to_string();
        for st_sub in ["structure", "structures"] {
            let st_dir = ns_path.join(st_sub);
            if st_dir.is_dir() {
                let _ = structure_loader::load_structures_from_dir(&namespace, &st_dir);
            }
        }
    }
}

/// Loads the enabled world and feature packs in `DataPacks.Enabled` order, so a later pack
/// overrides an earlier one like in vanilla `MultiPackResourceManager`, applying `filter.block`
/// rules to lower-priority packs and layering format-compatible `overlays`.
#[allow(clippy::too_many_lines)]
fn load_enabled_packs(
    datapacks_dir: &Path,
    enabled_packs: &[String],
    vanilla_disabled: bool,
    acc: &mut PackContentAccumulators<'_>,
    loaded_packs_vec: &mut Vec<LoadedDatapack>,
    dynamic_registry_known_packs: &mut HashMap<(String, String), Vec<KnownPackData>>,
) -> (VanillaResourceFilter, Option<(String, String)>) {
    let world_packs = world_pack_dirs(datapacks_dir);
    let feature_packs = feature_packs();
    let current_format = current_data_pack_format();
    let vanilla_explicitly_listed = enabled_packs
        .iter()
        .any(|id| id == DEFAULT_ENABLED_DATA_PACK);
    let mut seen_vanilla = !vanilla_explicitly_listed;
    let mut vanilla_filter = VanillaResourceFilter {
        vanilla_disabled,
        patterns_after_vanilla: Vec::new(),
    };
    let mut fatal_meta_error: Option<(String, String)> = None;

    for id in enabled_packs {
        if id == DEFAULT_ENABLED_DATA_PACK {
            seen_vanilla = true;
            continue;
        }
        // Vanilla ids: `minecart_improvements` is a feature pack, `file/minecart_improvements`
        // a world pack.
        let (name, pack_path, kind) = if let Some(name) = id.strip_prefix("file/") {
            let Some((_, path)) = world_packs.iter().find(|(dir, _)| dir == name) else {
                continue;
            };
            (name, path.clone(), "datapack")
        } else if feature_packs.iter().any(|pack| pack.id == *id) {
            match zip_pack::extract_feature_pack(datapacks_dir, id) {
                Ok(path) => (id.as_str(), path, "bundled datapack"),
                Err(error) => {
                    warn!("Skipping data pack {id}: {error}");
                    continue;
                }
            }
        } else {
            continue;
        };

        let meta = match parse_pack_mcmeta(&pack_path) {
            Ok(meta) => meta,
            Err(err) => {
                warn!("Failed to read pack {id} metadata: {err}");
                if fatal_meta_error.is_none() {
                    fatal_meta_error = Some((id.clone(), err.to_string()));
                }
                continue;
            }
        };
        for diag in &meta.diagnostics {
            warn!("Datapack '{id}': {diag}");
        }

        // Apply `filter.block` to lower-priority packs (and vanilla if loaded before this pack).
        if !meta.filter.is_empty() {
            acc.apply_filter(&meta.filter);
            if seen_vanilla {
                vanilla_filter
                    .patterns_after_vanilla
                    .extend(meta.filter.iter().cloned());
            }
        }

        let layer = PackLayer::from_metadata(
            id.clone(),
            name.to_owned(),
            pack_path.clone(),
            &meta,
            current_format,
        );
        let mut pack_known_packs = meta.known_packs.clone();
        if kind == "bundled datapack" {
            let bundled_kp = KnownPackData {
                namespace: "minecraft".to_owned(),
                id: id.clone(),
                version: lodatium_data::packet::CURRENT_MC_VERSION.to_string(),
            };
            if !pack_known_packs.iter().any(|kp| {
                kp.namespace == bundled_kp.namespace
                    && kp.id == bundled_kp.id
                    && kp.version == bundled_kp.version
            }) {
                pack_known_packs.push(bundled_kp);
            }
        }

        let overlay_roots: Vec<PathBuf> = layer.roots.iter().skip(1).cloned().collect();
        let mut counts = PackContentCounts::default();
        let mut pack_dyn: HashMap<String, HashMap<String, RegistryEntryData>> = HashMap::new();
        std::mem::swap(acc.dynamic_registries, &mut pack_dyn);
        for root in &layer.roots {
            let root_counts = load_pack_contents(root, acc);
            counts.add(root_counts);
        }
        std::mem::swap(acc.dynamic_registries, &mut pack_dyn);
        for (reg_id, entries) in pack_dyn {
            let norm_reg = if reg_id.contains(':') {
                reg_id.clone()
            } else {
                format!("minecraft:{reg_id}")
            };
            let target_reg = acc.dynamic_registries.entry(reg_id).or_default();
            for (entry_id, entry_data) in entries {
                let norm_entry = if entry_id.contains(':') {
                    entry_id.clone()
                } else {
                    format!("minecraft:{entry_id}")
                };
                dynamic_registry_known_packs
                    .insert((norm_reg.clone(), norm_entry), pack_known_packs.clone());
                target_reg.insert(entry_id, entry_data);
            }
        }

        info!(
            "Loaded {kind} '{name}' (overlays: {}, filters: {}): {} recipe(s), {} function(s), {} test instance(s), {} damage type(s), {} int provider(s), {} float provider(s), {} loot table(s), {} structure(s), {} template pool(s), {} processor list(s), {} dynamic registry entry/entries, {} trade set(s), {} trade(s), {} advancement(s), {} predicate(s), {} tag(s)",
            overlay_roots.len(),
            meta.filter.len(),
            counts.recipes,
            counts.functions,
            counts.test_instances,
            counts.damage_types,
            counts.int_providers,
            counts.float_providers,
            counts.loot_tables,
            counts.structures,
            counts.template_pools,
            counts.processor_lists,
            counts.dynamic_registries,
            counts.trade_sets,
            counts.trades,
            counts.advancements,
            counts.predicates,
            counts.tags,
        );
        loaded_packs_vec.push(LoadedDatapack {
            id: id.clone(),
            name: name.to_owned(),
            description: meta.description_plain,
            description_component: meta.description,
            pack_format: meta.pack_format,
            format_range: meta.format_range,
            compatibility: meta.compatibility,
            root_path: pack_path,
            overlay_roots,
            filters: meta.filter,
            diagnostics: meta.diagnostics,
            recipe_count: counts.recipes,
            function_count: counts.functions,
            known_packs: meta.known_packs,
        });
    }

    (vanilla_filter, fatal_meta_error)
}

/// Loads recipes, functions, function tags, test instances, damage types, context number providers,
/// and loot tables from a single datapack directory, returning per-pack counts as [`PackContentCounts`].
#[allow(clippy::too_many_lines)]
fn load_pack_contents(
    pack_path: &Path,
    acc: &mut PackContentAccumulators<'_>,
) -> PackContentCounts {
    let data_dir = pack_path.join("data");
    let mut counts = PackContentCounts::default();

    if data_dir.is_dir()
        && let Ok(ns_entries) = fs::read_dir(&data_dir)
    {
        for ns_entry in ns_entries.flatten() {
            let ns_path = ns_entry.path();
            if !ns_path.is_dir() {
                continue;
            }
            let namespace = ns_entry.file_name().to_string_lossy().to_string();

            // Load recipes
            for recipe_sub in ["recipe", "recipes"] {
                let recipe_dir = ns_path.join(recipe_sub);
                if recipe_dir.is_dir() {
                    load_recipes_from_dir(
                        &namespace,
                        &recipe_dir,
                        acc.recipes,
                        &mut counts.recipes,
                    );
                }
            }

            // Load functions
            for fn_sub in ["function", "functions"] {
                let fn_dir = ns_path.join(fn_sub);
                if fn_dir.is_dir() {
                    counts.functions += function_loader::load_functions_from_dir(
                        &namespace,
                        &fn_dir,
                        acc.functions,
                    );
                }
            }

            // Load tags (including function tags and worldgen tags)
            let tags_dir = ns_path.join("tags");
            if tags_dir.is_dir() {
                counts.tags +=
                    tag_loader::load_raw_tags_from_dir(&namespace, &tags_dir, acc.raw_tags);
            }
            // Load game test instances
            let test_instance_dir = ns_path.join("test_instance");
            if test_instance_dir.is_dir() {
                counts.test_instances += load_test_instances_from_dir(
                    &namespace,
                    &test_instance_dir,
                    acc.test_instances,
                );
            }

            // Load damage types
            for dt_sub in ["damage_type", "damage_types"] {
                let dt_dir = ns_path.join(dt_sub);
                if dt_dir.is_dir() {
                    counts.damage_types += damage_type_loader::load_damage_types_from_dir(
                        &namespace,
                        &dt_dir,
                        acc.damage_types,
                    );
                }
            }

            // Load context int providers
            for int_sub in ["context_int_provider", "context_int_providers"] {
                let provider_dir = ns_path.join(int_sub);
                if provider_dir.is_dir() {
                    counts.int_providers +=
                        context_provider_loader::load_context_providers_from_dir(
                            &namespace,
                            &provider_dir,
                            acc.context_int_providers,
                        );
                }
            }

            // Load context float providers
            for float_sub in ["context_float_provider", "context_float_providers"] {
                let provider_dir = ns_path.join(float_sub);
                if provider_dir.is_dir() {
                    counts.float_providers +=
                        context_provider_loader::load_context_providers_from_dir(
                            &namespace,
                            &provider_dir,
                            acc.context_float_providers,
                        );
                }
            }

            // Load loot tables
            for lt_sub in ["loot_table", "loot_tables"] {
                let lt_dir = ns_path.join(lt_sub);
                if lt_dir.is_dir() {
                    counts.loot_tables += loot_table_loader::load_loot_tables_from_dir(
                        &namespace,
                        &lt_dir,
                        acc.loot_tables,
                    );
                }
            }

            // Load advancements
            for adv_sub in ["advancement", "advancements"] {
                let adv_dir = ns_path.join(adv_sub);
                if adv_dir.is_dir() {
                    counts.advancements += advancement_loader::load_advancements_from_dir(
                        &namespace,
                        &adv_dir,
                        acc.advancements,
                    );
                }
            }

            // Load predicates
            for pred_sub in ["predicate", "predicates"] {
                let pred_dir = ns_path.join(pred_sub);
                if pred_dir.is_dir() {
                    counts.predicates += predicate_loader::load_predicates_from_dir(
                        &namespace,
                        &pred_dir,
                        acc.predicates,
                    );
                }
            }

            // Load item modifiers
            for im_sub in ["item_modifier", "item_modifiers"] {
                let im_dir = ns_path.join(im_sub);
                if im_dir.is_dir() {
                    counts.item_modifiers += item_modifier_loader::load_item_modifiers_from_dir(
                        &namespace,
                        &im_dir,
                        acc.item_modifiers,
                    );
                }
            }

            // Load slot sources
            for ss_sub in ["slot_source", "slot_sources"] {
                let ss_dir = ns_path.join(ss_sub);
                if ss_dir.is_dir() {
                    counts.slot_sources += slot_source_loader::load_slot_sources_from_dir(
                        &namespace,
                        &ss_dir,
                        acc.slot_sources,
                    );
                }
            }

            if acc.load_global_worldgen_caches {
                // Load structure templates
                for st_sub in ["structure", "structures"] {
                    let st_dir = ns_path.join(st_sub);
                    if st_dir.is_dir() {
                        counts.structures +=
                            structure_loader::load_structures_from_dir(&namespace, &st_dir);
                    }
                }

                // Load worldgen template pools and processor lists
                let worldgen_dir = ns_path.join("worldgen");
                if worldgen_dir.is_dir() {
                    let pool_dir = worldgen_dir.join("template_pool");
                    if pool_dir.is_dir() {
                        counts.template_pools +=
                            structure_loader::load_template_pools_from_dir(&namespace, &pool_dir);
                    }
                    let proc_dir = worldgen_dir.join("processor_list");
                    if proc_dir.is_dir() {
                        counts.processor_lists +=
                            structure_loader::load_processor_lists_from_dir(&namespace, &proc_dir);
                    }
                }
            }

            // Load dynamic registry entries (wolf_variant, cat_variant, frog_variant, instrument,
            // trim_material, trim_pattern, banner_pattern, decorated_pot_pattern, chat_type, etc.)
            counts.dynamic_registries += dynamic_registry_loader::load_dynamic_registries_from_ns(
                &namespace,
                &ns_path,
                acc.dynamic_registries,
                acc.dimension_definitions.as_deref_mut(),
            );

            // Load trade sets
            for ts_sub in ["trade_set", "trade_sets"] {
                let ts_dir = ns_path.join(ts_sub);
                if ts_dir.is_dir() {
                    counts.trade_sets += trade_loader::load_trade_sets_from_dir(
                        &namespace,
                        &ts_dir,
                        &mut acc.trade_registry.trade_sets,
                    );
                }
            }

            // Load villager trades
            for vt_sub in ["villager_trade", "villager_trades"] {
                let vt_dir = ns_path.join(vt_sub);
                if vt_dir.is_dir() {
                    counts.trades += trade_loader::load_trades_from_dir(
                        &namespace,
                        &vt_dir,
                        &mut acc.trade_registry.trades,
                    );
                }
            }

            // Load villager trade tags
            let tags_dir = ns_path.join("tags");
            if tags_dir.is_dir() {
                for vt_tag_sub in ["villager_trade", "villager_trades"] {
                    let vt_tag_dir = tags_dir.join(vt_tag_sub);
                    if vt_tag_dir.is_dir() {
                        counts.trade_tags += trade_loader::load_trade_tags_from_dir(
                            &namespace,
                            &vt_tag_dir,
                            &mut acc.trade_registry.trade_tags,
                        );
                    }
                }
            }
        }
    }

    counts
}

#[must_use]
pub fn clone_registry_entry(entry: &RegistryEntryData) -> RegistryEntryData {
    RegistryEntryData {
        entry_id: entry.entry_id.clone(),
        data: entry.data.clone(),
    }
}

#[must_use]
pub fn merge_damage_type_entries<S: std::hash::BuildHasher>(
    vanilla_entries: &[RegistryEntryData],
    custom_entries: &HashMap<String, DamageTypeEntry, S>,
) -> Vec<RegistryEntryData> {
    if custom_entries.is_empty() {
        return vanilla_entries.iter().map(clone_registry_entry).collect();
    }

    let mut merged = Vec::with_capacity(vanilla_entries.len() + custom_entries.len());
    let mut overridden = std::collections::HashSet::new();

    for entry in vanilla_entries {
        let full_id = if entry.entry_id.contains(':') {
            entry.entry_id.clone()
        } else {
            format!("minecraft:{}", entry.entry_id)
        };

        if let Some(custom) = custom_entries
            .get(&full_id)
            .or_else(|| custom_entries.get(&entry.entry_id))
        {
            let mut reg_entry = custom.to_registry_entry();
            reg_entry.entry_id.clone_from(&entry.entry_id);
            merged.push(reg_entry);
            overridden.insert(full_id);
            overridden.insert(entry.entry_id.clone());
        } else {
            merged.push(clone_registry_entry(entry));
        }
    }

    let mut sorted_custom: Vec<&DamageTypeEntry> = custom_entries
        .values()
        .filter(|e| !overridden.contains(&e.id))
        .collect();
    sorted_custom.sort_by_key(|e| e.numeric_id);

    for custom in sorted_custom {
        merged.push(custom.to_registry_entry());
    }

    merged
}

fn read_json_file(path: impl AsRef<Path>) -> std::io::Result<String> {
    let mut json = fs::read_to_string(path)?;
    strip_json_bom(&mut json);
    Ok(json)
}

// Gson's `JsonReader` skips one leading byte order mark.
fn strip_json_bom(json: &mut String) {
    if json.starts_with('\u{feff}') {
        json.remove(0);
    }
}

/// Vanilla `PackSource` of the packs a world can select.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PackSource {
    BuiltIn,
    Feature,
    World,
}

impl PackSource {
    const fn should_add_automatically(self) -> bool {
        !matches!(self, Self::Feature)
    }
}

/// A vanilla `Pack` in `PackRepository.available`.
struct AvailablePack {
    id: String,
    source: PackSource,
    requested_features: Vec<&'static str>,
}

/// The flags of `requested` that `allowed` lacks, vanilla `FeatureFlags.printMissingFlags`.
fn missing_flags<S: AsRef<str>>(requested: &[&'static str], allowed: &[S]) -> Vec<&'static str> {
    requested
        .iter()
        .filter(|feature| !allowed.iter().any(|allowed| allowed.as_ref() == **feature))
        .copied()
        .collect()
}

/// The disabled zip packs we can't read. Vanilla would enable one that dropped out of the list.
fn unreadable_disabled_zips<'a>(
    world_path: &'a Path,
    level: &'a LevelData,
    available: &'a [AvailablePack],
) -> impl Iterator<Item = &'a String> {
    level.data_packs.disabled.iter().filter(move |id| {
        !available.iter().any(|pack| pack.id == **id)
            && id.strip_prefix("file/").is_some_and(|name| {
                zip_pack::is_zip_name(name) && world_path.join("datapacks").join(name).is_file()
            })
    })
}

/// Older Lodatium took flags from these pack names without saving `enabled_features`, so a
/// feature pack id, or its `file/` or `minecraft:` alias, in `DataPacks.Enabled` keeps its flags.
fn enable_legacy_pack_features(level: &mut LevelData, available: &[AvailablePack]) {
    for id in &level.data_packs.enabled {
        let name = legacy_pack_name(id);
        // Without the bundled pack, the name maps to its flag like it did in those versions, so
        // the saved flag brings the pack back once it's installed.
        let flags: Vec<&'static str> = legacy_feature_pack(id, available).map_or_else(
            || {
                feature_flags::ALL
                    .iter()
                    .copied()
                    .filter(|flag| flag.strip_prefix("minecraft:") == Some(name))
                    .collect()
            },
            |pack| pack.requested_features.clone(),
        );
        for flag in missing_flags(&flags, &level.enabled_features) {
            info!(
                "Keeping feature {flag} that data pack {id} enabled in an older Lodatium version"
            );
            level.enabled_features.push(flag.to_owned());
        }
    }
}

/// The feature pack name in an older Lodatium pack id.
fn legacy_pack_name(id: &str) -> &str {
    id.strip_prefix("file/")
        .or_else(|| id.strip_prefix("minecraft:"))
        .unwrap_or(id)
}

/// The feature pack an older Lodatium pack id stood for.
fn legacy_feature_pack<'a>(id: &str, available: &'a [AvailablePack]) -> Option<&'a AvailablePack> {
    let name = legacy_pack_name(id);
    available
        .iter()
        .find(|pack| pack.source == PackSource::Feature && pack.id == name)
}

/// Vanilla `MinecraftServer.enableForcedFeaturePacks`: a saved flag no selected pack provides
/// selects the feature pack for it.
fn enable_forced_feature_packs(
    selected: &mut Vec<String>,
    forced: &[&'static str],
    available: &[AvailablePack],
) {
    let provided: Vec<&'static str> = available
        .iter()
        .filter(|pack| selected.contains(&pack.id))
        .flat_map(|pack| pack.requested_features.iter().copied())
        .collect();
    let mut missing = missing_flags(forced, &provided);
    for pack in available
        .iter()
        .filter(|pack| pack.source == PackSource::Feature)
    {
        if missing.is_empty() {
            break;
        }
        let flags = &pack.requested_features;
        if !flags.is_empty()
            && flags.iter().any(|flag| missing.contains(flag))
            && missing_flags(flags, forced).is_empty()
            && !selected.contains(&pack.id)
        {
            info!(
                "Found feature pack ('{}') for requested feature, forcing to enabled",
                pack.id
            );
            selected.push(pack.id.clone());
            missing.retain(|feature| !flags.contains(feature));
        }
    }
}

/// Vanilla `ServerPacksSource` feature packs: the bundled `data/minecraft/datapacks/*`.
fn feature_packs() -> Vec<AvailablePack> {
    bundled::feature_packs()
        .filter_map(|(id, mcmeta)| {
            let mcmeta = str::from_utf8(mcmeta).ok()?;
            Some(AvailablePack {
                id: id.to_owned(),
                source: PackSource::Feature,
                requested_features: parse_pack_mcmeta_str(mcmeta).ok()?.requested_features,
            })
        })
        .collect()
}

/// Every pack a world can select, vanilla `PackRepository.available`, sorted by id like its
/// `TreeMap`. Unreadable ones are left out, with a warning when `warn_unreadable`.
fn available_packs(world_path: &Path, warn_unreadable: bool) -> Vec<AvailablePack> {
    let mut packs = vec![AvailablePack {
        id: DEFAULT_ENABLED_DATA_PACK.to_owned(),
        source: PackSource::BuiltIn,
        requested_features: Vec::new(),
    }];
    packs.extend(feature_packs());
    for (name, path) in world_pack_dirs(&world_path.join("datapacks")) {
        // `PackDetector`: a folder is a pack only with a `pack.mcmeta`.
        if !path.join("pack.mcmeta").is_file() {
            continue;
        }
        let id = format!("file/{name}");
        let requested_features = if warn_unreadable {
            read_pack_features(&id, &path)
        } else {
            mcmeta_features(&path).ok()
        };
        if let Some(requested_features) = requested_features {
            packs.push(AvailablePack {
                id,
                source: PackSource::World,
                requested_features,
            });
        }
    }
    packs.sort_by(|a, b| a.id.cmp(&b.id));
    packs
}

/// Vanilla `commands.datapack.enable.no_flags`, which it uses for disabling as well.
fn no_flags_error(pack: &str, missing: &[&str]) -> String {
    format!(
        "Pack '{pack}' cannot be enabled, since required flags are not enabled in this world: {}!",
        missing.join(", ")
    )
}

/// Reads and validates full `pack.mcmeta`, logging warnings on failure.
fn read_pack_metadata(pack_id: &str, pack_path: &Path) -> Option<pack_meta::PackMetadata> {
    match parse_pack_mcmeta(pack_path) {
        Ok(meta) => Some(meta),
        Err(PackMetaError::Missing) => {
            warn!("Missing metadata in pack {pack_id}");
            None
        }
        Err(PackMetaError::Invalid(error)) => {
            warn!("Failed to read pack {pack_id} metadata: {error}");
            None
        }
        Err(PackMetaError::UnknownFeatures(unknown)) => {
            warn!("Failed to read pack {pack_id} metadata: unknown feature ids {unknown:?}");
            None
        }
    }
}

/// Vanilla `FeatureFlagsMetadataSection` of a `pack.mcmeta`, `None` when vanilla can't load the
/// pack.
fn read_pack_features(pack_id: &str, pack_path: &Path) -> Option<Vec<&'static str>> {
    read_pack_metadata(pack_id, pack_path).map(|meta| meta.requested_features)
}

/// The flags a `pack.mcmeta` requests; no `features` section requests none.
fn mcmeta_features(pack_path: &Path) -> Result<Vec<&'static str>, PackMetaError> {
    parse_pack_mcmeta(pack_path).map(|meta| meta.requested_features)
}

fn read_pack_mcmeta(pack_path: &Path) -> (String, u32, Vec<KnownPackData>) {
    match parse_pack_mcmeta(pack_path) {
        Ok(meta) => (meta.description_plain, meta.pack_format, meta.known_packs),
        Err(_) => (
            String::new(),
            lodatium_data::game_version::DATA_PACK_FORMAT_MAJOR as u32,
            Vec::new(),
        ),
    }
}

fn load_recipes_recursive(
    namespace: &str,
    base_dir: &Path,
    current_dir: &Path,
    all_recipes: &mut Vec<DynamicRecipe>,
    count: &mut usize,
) {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            load_recipes_recursive(namespace, base_dir, &path, all_recipes, count);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            let Ok(relative_path) = path.strip_prefix(base_dir) else {
                continue;
            };

            let recipe_name = relative_path
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/");

            if let Ok(content) = read_json_file(&path)
                && let Some(recipe) = recipe_loader::parse_recipe(namespace, &recipe_name, &content)
            {
                all_recipes.push(recipe);
                *count += 1;
            }
        }
    }
}

fn load_recipes_from_dir(
    namespace: &str,
    dir: &Path,
    all_recipes: &mut Vec<DynamicRecipe>,
    count: &mut usize,
) {
    load_recipes_recursive(namespace, dir, dir, all_recipes, count);
}
/// Vanilla's extracted datapack. The Android test runner copies `assets` beside the test binary.
#[cfg(test)]
pub(crate) fn vanilla_datapack_dir() -> std::path::PathBuf {
    std::env::current_exe()
        .map(|exe| exe.with_file_name("assets").join("datapack"))
        .ok()
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/datapack")
        })
}

#[cfg(test)]
mod tests {
    use super::{
        DatapackManager, FunctionChainGuard, FunctionRunError, MAX_FUNCTION_CHAIN_COMMANDS,
        MAX_FUNCTION_CHAIN_DEPTH, enable_legacy_pack_features,
    };
    use crate::test_support::TestServer;

    #[test]
    fn function_chain_depth_is_bounded_instead_of_recursing_forever() {
        // Unbounded entry is refused instead of overflowing the stack.
        let mut guards = Vec::new();
        let error = loop {
            match FunctionChainGuard::enter() {
                Ok(guard) => guards.push(guard),
                Err(error) => break error,
            }
        };

        assert_eq!(error, FunctionRunError::ChainLimitExceeded);
        assert_eq!(guards.len(), MAX_FUNCTION_CHAIN_DEPTH);
    }

    #[test]
    fn function_chain_depth_is_released_after_a_bounded_chain() {
        // Bounded recursion still completes and releases the depth.
        fn recurse(remaining: usize) -> Result<(), FunctionRunError> {
            if remaining == 0 {
                return Ok(());
            }
            let _guard = FunctionChainGuard::enter()?;
            recurse(remaining - 1)
        }

        recurse(100).expect("bounded recursion must succeed");
        // The depth has to be released again, or later chains would inherit it.
        assert!(FunctionChainGuard::enter().is_ok());
    }

    #[test]
    fn function_chain_commands_are_budgeted_per_chain() {
        // An exhausted budget stops the chain; the next chain starts fresh.
        let manager = DatapackManager::new();
        manager.insert_function_for_test(
            "test:wide".to_string(),
            vec!["say hi".to_string(); MAX_FUNCTION_CHAIN_COMMANDS + 10],
        );

        {
            let _guard = FunctionChainGuard::enter().expect("chain must start");
            let mut visited = 0;
            let error = manager
                .visit_function_lines("test:wide", |_| visited += 1)
                .expect_err("the budget must stop the chain with an error, not ok");
            assert_eq!(error, FunctionRunError::CommandChainLimitExceeded);
            assert_eq!(visited, MAX_FUNCTION_CHAIN_COMMANDS);
        };
        // Guard dropped above, so the budget was reset.
        {
            let _guard = FunctionChainGuard::enter().expect("next chain must start");
            let mut visited = 0;
            let error = manager
                .visit_function_lines("test:wide", |_| visited += 1)
                .expect_err("the budget must stop the chain with an error, not ok");
            assert_eq!(error, FunctionRunError::CommandChainLimitExceeded);
            assert_eq!(visited, MAX_FUNCTION_CHAIN_COMMANDS);
        };
    }

    #[test]
    fn structure_resource_locations_reject_dot_only_components() {
        for name in [
            "..:foo",
            ".:foo",
            "...:foo",
            "minecraft:../foo",
            "minecraft:foo/../bar",
            "minecraft:foo/.../bar",
        ] {
            assert!(
                super::parse_structure_resource_location(name).is_err(),
                "accepted {name}"
            );
        }
        assert_eq!(
            super::parse_structure_resource_location("namespace.with.dots:foo.bar/baz"),
            Ok(("namespace.with.dots", "foo.bar/baz"))
        );
    }

    #[test]
    fn function_dispatch_releases_the_functions_lock() {
        let manager = DatapackManager::new();
        manager.insert_function_for_test(
            "test:reentrant".to_string(),
            vec!["first command".to_string(), "second command".to_string()],
        );

        let mut visited = Vec::new();
        let executed = manager
            .visit_function_lines("test:reentrant", |line| {
                // Reentrant mutation via ArcSwap must never deadlock while dispatching lines.
                manager.insert_function_for_test("test:other".to_string(), vec!["say ok".into()]);
                visited.push(line.to_string());
            })
            .expect("execute function lines");

        assert_eq!(executed, 2);
        assert_eq!(visited, ["first command", "second command"]);
    }

    #[test]
    fn function_resolution_preserves_unknown_errors_and_skips_missing_tag_entries() {
        let manager = DatapackManager::new();
        manager
            .insert_function_for_test("test:known".to_string(), vec!["known command".to_string()]);
        manager.insert_function_tag_for_test(
            "test:mixed".to_string(),
            vec!["test:missing".to_string(), "test:known".to_string()],
        );

        let mut visited = Vec::new();
        let executed = manager
            .visit_function_lines("#test:mixed", |line| visited.push(line.to_string()))
            .expect("execute function tag");
        assert_eq!(executed, 1);
        assert_eq!(visited, ["known command"]);

        assert_eq!(
            manager
                .visit_function_lines("test:missing", |_| {})
                .expect_err("unknown function must fail"),
            FunctionRunError::Unknown("Unknown function: test:missing".to_string())
        );
        assert_eq!(
            manager
                .visit_function_lines("#test:missing", |_| {})
                .expect_err("unknown function tag must fail"),
            FunctionRunError::Unknown("Unknown function tag: #test:missing".to_string())
        );
    }

    fn disposable_server() -> TestServer {
        TestServer::start(async |dir| Ok(test_server(dir.path()).await)).expect("test server")
    }

    static SERVER_TEST_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
        std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

    async fn test_server(world_dir: &std::path::Path) -> std::sync::Arc<crate::server::Server> {
        use lodatium_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
        use lodatium_util::world_seed::Seed;

        let basic_config = BasicConfiguration {
            seed: Seed(123),
            default_level_name: world_dir.to_string_lossy().into_owned(),
            allow_nether: false,
            allow_end: false,
            ..BasicConfiguration::default()
        };
        let advanced_config = {
            let mut advanced_config = AdvancedConfiguration::default();
            // Keep the test offline; the defaults would fetch keys and telemetry.
            advanced_config.networking.bedrock.online_mode = false;
            advanced_config.networking.bedrock.authentication.enabled = false;
            advanced_config
        };
        let vanilla_data = crate::data::VanillaData {
            banned_ip_list: std::sync::RwLock::new(crate::data::banned_ip::BannedIpList::default()),
            banned_player_list: std::sync::RwLock::new(
                crate::data::banned_player::BannedPlayerList::default(),
            ),
            operator_config: std::sync::RwLock::new(crate::data::op::OperatorConfig::default()),
            user_cache: std::sync::RwLock::new(crate::data::usercache::UserCache::default()),
            whitelist_config: std::sync::RwLock::new(
                crate::data::whitelist::WhitelistConfig::default(),
            ),
        };
        let telemetry_config = TelemetryConfig {
            enabled: false,
            ..TelemetryConfig::default()
        };
        crate::server::Server::new(
            basic_config,
            advanced_config,
            telemetry_config,
            vanilla_data,
            Vec::new(),
        )
        .await
        .expect("the test server must start")
    }

    #[test]
    fn noise_datapack_override_applies_to_overworld_generator() {
        use lodatium_data::dimension::Dimension;
        use lodatium_util::world_seed::Seed;
        use lodatium_world::world_info::WorldGenSettings;
        use std::collections::HashMap;

        let saved = WorldGenSettings::new(Seed(0)).dimensions;
        let overworld = Dimension::OVERWORLD;
        let id = overworld.minecraft_name;
        let amplified = WorldGenSettings::from_preset_name("minecraft:amplified", Seed(0))
            .expect("amplified preset");
        let override_definition =
            serde_json::to_value(&amplified.dimensions[id]).expect("serialize noise definition");
        let resolved = DatapackManager::resolve_dimensions(
            saved,
            HashMap::from([(id.to_owned(), override_definition)]),
            &[overworld],
        )
        .expect("apply noise override");

        assert_eq!(resolved[id], amplified.dimensions[id]);
    }

    #[tokio::test]
    async fn overworld_uses_the_datapack_generator_until_the_pack_is_removed() {
        use lodatium_data::{Block, chunk::Biome, dimension::Dimension};
        use lodatium_util::math::vector2::Vector2;

        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("datapacks/lodatium-void");
        let dimension = pack.join("data/minecraft/dimension");
        std::fs::create_dir_all(&dimension).expect("create pack");
        std::fs::write(
            pack.join("pack.mcmeta"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/tests/worldgen-datapacks/lodatium-void/pack.mcmeta"
            )),
        )
        .expect("write pack metadata");
        std::fs::write(
            dimension.join("overworld.json"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/tests/worldgen-datapacks/lodatium-void/data/minecraft/dimension/overworld.json"
            )),
        )
        .expect("write Overworld definition");

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
        assert!(overworld.is_flat());
        overworld
            .level
            .get_or_fetch_chunk(Vector2::new(0, 0), |chunk| {
                assert!(
                    chunk
                        .section
                        .block_sections
                        .read()
                        .expect("read chunk blocks")
                        .iter()
                        .flat_map(|section| section.iter())
                        .all(|block| block == Block::AIR.default_state.id)
                );
                assert_eq!(
                    chunk
                        .section
                        .get_rough_biome_absolute_y(0, Dimension::OVERWORLD.min_y, 0),
                    Some(Biome::THE_VOID.id)
                );
            })
            .await;
        server.shutdown().await;

        std::fs::remove_dir_all(pack).expect("remove void pack");
        let restarted = test_server(dir.path()).await;
        assert!(
            !restarted
                .get_world_from_dimension(&Dimension::OVERWORLD)
                .is_flat()
        );
        restarted.shutdown().await;
    }

    #[tokio::test]
    async fn fans_out_through_dispatcher_and_hits_the_command_chain_limit() {
        let server = disposable_server();

        // Fan-out under the depth cap: each level spends its budget on leaf lines
        // before the recursive call, so the command budget trips first.
        let mut lines = vec!["say leaf".to_string(); 1024];
        lines.push("function test:fanout".to_string());
        server
            .datapack_manager
            .insert_function_for_test("test:fanout".to_string(), lines);

        let source = crate::command::CommandSender::Console.into_source(&server);
        let error = server
            .datapack_manager
            .execute_function(&server, &source, "test:fanout")
            .expect_err("a chain this wide must be stopped by the command budget");
        assert_eq!(error, FunctionRunError::CommandChainLimitExceeded);
    }

    #[tokio::test]
    async fn recurse_through_dispatcher_and_hit_the_depth_limit() {
        let server = disposable_server();

        server.datapack_manager.insert_function_for_test(
            "test:self".to_string(),
            vec!["function test:self".to_string()],
        );

        let source = crate::command::CommandSender::Console.into_source(&server);
        let error = server
            .datapack_manager
            .execute_function(&server, &source, "test:self")
            .expect_err("self-recursion must be stopped by the depth limit");
        assert_eq!(error, FunctionRunError::ChainLimitExceeded);
    }

    #[test]
    fn read_pack_mcmeta_parses_known_packs() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let pack_path = temp_dir.path();

        // 1. Test root known_packs array
        let mcmeta_content = r#"{
            "pack": {
                "description": "Test Pack",
                "pack_format": 61
            },
            "known_packs": [
                {
                    "namespace": "example",
                    "id": "content",
                    "version": "1.0.0"
                }
            ]
        }"#;
        std::fs::write(pack_path.join("pack.mcmeta"), mcmeta_content).unwrap();

        let (desc, format, known_packs) = super::read_pack_mcmeta(pack_path);
        assert_eq!(desc, "Test Pack");
        assert_eq!(format, 61);
        assert_eq!(known_packs.len(), 1);
        assert_eq!(known_packs[0].namespace, "example");
        assert_eq!(known_packs[0].id, "content");
        assert_eq!(known_packs[0].version, "1.0.0");

        // 2. Test nested pack.known_packs
        let mcmeta_content_nested = r#"{
            "pack": {
                "description": "Nested Pack",
                "pack_format": 61,
                "known_packs": [
                    {
                        "namespace": "nested",
                        "id": "pack",
                        "version": "2.0.0"
                    }
                ]
            }
        }"#;
        std::fs::write(pack_path.join("pack.mcmeta"), mcmeta_content_nested).unwrap();

        let (_, _, known_packs) = super::read_pack_mcmeta(pack_path);
        assert_eq!(known_packs.len(), 1);
        assert_eq!(known_packs[0].namespace, "nested");
        assert_eq!(known_packs[0].id, "pack");
        assert_eq!(known_packs[0].version, "2.0.0");
    }

    #[test]
    fn world_packs_follow_the_saved_features() {
        let world = tempfile::tempdir().unwrap();
        let write_pack = |name: &str, features: &str| {
            let dir = world.path().join("datapacks").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("pack.mcmeta"),
                format!(
                    r#"{{"features":{{"enabled":[{features}]}},"pack":{{"description":"","min_format":121,"max_format":121}}}}"#
                ),
            )
            .unwrap();
        };
        write_pack("carts", r#""minecraft:minecart_improvements""#);
        write_pack("broken", r#""minecraft:no_such_flag""#);
        let level =
            || lodatium_world::world_info::LevelData::default(lodatium_util::world_seed::Seed(0));
        let pack = |name: &str| name.to_owned();

        // A new world allows every flag and picks up its own packs.
        let mut created = level();
        DatapackManager::configure_world_packs(world.path(), &mut created, true);
        assert!(created.data_packs.enabled.contains(&pack("file/carts")));
        assert_eq!(
            created.enabled_features,
            ["minecraft:vanilla", "minecraft:minecart_improvements"]
        );
        // An unreadable pack is neither enabled nor disabled.
        assert!(!created.data_packs.enabled.contains(&pack("file/broken")));
        assert!(!created.data_packs.disabled.contains(&pack("file/broken")));
        // Packs compiled into Lodatium aren't saved.
        assert!(
            !created
                .data_packs
                .enabled
                .contains(&pack("lodatium-unit-test"))
        );

        // A world saved without the flag disables a pack that needs it.
        let mut plain = level();
        plain.data_packs.enabled.push(pack("file/carts"));
        DatapackManager::configure_world_packs(world.path(), &mut plain, false);
        assert!(plain.data_packs.disabled.contains(&pack("file/carts")));
        assert_eq!(plain.enabled_features, ["minecraft:vanilla"]);

        // Older Lodatium enabled a feature from the pack name alone, but only saves without
        // `enabled_features` get it back.
        let mut saved = level();
        saved
            .data_packs
            .enabled
            .push(pack("file/minecart_improvements"));
        saved.data_packs.disabled.push(pack("file/carts"));
        let mut migrated = saved.clone();
        DatapackManager::configure_world_packs(world.path(), &mut saved, false);
        assert_eq!(saved.enabled_features, ["minecraft:vanilla"]);
        migrated.enabled_features_missing = true;
        DatapackManager::configure_world_packs(world.path(), &mut migrated, false);
        assert!(
            migrated
                .data_packs
                .enabled
                .contains(&pack("minecart_improvements"))
        );
        assert_eq!(
            migrated.enabled_features,
            ["minecraft:vanilla", "minecraft:minecart_improvements"]
        );
        // The alias keeps its place, even when another pack provides the same flag.
        let mut aliased = level();
        aliased.enabled_features_missing = true;
        aliased
            .data_packs
            .enabled
            .extend([pack("file/minecart_improvements"), pack("file/carts")]);
        DatapackManager::configure_world_packs(world.path(), &mut aliased, false);
        assert_eq!(
            aliased.data_packs.enabled,
            ["vanilla", "minecart_improvements", "file/carts"]
        );

        // A saved flag no pack provides brings its feature pack back.
        let mut kept = level();
        kept.data_packs.disabled.push(pack("file/carts"));
        kept.enabled_features
            .push("minecraft:minecart_improvements".to_owned());
        DatapackManager::configure_world_packs(world.path(), &mut kept, false);
        assert!(
            kept.data_packs
                .enabled
                .contains(&pack("minecart_improvements"))
        );
        assert_eq!(
            kept.enabled_features,
            ["minecraft:vanilla", "minecraft:minecart_improvements"]
        );
    }

    /// An older save keeps its feature flag even when the bundled feature packs are missing.
    #[test]
    fn legacy_features_survive_missing_bundled_packs() {
        let mut level =
            lodatium_world::world_info::LevelData::default(lodatium_util::world_seed::Seed(0));
        level.data_packs.enabled.extend([
            "file/minecart_improvements".to_owned(),
            "file/carts".to_owned(),
        ]);
        enable_legacy_pack_features(&mut level, &[]);
        assert_eq!(
            level.enabled_features,
            ["minecraft:vanilla", "minecraft:minecart_improvements"]
        );
    }

    #[test]
    fn pack_metadata_needs_a_described_pack_section() {
        let dir = tempfile::tempdir().unwrap();
        let features = |meta: &str| {
            std::fs::write(dir.path().join("pack.mcmeta"), meta).unwrap();
            super::mcmeta_features(dir.path())
        };
        // A bad format range falls back to the description alone, and no `features` is fine.
        assert!(matches!(
            features(r#"{"pack":{"description":"x","min_format":"bad"}}"#),
            Ok(requested) if requested.is_empty()
        ));
        assert!(matches!(
            features("\u{feff}{\"pack\":{\"description\":\"x\"}}"),
            Ok(requested) if requested.is_empty()
        ));
        assert!(matches!(
            features(r#"{"features":{"enabled":[]}}"#),
            Err(super::PackMetaError::Missing)
        ));
        for invalid in [
            r#"{"pack":null}"#,
            r#"{"pack":{}}"#,
            r#"{"pack":{"description":[]}}"#,
            "[]",
        ] {
            assert!(
                matches!(features(invalid), Err(super::PackMetaError::Invalid(_))),
                "{invalid}"
            );
        }
    }

    #[test]
    fn enabled_packs_load_in_saved_order() {
        let world = tempfile::tempdir().unwrap();
        let datapacks = world.path().join("datapacks");
        for name in ["a", "b"] {
            let dir = datapacks.join(name);
            std::fs::create_dir_all(dir.join("data/test/function")).unwrap();
            std::fs::create_dir_all(dir.join("data/minecraft/dimension")).unwrap();
            std::fs::write(dir.join("pack.mcmeta"), r#"{"pack":{"description":""}}"#).unwrap();
            std::fs::write(
                dir.join("data/test/function/f.mcfunction"),
                format!("say {name}"),
            )
            .unwrap();
            let definition = serde_json::json!({
                "type": "minecraft:overworld",
                "generator": {
                    "type": "minecraft:flat",
                    "settings": {
                        "biome": "minecraft:the_void",
                        "features": name == "a",
                        "layers": []
                    }
                }
            });
            std::fs::write(
                dir.join("data/minecraft/dimension/overworld.json"),
                definition.to_string(),
            )
            .unwrap();
        }

        let mut recipes = Vec::new();
        let mut functions = std::collections::HashMap::new();
        let mut test_instances = std::collections::HashMap::new();
        let mut damage_types = std::collections::HashMap::new();
        let mut context_int_providers = std::collections::HashMap::new();
        let mut context_float_providers = std::collections::HashMap::new();
        let mut loot_tables = std::collections::HashMap::new();
        let mut dynamic_registries = std::collections::HashMap::new();
        let mut dimensions = std::collections::HashMap::new();
        let mut trade_registry = super::TradeRegistry::new();
        let mut advancements = std::collections::HashMap::new();
        let mut predicates = std::collections::HashMap::new();
        let mut item_modifiers = std::collections::HashMap::new();
        let mut slot_sources = std::collections::HashMap::new();
        let mut raw_tags = std::collections::HashMap::new();
        let mut acc = super::PackContentAccumulators {
            recipes: &mut recipes,
            functions: &mut functions,
            test_instances: &mut test_instances,
            damage_types: &mut damage_types,
            context_int_providers: &mut context_int_providers,
            context_float_providers: &mut context_float_providers,
            loot_tables: &mut loot_tables,
            dynamic_registries: &mut dynamic_registries,
            dimension_definitions: Some(&mut dimensions),
            trade_registry: &mut trade_registry,
            advancements: &mut advancements,
            predicates: &mut predicates,
            item_modifiers: &mut item_modifiers,
            slot_sources: &mut slot_sources,
            raw_tags: &mut raw_tags,
            load_global_worldgen_caches: true,
        };
        let mut loaded = Vec::new();
        let enabled = ["file/b".to_owned(), "file/a".to_owned()];
        let mut known_packs = std::collections::HashMap::new();
        let _ = super::load_enabled_packs(
            &datapacks,
            &enabled,
            false,
            &mut acc,
            &mut loaded,
            &mut known_packs,
        );

        let ids: Vec<&str> = loaded.iter().map(|pack| pack.id.as_str()).collect();
        assert_eq!(ids, ["file/b", "file/a"]);
        assert_eq!(functions["test:f"], ["say a"]);
        assert_eq!(
            dimensions["minecraft:overworld"]["generator"]["settings"]["features"].as_bool(),
            Some(true)
        );
    }

    fn write_zip(path: &std::path::Path, files: &[(&str, &str)]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, content) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut writer, content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn zip_packs_load_like_folder_packs() {
        let world = tempfile::tempdir().unwrap();
        let zip = world.path().join("datapacks/packed.zip");
        write_zip(
            &zip,
            &[
                ("pack.mcmeta", r#"{"pack":{"description":""}}"#),
                ("data/test/function/f.mcfunction", "say zipped"),
            ],
        );

        let mut level =
            lodatium_world::world_info::LevelData::default(lodatium_util::world_seed::Seed(0));
        DatapackManager::configure_world_packs(world.path(), &mut level, true);
        let id = "file/packed.zip".to_owned();
        assert!(level.data_packs.enabled.contains(&id));

        let manager = DatapackManager::new();
        manager.load_all(world.path(), &[id], &super::RecipeManager::new());
        assert_eq!(
            manager.load_snapshot().functions["test:f"].to_vec(),
            ["say zipped"]
        );

        std::fs::remove_file(zip).unwrap();
        assert!(
            super::available_packs(world.path(), false)
                .iter()
                .all(|pack| pack.id != "file/packed.zip")
        );
        assert!(
            !world
                .path()
                .join("datapacks/.extracted/packed.zip")
                .exists()
        );
    }

    #[test]
    fn unsafe_zip_packs_are_refused() {
        let world = tempfile::tempdir().unwrap();
        let datapacks = world.path().join("datapacks");
        let meta = r#"{"pack":{"description":""}}"#;
        write_zip(
            &datapacks.join("escape.zip"),
            &[("pack.mcmeta", meta), ("data/../../../escaped", "")],
        );
        write_zip(
            &datapacks.join("nested.zip"),
            &[("nested/pack.mcmeta", meta)],
        );

        let ids: Vec<String> = super::available_packs(world.path(), false)
            .into_iter()
            .map(|pack| pack.id)
            .collect();
        assert!(!ids.contains(&"file/escape.zip".to_owned()));
        assert!(!ids.contains(&"file/nested.zip".to_owned()));
        assert!(!datapacks.join("escaped").exists());

        // Dropping it from the list would make vanilla enable it.
        let mut level =
            lodatium_world::world_info::LevelData::default(lodatium_util::world_seed::Seed(0));
        let refused = "file/escape.zip".to_owned();
        level.data_packs.disabled = vec![refused.clone(), "file/gone.zip".to_owned()];
        DatapackManager::configure_world_packs(world.path(), &mut level, false);
        assert!(level.data_packs.disabled.contains(&refused));
        assert!(
            !level
                .data_packs
                .disabled
                .contains(&"file/gone.zip".to_owned())
        );
    }

    #[test]
    fn reload_keeps_plugin_biome_raw_ids() {
        let world = tempfile::tempdir().unwrap();
        let pack = world.path().join("datapacks/biomes");
        std::fs::create_dir_all(pack.join("data/test/worldgen/biome")).unwrap();
        std::fs::write(pack.join("pack.mcmeta"), r#"{"pack":{"description":""}}"#).unwrap();
        std::fs::write(
            pack.join("data/test/worldgen/biome/added.json"),
            r#"{"temperature":0.5,"downfall":0.5,"has_precipitation":true,"effects":{"water_color":0},"carvers":[],"features":[]}"#,
        )
        .unwrap();

        let manager = DatapackManager::new();
        let recipes = super::RecipeManager::new();
        manager.load_all(world.path(), &[], &recipes);
        let registry = "minecraft:worldgen/biome";
        let plugin_id = manager
            .register_dynamic_registry_entry(registry, "plugin:kept".into(), Box::new([]), 255)
            .unwrap();

        manager.load_all(world.path(), &["file/biomes".to_owned()], &recipes);

        assert_eq!(
            manager.get_dynamic_registry_raw_id(registry, "plugin:kept"),
            Some(plugin_id)
        );
        assert_eq!(
            manager.get_dynamic_registry_raw_id(registry, "test:added"),
            None
        );
    }

    #[test]
    fn vanilla_datapack_coverage_test() {
        let datapack_path = super::vanilla_datapack_dir();
        if !datapack_path.join("data/minecraft").is_dir() {
            return;
        }

        let mut recipes = Vec::new();
        let mut functions = std::collections::HashMap::new();
        let mut test_instances = std::collections::HashMap::new();
        let mut damage_types = std::collections::HashMap::new();
        let mut context_int_providers = std::collections::HashMap::new();
        let mut context_float_providers = std::collections::HashMap::new();
        let mut loot_tables = std::collections::HashMap::new();
        let mut dynamic_registries = std::collections::HashMap::new();
        let mut trade_registry = super::TradeRegistry::new();
        let mut advancements = std::collections::HashMap::new();
        let mut predicates = std::collections::HashMap::new();
        let mut item_modifiers = std::collections::HashMap::new();
        let mut slot_sources = std::collections::HashMap::new();
        let mut raw_tags = std::collections::HashMap::new();

        let mut acc = super::PackContentAccumulators {
            recipes: &mut recipes,
            functions: &mut functions,
            test_instances: &mut test_instances,
            damage_types: &mut damage_types,
            context_int_providers: &mut context_int_providers,
            context_float_providers: &mut context_float_providers,
            loot_tables: &mut loot_tables,
            dynamic_registries: &mut dynamic_registries,
            dimension_definitions: None,
            trade_registry: &mut trade_registry,
            advancements: &mut advancements,
            predicates: &mut predicates,
            item_modifiers: &mut item_modifiers,
            slot_sources: &mut slot_sources,
            raw_tags: &mut raw_tags,
            load_global_worldgen_caches: true,
        };

        let counts = super::load_pack_contents(&datapack_path, &mut acc);
        assert_eq!(counts.recipes, 2107, "all vanilla recipes must load");
        assert_eq!(
            counts.loot_tables, 1473,
            "all vanilla loot tables must load"
        );
        assert_eq!(
            counts.advancements, 1919,
            "all vanilla advancements must load"
        );
        assert_eq!(counts.structures, 1511, "all vanilla structures must load");
        assert_eq!(
            counts.template_pools, 245,
            "all vanilla template pools must load"
        );
        assert_eq!(
            counts.processor_lists, 40,
            "all vanilla processor lists must load"
        );
        assert_eq!(
            counts.damage_types, 51,
            "all vanilla damage types must load"
        );
        assert_eq!(
            counts.int_providers, 26,
            "all vanilla int providers must load"
        );
        assert_eq!(
            counts.float_providers, 4,
            "all vanilla float providers must load"
        );
        assert_eq!(
            counts.test_instances, 1,
            "all vanilla test instances must load"
        );
        assert!(
            counts.dynamic_registries >= 2080,
            "all vanilla dynamic registry entries must load"
        );
        assert!(counts.tags >= 1406, "all vanilla tags must load");
        assert_eq!(counts.predicates, 3, "all vanilla predicates must load");
    }

    #[test]
    fn bundled_trade_rebalance_coverage_test() {
        let world = tempfile::tempdir().unwrap();
        let pack_path =
            super::zip_pack::extract_feature_pack(world.path(), "trade_rebalance").unwrap();
        let mut recipes = Vec::new();
        let mut functions = std::collections::HashMap::new();
        let mut test_instances = std::collections::HashMap::new();
        let mut damage_types = std::collections::HashMap::new();
        let mut context_int_providers = std::collections::HashMap::new();
        let mut context_float_providers = std::collections::HashMap::new();
        let mut loot_tables = std::collections::HashMap::new();
        let mut dynamic_registries = std::collections::HashMap::new();
        let mut trade_registry = super::TradeRegistry::new();
        let mut advancements = std::collections::HashMap::new();
        let mut predicates = std::collections::HashMap::new();
        let mut item_modifiers = std::collections::HashMap::new();
        let mut slot_sources = std::collections::HashMap::new();
        let mut raw_tags = std::collections::HashMap::new();

        let mut acc = super::PackContentAccumulators {
            recipes: &mut recipes,
            functions: &mut functions,
            test_instances: &mut test_instances,
            damage_types: &mut damage_types,
            context_int_providers: &mut context_int_providers,
            context_float_providers: &mut context_float_providers,
            loot_tables: &mut loot_tables,
            dynamic_registries: &mut dynamic_registries,
            dimension_definitions: None,
            trade_registry: &mut trade_registry,
            advancements: &mut advancements,
            predicates: &mut predicates,
            item_modifiers: &mut item_modifiers,
            slot_sources: &mut slot_sources,
            raw_tags: &mut raw_tags,
            load_global_worldgen_caches: true,
        };

        let counts = super::load_pack_contents(&pack_path, &mut acc);
        assert!(counts.trades > 0, "trade rebalance must load trades");
        assert!(
            counts.trade_tags > 0,
            "trade rebalance must load trade tags"
        );
        assert!(
            counts.loot_tables > 0,
            "trade rebalance must load loot tables"
        );
    }

    #[test]
    fn datapack_manager_dynamic_registry_and_tag_test() {
        let manager = super::DatapackManager::new();
        assert!(
            manager
                .dynamic_registry_manager
                .get_synced_registries()
                .len()
                >= 30
        );
        let synced = manager.get_all_synced_registries();
        assert!(
            synced
                .iter()
                .any(|r| r.registry_id == "minecraft:painting_variant")
        );
        assert!(
            synced
                .iter()
                .any(|r| r.registry_id == "minecraft:wolf_variant")
        );
    }

    #[test]
    fn overlays_and_filters_apply_across_dir_and_zip_packs() {
        let world = tempfile::tempdir().unwrap();
        let datapacks = world.path().join("datapacks");

        // Lower-priority ZIP pack with both an incompatible old overlay and a 129.0 overlay.
        write_zip(
            &datapacks.join("base.zip"),
            &[
                (
                    "pack.mcmeta",
                    r#"{
                        "pack": {"description": "Base ZIP", "min_format": 129, "max_format": 129},
                        "overlays": {
                            "entries": [
                                {"directory": "old_overlay", "formats": [48, 61]},
                                {"directory": "v129", "min_format": [129, 0], "max_format": 129}
                            ]
                        }
                    }"#,
                ),
                ("data/test/function/f.mcfunction", "say base"),
                (
                    "data/test/function/removed.mcfunction",
                    "say should be filtered",
                ),
                (
                    "old_overlay/data/test/function/f.mcfunction",
                    "say old_overlay",
                ),
                ("v129/data/test/function/f.mcfunction", "say v129_overlay"),
            ],
        );

        // Higher-priority folder pack filtering out `test:removed` from lower pack and
        // `minecraft:recipe/stick.json` from vanilla.
        let top = datapacks.join("top");
        std::fs::create_dir_all(top.join("data/test/function")).unwrap();
        std::fs::write(
            top.join("pack.mcmeta"),
            r#"{
                "pack": {"description": "Top Filter", "min_format": 129, "max_format": 129},
                "filter": {
                    "block": [
                        {"namespace": "test", "path": "^function/removed\\.mcfunction$"},
                        {"namespace": "minecraft", "path": "^recipe/stick\\.json$"}
                    ]
                }
            }"#,
        )
        .unwrap();

        let manager = DatapackManager::new();
        let recipes = super::RecipeManager::new();
        manager.load_all(
            world.path(),
            &[
                "vanilla".to_owned(),
                "file/base.zip".to_owned(),
                "file/top".to_owned(),
            ],
            &recipes,
        );

        let snap = manager.load_snapshot();
        assert_eq!(snap.functions["test:f"].to_vec(), ["say v129_overlay"]);
        assert!(!snap.functions.contains_key("test:removed"));
        assert!(
            recipes
                .load_snapshot()
                .is_vanilla_suppressed("minecraft:stick")
        );
    }

    #[test]
    fn generic_tags_drive_gameplay_and_update_tags_packet() {
        use lodatium_data::Block;
        use lodatium_data::tag::{self, RegistryKey, Taggable};
        use lodatium_protocol::ClientPacket;
        use lodatium_util::version::JavaMinecraftVersion;

        let world = tempfile::tempdir().unwrap();
        let pack = world.path().join("datapacks/tag_override");
        std::fs::create_dir_all(pack.join("data/minecraft/tags/block")).unwrap();
        std::fs::create_dir_all(pack.join("data/custom/tags/block")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"Tag Override","min_format":129,"max_format":129}}"#,
        )
        .unwrap();
        // Add diamond_block to #minecraft:logs via nested custom tag.
        std::fs::write(
            pack.join("data/custom/tags/block/extra_logs.json"),
            r#"{"replace":false,"values":["minecraft:diamond_block",{"id":"custom:nonexistent","required":false}]}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/minecraft/tags/block/logs.json"),
            r##"{"replace":false,"values":["#custom:extra_logs"]}"##,
        )
        .unwrap();

        let manager = DatapackManager::new();
        let recipes = super::RecipeManager::new();
        manager.load_all(
            world.path(),
            &["vanilla".to_owned(), "file/tag_override".to_owned()],
            &recipes,
        );

        // Gameplay `has_tag` now sees diamond_block inside MINECRAFT_LOGS!
        assert!(Block::DIAMOND_BLOCK.has_tag(&tag::Block::MINECRAFT_LOGS));
        assert!(Block::OAK_LOG.has_tag(&tag::Block::MINECRAFT_LOGS));
        assert!(manager.is_in_tag("block", "custom:extra_logs", "minecraft:diamond_block"));

        // CUpdateTags packet serializes the custom tag cleanly.
        let mut buf = Vec::new();
        let pkt = lodatium_protocol::java::client::config::CUpdateTags::new(&[RegistryKey::Block]);
        pkt.write_packet_data(&mut buf, &JavaMinecraftVersion::V_26_4)
            .expect("CUpdateTags serialization");
        let payload = String::from_utf8_lossy(&buf);
        assert!(payload.contains("custom:extra_logs"));

        // Clean up global tag runtime.
        lodatium_data::tag_runtime::set_runtime_tags(None);
    }

    #[test]
    fn recipes_support_26_4_tags_components_and_override_vanilla() {
        use lodatium_data::data_component_impl::{CustomNameImpl, UnbreakableImpl};
        use lodatium_data::item::Item;
        use lodatium_data::item_stack::ItemStack;
        use lodatium_inventory::Inventory;
        use lodatium_inventory::crafting::crafting_inventory::CraftingInventory;
        use lodatium_inventory::crafting::crafting_screen_handler::match_crafting_recipe;

        let world = tempfile::tempdir().unwrap();
        let pack_a = world.path().join("datapacks/pack_a");
        let pack_b = world.path().join("datapacks/pack_b");
        std::fs::create_dir_all(pack_a.join("data/minecraft/recipe")).unwrap();
        std::fs::create_dir_all(pack_a.join("data/custom/tags/item")).unwrap();
        std::fs::create_dir_all(pack_b.join("data/minecraft/recipe")).unwrap();
        std::fs::write(
            pack_a.join("pack.mcmeta"),
            r#"{"pack":{"description":"A","min_format":129,"max_format":129}}"#,
        )
        .unwrap();
        std::fs::write(
            pack_b.join("pack.mcmeta"),
            r#"{"pack":{"description":"B","min_format":129,"max_format":129}}"#,
        )
        .unwrap();
        // Custom item tag used via JE 26.4 `#tag` string syntax.
        std::fs::write(
            pack_a.join("data/custom/tags/item/magic_fuel.json"),
            r#"{"values":["minecraft:coal"]}"#,
        )
        .unwrap();
        // Pack A overrides minecraft:stick (2 coals vertically -> 1 dirt).
        std::fs::write(
            pack_a.join("data/minecraft/recipe/stick.json"),
            r##"{
                "type": "minecraft:crafting_shaped",
                "pattern": ["#", "#"],
                "key": {"#": "#custom:magic_fuel"},
                "result": {"id": "minecraft:dirt", "count": 1}
            }"##,
        )
        .unwrap();
        // Pack B (higher priority) overrides minecraft:stick again with components!
        std::fs::write(
            pack_b.join("data/minecraft/recipe/stick.json"),
            r##"{
                "type": "minecraft:crafting_shaped",
                "pattern": ["#", "#"],
                "key": {"#": "#custom:magic_fuel"},
                "result": {
                    "id": "minecraft:diamond_sword",
                    "count": 1,
                    "components": {
                        "minecraft:custom_name": {"text": "Coal Blade", "color": "aqua"},
                        "minecraft:unbreakable": {}
                    }
                }
            }"##,
        )
        .unwrap();

        let manager = DatapackManager::new();
        let recipes = super::RecipeManager::new();
        manager.load_all(
            world.path(),
            &[
                "vanilla".to_owned(),
                "file/pack_a".to_owned(),
                "file/pack_b".to_owned(),
            ],
            &recipes,
        );

        // Two coals vertically craft Pack B's component-bearing diamond sword.
        let grid = CraftingInventory::new(2, 2);
        grid.set_stack(0, ItemStack::new(1, &Item::COAL));
        grid.set_stack(2, ItemStack::new(1, &Item::COAL));
        let matched = match_crafting_recipe(&grid, Some(&recipes)).expect("must match override");
        let out = matched.to_item_stack();
        assert_eq!(out.item, &Item::DIAMOND_SWORD);
        assert!(out.get_data_component::<CustomNameImpl>().is_some());
        assert!(out.get_data_component::<UnbreakableImpl>().is_some());

        // Original vanilla stick recipe (2 oak_planks vertically) is suppressed by the override!
        let plank_grid = CraftingInventory::new(2, 2);
        plank_grid.set_stack(0, ItemStack::new(1, &Item::OAK_PLANKS));
        plank_grid.set_stack(2, ItemStack::new(1, &Item::OAK_PLANKS));
        assert!(match_crafting_recipe(&plank_grid, Some(&recipes)).is_none());

        lodatium_data::tag_runtime::set_runtime_tags(None);
        recipes.clear();
    }

    #[test]
    fn transactional_reload_commits_on_success_and_rolls_back_on_error() {
        let world = tempfile::tempdir().unwrap();
        let pack = world.path().join("datapacks/live");
        std::fs::create_dir_all(pack.join("data/live/function")).unwrap();
        std::fs::create_dir_all(pack.join("data/live/tags/function")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"Live","min_format":129,"max_format":129}}"#,
        )
        .unwrap();
        std::fs::write(pack.join("data/live/function/hello.mcfunction"), "say v1").unwrap();
        std::fs::write(
            pack.join("data/live/tags/function/boot.json"),
            r#"{"values":["live:hello"]}"#,
        )
        .unwrap();

        let manager = DatapackManager::new();
        let recipes = super::RecipeManager::new();
        let enabled = vec!["vanilla".to_owned(), "file/live".to_owned()];

        // Initial transactional load succeeds.
        manager
            .try_reload(world.path(), &enabled, false, &recipes)
            .expect("initial reload must succeed");
        assert_eq!(
            manager.load_snapshot().functions["live:hello"].to_vec(),
            ["say v1"]
        );

        // Introduce a circular function tag + updated function body -> reload MUST fail and roll back!
        std::fs::write(
            pack.join("data/live/function/hello.mcfunction"),
            "say v2_broken",
        )
        .unwrap();
        std::fs::write(
            pack.join("data/live/tags/function/boot.json"),
            r##"{"values":["#live:boot"]}"##,
        )
        .unwrap();

        let err = manager
            .try_reload(world.path(), &enabled, false, &recipes)
            .expect_err("cyclic tag must fail reload");
        assert!(matches!(err, super::ReloadError::TagValidation(_)));
        // Old working snapshot preserved atomically!
        assert_eq!(
            manager.load_snapshot().functions["live:hello"].to_vec(),
            ["say v1"]
        );

        // Fix the tag -> reload commits v2 cleanly!
        std::fs::write(
            pack.join("data/live/tags/function/boot.json"),
            r#"{"values":["live:hello"]}"#,
        )
        .unwrap();
        manager
            .try_reload(world.path(), &enabled, false, &recipes)
            .expect("repaired reload must succeed");
        assert_eq!(
            manager.load_snapshot().functions["live:hello"].to_vec(),
            ["say v2_broken"]
        );

        lodatium_data::tag_runtime::set_runtime_tags(None);
        recipes.clear();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn cooking_recipes_predicates_and_item_modifiers_work_end_to_end() {
        use lodatium_data::data_component_impl::{CustomNameImpl, UnbreakableImpl};
        use lodatium_data::item::Item;
        use lodatium_data::item_stack::ItemStack;
        use lodatium_data::recipes::CookingRecipeKind;

        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("datapacks/phase2a");
        std::fs::create_dir_all(pack.join("data/test/recipe")).unwrap();
        std::fs::create_dir_all(pack.join("data/test/predicate")).unwrap();
        std::fs::create_dir_all(pack.join("data/test/item_modifier")).unwrap();
        std::fs::create_dir_all(pack.join("data/test/loot_table")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"Phase 2A","min_format":129,"max_format":129}}"#,
        )
        .unwrap();

        // 1. Custom smelting + campfire cooking recipes with result components.
        std::fs::write(
            pack.join("data/test/recipe/smelt_dirt.json"),
            r#"{
                "type": "minecraft:smelting",
                "ingredient": "minecraft:dirt",
                "result": {
                    "id": "minecraft:gold_ingot",
                    "components": {
                        "minecraft:custom_name": {"text": "Smelted Gold"}
                    }
                },
                "experience": 1.5,
                "cookingtime": 40
            }"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/test/recipe/campfire_stick.json"),
            r#"{
                "type": "minecraft:campfire_cooking",
                "ingredient": "minecraft:stick",
                "result": {
                    "id": "minecraft:torch",
                    "components": {"minecraft:unbreakable": {}}
                },
                "experience": 0.2,
                "cookingtime": 100
            }"#,
        )
        .unwrap();

        // 2. Cross-pack predicate chain: `test:is_clear` references `test:not_raining`.
        std::fs::write(
            pack.join("data/test/predicate/not_raining.json"),
            r#"{"condition":"minecraft:weather_check","raining":false}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/test/predicate/is_clear.json"),
            r#"{"condition":"minecraft:reference","name":"test:not_raining"}"#,
        )
        .unwrap();

        // 3. Item modifier + loot table using `set_components` and `reference`.
        std::fs::write(
            pack.join("data/test/item_modifier/bless.json"),
            r#"[
                {"function":"minecraft:set_components","components":{"minecraft:unbreakable":{}}},
                {"function":"minecraft:set_name","name":{"text":"Blessed Blade"}}
            ]"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/test/loot_table/blessed_drop.json"),
            r#"{
                "pools": [{
                    "rolls": 1,
                    "entries": [{
                        "type": "minecraft:item",
                        "name": "minecraft:iron_sword",
                        "functions": [{"function": "minecraft:reference", "name": "test:bless"}]
                    }]
                }]
            }"#,
        )
        .unwrap();

        let server = test_server(dir.path()).await;

        // Verify cooking recipe resolution (smelting & campfire) preserves components.
        let smelt = server
            .recipe_manager
            .find_cooking_recipe(&Item::DIRT, CookingRecipeKind::Smelting)
            .expect("custom smelting recipe");
        assert_eq!(smelt.result_stack.item, &Item::GOLD_INGOT);
        assert_eq!(smelt.cooking_time, 40);
        assert!(
            smelt
                .result_stack
                .get_data_component::<CustomNameImpl>()
                .is_some()
        );

        let camp = server
            .recipe_manager
            .find_cooking_recipe(&Item::STICK, CookingRecipeKind::CampfireCooking)
            .expect("custom campfire recipe");
        assert_eq!(camp.result_stack.item, &Item::TORCH);
        assert!(
            camp.result_stack
                .get_data_component::<UnbreakableImpl>()
                .is_some()
        );

        // Verify `/execute if predicate` and `/execute unless predicate`.
        let source = crate::command::CommandSender::Console.into_source(&server);
        let pass = server
            .command_dispatcher
            .load()
            .execute_input("execute if predicate test:is_clear", &source)
            .expect("execute if predicate must pass in clear weather");
        assert_eq!(pass, 1);
        assert!(
            server
                .command_dispatcher
                .load()
                .execute_input("execute unless predicate test:is_clear", &source)
                .is_err()
        );

        // Verify loot table calling item_modifier via `minecraft:reference`.
        let overworld =
            server.get_world_from_dimension(&lodatium_data::dimension::Dimension::OVERWORLD);
        let table = overworld
            .get_loot_table("test:blessed_drop")
            .expect("blessed_drop loot table");
        let params = crate::world::loot::LootContextParameters {
            world: Some(&overworld),
            ..Default::default()
        };
        let drops = table.generate_loot_with_context(42, &params);
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].item, &Item::IRON_SWORD);
        assert!(drops[0].get_data_component::<UnbreakableImpl>().is_some());
        assert!(drops[0].get_data_component::<CustomNameImpl>().is_some());

        // Verify direct `apply_item_modifier_by_id`.
        let mut stack = ItemStack::new(1, &Item::STONE_SWORD);
        crate::world::loot::apply_item_modifier_by_id(&mut stack, "test:bless", &params)
            .expect("apply_item_modifier_by_id");
        assert!(stack.get_data_component::<UnbreakableImpl>().is_some());
        assert!(stack.get_data_component::<CustomNameImpl>().is_some());

        server.shutdown().await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn custom_datapack_advancements_trigger_reward_persist_and_reload() {
        use crate::entity::ai::test_support;
        use lodatium_data::dimension::Dimension;
        use lodatium_data::item::Item;
        use lodatium_data::item_stack::ItemStack;
        use lodatium_util::identifier::Identifier;

        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("datapacks/adv_pack");
        std::fs::create_dir_all(pack.join("data/test/advancement")).unwrap();
        std::fs::create_dir_all(pack.join("data/test/function")).unwrap();
        std::fs::create_dir_all(pack.join("data/test/loot_table")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"Adv Pack","min_format":129,"max_format":129}}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/test/loot_table/reward_drop.json"),
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:emerald"}]}]}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/test/function/on_adv.mcfunction"),
            "scoreboard objectives add adv_done dummy\nscoreboard players set @s adv_done 77\n",
        )
        .unwrap();
        std::fs::write(
            pack.join("data/test/advancement/root.json"),
            r#"{
                "display": {
                    "icon": {"id": "minecraft:diamond"},
                    "title": {"text": "Custom Root"},
                    "description": {"text": "Root desc"},
                    "frame": "task",
                    "show_toast": true,
                    "announce_to_chat": false,
                    "hidden": false
                },
                "criteria": {
                    "got_diamond": {
                        "trigger": "minecraft:inventory_changed",
                        "conditions": {
                            "items": [{"items": "minecraft:diamond"}]
                        }
                    }
                },
                "rewards": {
                    "experience": 25,
                    "loot": ["test:reward_drop"],
                    "function": "test:on_adv"
                }
            }"#,
        )
        .unwrap();

        let server = test_server(dir.path()).await;
        let custom_id = Identifier::parse("test:root").unwrap();
        assert!(
            server
                .advancement_manager
                .get_advancement(&custom_id)
                .is_some()
        );

        let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &overworld, "AdvTester")
            .expect("create test player");
        player
            .advancements
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_player(&player);

        // Giving a diamond and firing the live inventory_changed trigger completes `test:root`!
        let mut diamond = ItemStack::new(1, &Item::DIAMOND);
        assert!(player.inventory.insert_stack_anywhere(&mut diamond));
        player.trigger_advancement(
            crate::entity::player::advancement::trigger::AdvancementTrigger::InventoryChanged,
        );

        assert!(player.has_advancement_id(&custom_id));
        // XP reward granted
        assert_eq!(
            (player.get_experience_level(), player.get_total_experience()),
            lodatium_util::math::experience::total_to_level_and_points(25)
        );
        // Loot reward granted
        assert!(player.has_item_in_inventory(&Item::EMERALD));
        // Function reward ran as `@s`
        let adv_score = overworld
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_score(&player.gameprofile.name, "adv_done")
            .map(|s| s.value.0);
        assert_eq!(adv_score, Some(77));

        // Persist to disk and reload into a fresh PlayerAdvancement!
        server
            .advancement_manager
            .save_player(&player)
            .await
            .expect("save player advancements");
        let mut reloaded = server
            .advancement_manager
            .clone()
            .new_player_advancement(player.gameprofile.id);
        reloaded.load().expect("load saved custom advancement");
        assert!(
            reloaded
                .progress
                .map
                .get(&custom_id)
                .is_some_and(crate::entity::player::advancement::AdvancementProgress::is_done)
        );

        // Add a second advancement and run `/reload` -> live tree updates!
        std::fs::write(
            pack.join("data/test/advancement/child.json"),
            r#"{
                "parent": "test:root",
                "display": {
                    "icon": {"id": "minecraft:gold_ingot"},
                    "title": "Child",
                    "description": "Child desc"
                },
                "criteria": {"manual": {"trigger": "minecraft:impossible"}}
            }"#,
        )
        .unwrap();
        server
            .reload_datapacks(&server)
            .expect("reload datapacks with new advancement");
        let child_id = Identifier::parse("test:child").unwrap();
        let child_adv = server
            .advancement_manager
            .get_advancement(&child_id)
            .expect("reloaded child advancement");
        assert_eq!(child_adv.display.as_ref().map(|d| d.x), Some(1.0));

        // `/advancement grant` works on custom datapack advancements!
        let source = crate::command::CommandSender::Console.into_source(&server);
        server
            .command_dispatcher
            .load()
            .execute_input("advancement grant AdvTester only test:child", &source)
            .expect("grant custom advancement via command");
        assert!(player.has_advancement_id(&child_id));

        server.shutdown().await;
    }

    #[tokio::test]
    async fn redstone_experiments_evaluates_wire_network_deterministically() {
        use lodatium_data::Block;
        use lodatium_data::block_properties::RedstoneWireLikeProperties;
        use lodatium_data::dimension::Dimension;
        use lodatium_util::math::position::BlockPos;
        use lodatium_world::chunk::ChunkData;
        use lodatium_world::world::BlockFlags;

        let _lock = SERVER_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("tempdir");
        let server = test_server(dir.path()).await;
        // Enable `minecraft:redstone_experiments` feature flag on level_info.
        server.level_info.rcu(|info| {
            let mut next = (**info).clone();
            if !next
                .enabled_features
                .iter()
                .any(|f| f == "minecraft:redstone_experiments")
            {
                next.enabled_features
                    .push("minecraft:redstone_experiments".to_owned());
            }
            next
        });
        assert!(server.is_feature_enabled("minecraft:redstone_experiments"));

        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        world.level.loaded_chunks.insert(
            lodatium_util::math::vector2::Vector2::new(0, 0),
            ChunkData::empty_sync(0, 0),
        );

        // Build stone floor at y=63 and a 10-block redstone wire line at y=64 (x=2..=11, z=4).
        for x in 1..=12 {
            world.set_block_state(
                &BlockPos::new(x, 63, 4),
                Block::STONE.default_state.id,
                BlockFlags::NOTIFY_LISTENERS,
            );
        }
        for x in 2..=11 {
            world.set_block_state(
                &BlockPos::new(x, 64, 4),
                Block::REDSTONE_WIRE.default_state.id,
                BlockFlags::NOTIFY_LISTENERS,
            );
        }
        // Place redstone block at (1, 64, 4) and run experimental wire evaluator from (2, 64, 4).
        world.set_block_state(
            &BlockPos::new(1, 64, 4),
            Block::REDSTONE_BLOCK.default_state.id,
            BlockFlags::NOTIFY_LISTENERS,
        );
        crate::block::blocks::redstone::redstone_wire::update_power_strength(
            &world,
            &BlockPos::new(2, 64, 4),
        );
        for offset in 0..10 {
            let state_id = world.get_block_state_id(&BlockPos::new(2 + offset, 64, 4));
            let wire = RedstoneWireLikeProperties::from_state_id(state_id);
            assert_eq!(
                wire.power,
                (15 - offset) as u8,
                "wire power at offset {offset}"
            );
        }

        // Remove redstone block and re-evaluate -> all 10 wires drop to 0 in one pass!
        world.set_block_state(
            &BlockPos::new(1, 64, 4),
            Block::AIR.default_state.id,
            BlockFlags::NOTIFY_LISTENERS,
        );
        crate::block::blocks::redstone::redstone_wire::update_power_strength(
            &world,
            &BlockPos::new(2, 64, 4),
        );
        for offset in 0..10 {
            let state_id = world.get_block_state_id(&BlockPos::new(2 + offset, 64, 4));
            let wire = RedstoneWireLikeProperties::from_state_id(state_id);
            assert_eq!(wire.power, 0, "depowered wire at offset {offset}");
        }

        server.shutdown().await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn function_macros_return_semantics_schedule_rejection_and_dialog_show() {
        use crate::entity::ai::test_support;
        use lodatium_data::dimension::Dimension;

        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("datapacks/phase3a");
        std::fs::create_dir_all(pack.join("data/test/function")).unwrap();
        std::fs::create_dir_all(pack.join("data/test/dialog")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"Phase 3A","min_format":129,"max_format":129}}"#,
        )
        .unwrap();

        // 1. Macro function substituting target, objective, and value.
        std::fs::write(
            pack.join("data/test/function/set_score.mcfunction"),
            "$scoreboard players set $(who) $(obj) $(val)\n",
        )
        .unwrap();

        // 2. Function testing `/return <value>` early termination.
        std::fs::write(
            pack.join("data/test/function/early_value.mcfunction"),
            "scoreboard players set EarlyMarker res 1\nreturn 42\nscoreboard players set EarlyMarker res 999\n",
        )
        .unwrap();

        // 3. Function testing `/return fail` early termination + success=0.
        std::fs::write(
            pack.join("data/test/function/early_fail.mcfunction"),
            "scoreboard players set FailMarker res 1\nreturn fail\nscoreboard players set FailMarker res 999\n",
        )
        .unwrap();

        // 4. Function testing `/return run <cmd>`.
        std::fs::write(
            pack.join("data/test/function/return_run.mcfunction"),
            "return run scoreboard players get EarlyMarker res\nscoreboard players set RunMarker res 999\n",
        )
        .unwrap();

        // 5. Datapack dialog entry.
        std::fs::write(
            pack.join("data/test/dialog/welcome.json"),
            r#"{
                "type": "minecraft:notice",
                "title": {"text": "Welcome"},
                "body": [{"type": "minecraft:plain_message", "contents": {"text": "Hello!"}}]
            }"#,
        )
        .unwrap();

        let server = test_server(dir.path()).await;
        let source = crate::command::CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);

        dispatcher
            .execute_input("scoreboard objectives add res dummy", &source)
            .expect("create objective");

        // Macro call with inline compound works.
        dispatcher
            .execute_input(
                "function test:set_score {who:\"MacroUser\",obj:\"res\",val:123}",
                &source,
            )
            .expect("inline macro call");
        // Macro call with `with storage <id> <path>` works.
        dispatcher
            .execute_input(
                "data merge storage test:ctx {args:{who:\"StorageUser\",obj:\"res\",val:456}}",
                &source,
            )
            .expect("set storage");
        dispatcher
            .execute_input(
                "function test:set_score with storage test:ctx args",
                &source,
            )
            .expect("storage macro call");
        // Calling a macro function without args fails.
        assert!(
            dispatcher
                .execute_input("function test:set_score", &source)
                .is_err()
        );
        // Scheduling a macro function fails with ERROR_MACRO.
        assert!(
            dispatcher
                .execute_input("schedule function test:set_score 5t", &source)
                .is_err()
        );

        // `/return 42` terminates early and feeds `/execute store result` + `success`.
        dispatcher
            .execute_input(
                "execute store result score RetVal res store success score RetOk res run function test:early_value",
                &source,
            )
            .expect("return 42");

        // `/return fail` terminates early and stores result=0, success=0.
        dispatcher
            .execute_input(
                "execute store result score FailVal res store success score FailOk res run function test:early_fail",
                &source,
            )
            .expect("return fail");

        // `/return run` returns the subcommand's result (1) and terminates early.
        dispatcher
            .execute_input(
                "execute store result score RunVal res run function test:return_run",
                &source,
            )
            .expect("return run");

        let get = |holder: &str| {
            overworld
                .scoreboard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_score(holder, "res")
                .map(|s| s.value.0)
        };
        assert_eq!(get("MacroUser"), Some(123));
        assert_eq!(get("StorageUser"), Some(456));
        assert_eq!(get("EarlyMarker"), Some(1));
        assert_eq!(get("RetVal"), Some(42));
        assert_eq!(get("RetOk"), Some(1));
        assert_eq!(get("FailMarker"), Some(1));
        assert_eq!(get("FailVal"), Some(0));
        assert_eq!(get("FailOk"), Some(0));
        assert_eq!(get("RunVal"), Some(1));
        assert_eq!(get("RunMarker"), None);

        // `/dialog show <player> test:welcome` works with registered datapack dialog!
        let (player, _peer) = test_support::java_sound_recipient(&server, &overworld, "DialogUser")
            .expect("create dialog test player");
        let shown = dispatcher
            .execute_input("dialog show DialogUser test:welcome", &source)
            .expect("dialog show by registry id");
        assert_eq!(shown, 1);
        assert!(
            dispatcher
                .execute_input("dialog show DialogUser test:nonexistent", &source)
                .is_err()
        );
        let _ = player;

        server.shutdown().await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn datapack_custom_biomes_noise_settings_and_custom_dimension_generate_terrain() {
        use lodatium_data::Block;
        use lodatium_data::dimension::Dimension;
        use lodatium_data::entity::{EntityType, MobCategory};
        use lodatium_util::math::position::BlockPos;
        use lodatium_util::math::vector2::Vector2;

        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("datapacks/worldgen_pack");
        std::fs::create_dir_all(pack.join("data/crystal/worldgen/biome")).unwrap();
        std::fs::create_dir_all(pack.join("data/crystal/worldgen/noise_settings")).unwrap();
        std::fs::create_dir_all(pack.join("data/crystal/worldgen/density_function")).unwrap();
        std::fs::create_dir_all(pack.join("data/crystal/dimension_type")).unwrap();
        std::fs::create_dir_all(pack.join("data/crystal/dimension")).unwrap();
        std::fs::create_dir_all(pack.join("data/minecraft/dimension")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"Crystal Worldgen","min_format":129,"max_format":129}}"#,
        )
        .unwrap();

        // 1. Custom biome `crystal:amethyst_plains`.
        std::fs::write(
            pack.join("data/crystal/worldgen/biome/amethyst_plains.json"),
            r#"{
                "has_precipitation": true,
                "temperature": 0.6,
                "downfall": 0.4,
                "effects": {
                    "sky_color": 11141375,
                    "fog_color": 12638463,
                    "water_color": 4159204,
                    "water_fog_color": 329011
                },
                "attributes": {
                    "minecraft:gameplay/natural_mob_spawns": {
                        "modifier": "overlay",
                        "argument": {
                            "spawns_by_category": {
                                "creature": [{"type": "minecraft:llama", "weight": 1, "count": 2}]
                            },
                            "spawn_costs": {"minecraft:vex": {"energy_budget": 0.2, "charge": 0.5}}
                        }
                    }
                },
                "carvers": [],
                "features": []
            }"#,
        )
        .unwrap();

        // 2. Override overworld with multi_noise assigning `crystal:amethyst_plains` everywhere!
        std::fs::write(
            pack.join("data/minecraft/dimension/overworld.json"),
            r#"{
                "type": "minecraft:overworld",
                "generator": {
                    "type": "minecraft:noise",
                    "settings": "minecraft:overworld",
                    "biome_source": {
                        "type": "minecraft:multi_noise",
                        "biomes": [
                            {
                                "biome": "crystal:amethyst_plains",
                                "parameters": {
                                    "temperature": [-2.0, 2.0],
                                    "humidity": [-2.0, 2.0],
                                    "continentalness": [-2.0, 2.0],
                                    "erosion": [-2.0, 2.0],
                                    "weirdness": [-2.0, 2.0],
                                    "depth": [-2.0, 2.0],
                                    "offset": 0.0
                                }
                            }
                        ]
                    }
                }
            }"#,
        )
        .unwrap();

        // 3. Custom dimension type + custom noise_settings + custom dimension `crystal:realm`!
        std::fs::write(
            pack.join("data/crystal/dimension_type/realm_type.json"),
            r##"{
                "has_skylight": true,
                "has_ceiling": false,
                "coordinate_scale": 2.0,
                "min_y": 0,
                "height": 128,
                "logical_height": 128,
                "infiniburn": "#minecraft:infiniburn_overworld",
                "ambient_light": 0.5,
                "monster_spawn_light_level": 0,
                "monster_spawn_block_light_limit": 0
            }"##,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/crystal/worldgen/density_function/flat_band.json"),
            r#"{
                "type": "minecraft:y_clamped_gradient",
                "from_y": 0,
                "to_y": 64,
                "from_value": 1.0,
                "to_value": -1.0
            }"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/crystal/worldgen/noise_settings/realm_noise.json"),
            r#"{
                "sea_level": 40,
                "disable_mob_generation": false,
                "aquifers_enabled": false,
                "ore_veins_enabled": false,
                "legacy_random_source": false,
                "default_block": {"Name": "minecraft:amethyst_block"},
                "default_fluid": {"Name": "minecraft:water"},
                "noise": {
                    "min_y": 0,
                    "height": 128,
                    "size_horizontal": 1,
                    "size_vertical": 2
                },
                "noise_router": {
                    "final_density": "crystal:flat_band"
                },
                "surface_rule": {
                    "type": "minecraft:condition",
                    "if_true": {
                        "type": "minecraft:stone_depth",
                        "offset": 0,
                        "add_surface_depth": false,
                        "secondary_depth_range": 0,
                        "surface_type": "floor"
                    },
                    "then_run": {
                        "type": "minecraft:block",
                        "result_state": {"Name": "minecraft:calcite"}
                    }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/crystal/dimension/realm.json"),
            r#"{
                "type": "crystal:realm_type",
                "generator": {
                    "type": "minecraft:noise",
                    "settings": "crystal:realm_noise",
                    "biome_source": {
                        "type": "minecraft:fixed",
                        "biome": "crystal:amethyst_plains"
                    }
                }
            }"#,
        )
        .unwrap();

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let custom_biome_id =
            lodatium_world::biome::datapack::resolve_biome_id("crystal:amethyst_plains")
                .expect("custom biome must have assigned raw u8 ID");

        // Verify Overworld chunk generates the custom datapack biome!
        let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
        overworld
            .level
            .get_or_fetch_chunk(Vector2::new(0, 0), |chunk| {
                assert_eq!(
                    chunk.section.get_rough_biome_absolute_y(0, 64, 0),
                    Some(custom_biome_id),
                    "overworld chunk must contain crystal:amethyst_plains"
                );
            })
            .await;

        // Mobs spawn from the pack's lists.
        let pos = BlockPos::new(0, 64, 0);
        assert_eq!(
            overworld.get_biome(&pos).registry_id,
            "crystal:amethyst_plains"
        );
        let attributes = overworld.environment_attributes();
        let creatures = attributes.get_natural_mob_spawners(&MobCategory::CREATURE, &pos);
        assert_eq!(creatures.len(), 1);
        assert_eq!(creatures[0].r#type, "llama");
        assert!(
            attributes
                .get_natural_mob_spawners(&MobCategory::MONSTER, &pos)
                .is_empty()
        );
        assert!(
            attributes
                .get_natural_mob_spawn_cost(&EntityType::VEX, &pos)
                .is_some()
        );

        // Verify `/locate biome crystal:amethyst_plains` AND `/execute if biome` succeed!
        let source = crate::command::CommandSender::Console.into_source(&server);
        server
            .command_dispatcher
            .load()
            .execute_input("locate biome crystal:amethyst_plains", &source)
            .expect("/locate biome must locate custom datapack biome");
        server
            .command_dispatcher
            .load()
            .execute_input("execute if biome 0 64 0 crystal:amethyst_plains", &source)
            .expect("/execute if biome must match custom datapack biome");

        // Verify custom dimension `crystal:realm` loaded with custom dimension_type and custom terrain!
        let realm = server
            .get_world_by_name("crystal:realm")
            .expect("custom dimension crystal:realm must be loaded");
        assert_eq!(realm.dimension.min_y, 0);
        assert_eq!(realm.dimension.height, 128);
        assert!((realm.dimension.coordinate_scale - 2.0).abs() < 1e-6);

        realm
            .level
            .get_or_fetch_chunk(Vector2::new(0, 0), |chunk| {
                // Below y=32: density > 0 -> amethyst_block; top floor layer -> calcite via surface_rule!
                let deep = chunk.section.get_block_absolute_y(0, 10, 0);
                let top = chunk.section.get_block_absolute_y(0, 31, 0);
                let fluid = chunk.section.get_block_absolute_y(0, 36, 0);
                let air = chunk.section.get_block_absolute_y(0, 80, 0);
                assert_eq!(deep, Some(Block::AMETHYST_BLOCK.default_state.id));
                assert_eq!(top, Some(Block::CALCITE.default_state.id));
                assert_eq!(fluid, Some(Block::WATER.default_state.id));
                assert_eq!(air, Some(Block::AIR.default_state.id));
                assert_eq!(
                    chunk.section.get_rough_biome_absolute_y(0, 32, 0),
                    Some(custom_biome_id)
                );
            })
            .await;

        // Verify `/execute in crystal:realm` works!
        server
            .command_dispatcher
            .load()
            .execute_input(
                "execute in crystal:realm if dimension crystal:realm",
                &source,
            )
            .expect("execute in custom datapack dimension");

        server.shutdown().await;
        lodatium_world::generation::datapack_worldgen::set_datapack_worldgen(
            lodatium_world::generation::datapack_worldgen::DatapackWorldgenSnapshot::default(),
        );
    }

    #[tokio::test]
    async fn changed_vanilla_rule_reaches_the_overworld() {
        use lodatium_data::Block;
        use lodatium_data::dimension::Dimension;
        use lodatium_util::math::vector2::Vector2;

        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("datapacks/rule_pack");
        let rules = pack.join("data/minecraft/worldgen/material_rule");
        std::fs::create_dir_all(&rules).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack": {"description": "Rule", "min_format": 129, "max_format": 129}}"#,
        )
        .unwrap();
        // Blackstone has no properties, which Java ignores.
        std::fs::write(
            rules.join("overworld.json"),
            r#"{"type": "block", "result_state":
                {"Name": "minecraft:blackstone", "Properties": {"axis": "y"}}}"#,
        )
        .unwrap();

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        server
            .get_world_from_dimension(&Dimension::OVERWORLD)
            .level
            .get_or_fetch_chunk(Vector2::new(0, 0), |chunk| {
                let block = chunk.section.get_block_absolute_y(0, -40, 0);
                assert_eq!(block, Some(Block::BLACKSTONE.default_state.id));
            })
            .await;
        server.shutdown().await;
        lodatium_world::generation::datapack_worldgen::set_datapack_worldgen(
            lodatium_world::generation::datapack_worldgen::DatapackWorldgenSnapshot::default(),
        );
    }

    #[tokio::test]
    async fn datapack_noise_settings_replace_the_overworld_terrain() {
        use lodatium_data::Block;
        use lodatium_data::dimension::Dimension;
        use lodatium_util::math::vector2::Vector2;

        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("datapacks/terrain_pack");
        let write = |path: &str, json: serde_json::Value| {
            let path = pack.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, json.to_string()).unwrap();
        };
        write(
            "pack.mcmeta",
            serde_json::json!({
                "pack": {"description": "Terrain", "min_format": 129, "max_format": 129}
            }),
        );
        let mut settings: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../assets/datapack/data/minecraft/worldgen/noise_settings/overworld.json"
        ))
        .unwrap();
        settings["sea_level"] = 80.into();
        settings["material_rule"] = "test:ground".into();
        settings["noise_router"]["final_density"] = serde_json::json!({
            "type": "gradient", "axis": "y", "from_coordinate": 100, "from_value": 1.0,
            "to_coordinate": 300, "to_value": -1.0
        });
        write(
            "data/minecraft/worldgen/noise_settings/overworld.json",
            settings,
        );
        // The condition is vanilla's own and only resolves when it is backfilled.
        write(
            "data/test/worldgen/material_rule/ground.json",
            serde_json::json!({"type": "sequence", "sequence": [
                {
                    "type": "condition",
                    "if_true": "on_floor",
                    "then_run": {"type": "block", "result_state": "minecraft:calcite"}
                },
                {"type": "block", "result_state": {"id": "minecraft:deepslate"}}
            ]}),
        );

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
        assert_eq!(overworld.sea_level, 80);
        overworld
            .level
            .get_or_fetch_chunk(Vector2::new(0, 0), |chunk| {
                let block = |y: i32| chunk.section.get_block_absolute_y(0, y, 0);
                assert_eq!(block(150), Some(Block::DEEPSLATE.default_state.id));
                assert_eq!(block(199), Some(Block::CALCITE.default_state.id));
            })
            .await;
        server.shutdown().await;
        lodatium_world::generation::datapack_worldgen::set_datapack_worldgen(
            lodatium_world::generation::datapack_worldgen::DatapackWorldgenSnapshot::default(),
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn datapack_commands_support_disable_vanilla_list_disabled_create_129_and_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let custom = dir.path().join("datapacks/my_pack");
        std::fs::create_dir_all(custom.join("data/my/function")).unwrap();
        std::fs::write(
            custom.join("pack.mcmeta"),
            r#"{"pack":{"min_format":129,"max_format":129,"description":"Custom Pack"}}"#,
        )
        .unwrap();
        std::fs::write(custom.join("data/my/function/hello.mcfunction"), "say ok").unwrap();

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let source = crate::command::CommandSender::Console.into_source(&server);

        // 1. `/datapack create` writes Format 129.0 (`min_format: 129`, `max_format: 129`), not 61!
        server
            .command_dispatcher
            .load()
            .execute_input(r#"datapack create fresh_pack "Created by test""#, &source)
            .expect("/datapack create must succeed for console/owner");
        let created_meta =
            std::fs::read_to_string(dir.path().join("datapacks/fresh_pack/pack.mcmeta"))
                .expect("pack.mcmeta must be created");
        let parsed: serde_json::Value = serde_json::from_str(&created_meta).unwrap();
        let expected_major = lodatium_data::game_version::DATA_PACK_FORMAT_MAJOR;
        assert_eq!(parsed["pack"]["min_format"], expected_major);
        assert_eq!(parsed["pack"]["max_format"], expected_major);
        assert!(parsed["pack"].get("pack_format").is_none());

        // 2. Newly created pack shows up in `/datapack list disabled` and `get_disabled_packs`.
        assert!(
            DatapackManager::get_disabled_packs(&server).contains(&"file/fresh_pack".to_owned())
        );
        let disabled_count = server
            .command_dispatcher
            .load()
            .execute_input("datapack list disabled", &source)
            .expect("/datapack list disabled must succeed");
        assert!(disabled_count >= 1);

        // 3. Disabling `vanilla` succeeds and suppresses built-in vanilla recipes!
        assert!(
            !server
                .recipe_manager
                .load_snapshot()
                .is_vanilla_suppressed("minecraft:stick")
        );
        server
            .command_dispatcher
            .load()
            .execute_input("datapack disable vanilla", &source)
            .expect("/datapack disable vanilla must succeed");
        assert!(
            !DatapackManager::get_enabled_packs(&server).contains(&"vanilla".to_owned()),
            "vanilla must be removed from enabled packs"
        );
        assert!(
            DatapackManager::get_available_packs(&server).contains(&"vanilla".to_owned()),
            "disabled vanilla must appear in available packs"
        );
        assert!(
            DatapackManager::get_disabled_packs(&server).contains(&"vanilla".to_owned()),
            "disabled vanilla must appear in disabled packs"
        );
        assert!(
            server
                .recipe_manager
                .load_snapshot()
                .is_vanilla_suppressed("minecraft:stick"),
            "disabling vanilla must suppress vanilla recipes"
        );

        // 4. Re-enabling `vanilla` restores vanilla recipes!
        server
            .command_dispatcher
            .load()
            .execute_input("datapack enable vanilla first", &source)
            .expect("/datapack enable vanilla first must succeed");
        assert_eq!(
            server
                .level_info
                .load()
                .data_packs
                .enabled
                .first()
                .map(String::as_str),
            Some("vanilla")
        );
        assert!(
            !server
                .recipe_manager
                .load_snapshot()
                .is_vanilla_suppressed("minecraft:stick"),
            "re-enabling vanilla must restore vanilla recipes"
        );

        // 5. Adding & attempting to enable a pack with a circular tag fails AND rolls back `level_info`!
        let broken = dir.path().join("datapacks/broken_tag_pack");
        std::fs::create_dir_all(broken.join("data/broken/tags/block")).unwrap();
        std::fs::write(
            broken.join("pack.mcmeta"),
            r#"{"pack":{"min_format":129,"max_format":129,"description":"Broken Pack"}}"#,
        )
        .unwrap();
        std::fs::write(
            broken.join("data/broken/tags/block/loop.json"),
            r##"{"values":["#broken:loop"]}"##,
        )
        .unwrap();
        let enable_broken = server
            .command_dispatcher
            .load()
            .execute_input("datapack enable file/broken_tag_pack", &source);
        assert!(
            enable_broken.is_err(),
            "enabling a pack with circular tags must fail"
        );
        assert!(
            !server
                .level_info
                .load()
                .data_packs
                .enabled
                .contains(&"file/broken_tag_pack".to_owned()),
            "failed enable must roll back level_info.data_packs.enabled"
        );

        server.shutdown().await;
    }

    #[test]
    fn level_dat_datapacks_and_features_persist_and_survive_missing_or_changed_packs() {
        use lodatium_world::world_info::WorldInfoReader;
        use lodatium_world::world_info::WorldInfoWriter;
        use lodatium_world::world_info::anvil::AnvilLevelInfo;

        let world = tempfile::tempdir().unwrap();
        let pack_a = world.path().join("datapacks/pack_a");
        let pack_b = world.path().join("datapacks/pack_b");
        std::fs::create_dir_all(&pack_a).unwrap();
        std::fs::create_dir_all(&pack_b).unwrap();
        std::fs::write(
            pack_a.join("pack.mcmeta"),
            r#"{"pack":{"min_format":129,"max_format":129,"description":"Pack A"}}"#,
        )
        .unwrap();
        std::fs::write(
            pack_b.join("pack.mcmeta"),
            r#"{"pack":{"min_format":129,"max_format":129,"description":"Pack B"}}"#,
        )
        .unwrap();

        // 1. Initial world creation with custom enabled/disabled + experimental pack.
        let mut level =
            lodatium_world::world_info::LevelData::default(lodatium_util::world_seed::Seed(42));
        level.data_packs.enabled = vec![
            "vanilla".to_owned(),
            "redstone_experiments".to_owned(),
            "file/pack_a".to_owned(),
        ];
        level.data_packs.disabled = vec!["file/pack_b".to_owned()];
        DatapackManager::configure_world_packs(world.path(), &mut level, true);
        assert!(
            level
                .enabled_features
                .contains(&"minecraft:redstone_experiments".to_owned())
        );
        assert!(level.data_packs.enabled.contains(&"file/pack_a".to_owned()));
        assert!(
            level
                .data_packs
                .disabled
                .contains(&"file/pack_b".to_owned())
        );

        AnvilLevelInfo
            .write_world_info(&level, world.path())
            .expect("write level.dat");

        // 2. Reload from disk: enabled, disabled, and enabled_features survive intact.
        let mut reloaded = AnvilLevelInfo
            .read_world_info(world.path())
            .expect("read level.dat");
        DatapackManager::configure_world_packs(world.path(), &mut reloaded, false);
        assert_eq!(reloaded.data_packs.enabled, level.data_packs.enabled);
        assert!(
            reloaded
                .data_packs
                .disabled
                .contains(&"file/pack_b".to_owned())
        );
        assert!(
            reloaded
                .enabled_features
                .contains(&"minecraft:redstone_experiments".to_owned())
        );

        // 3. Delete `pack_a` on disk (missing referenced pack) and corrupt `pack_b`'s metadata
        // (metadata change) — server restart must NOT crash or corrupt the world!
        std::fs::remove_dir_all(&pack_a).unwrap();
        std::fs::write(pack_b.join("pack.mcmeta"), "{not valid json").unwrap();

        let mut after_removal = AnvilLevelInfo
            .read_world_info(world.path())
            .expect("read level.dat after pack deletion");
        DatapackManager::configure_world_packs(world.path(), &mut after_removal, false);
        assert!(
            !after_removal
                .data_packs
                .enabled
                .contains(&"file/pack_a".to_owned()),
            "missing pack must be dropped cleanly on load"
        );
        assert!(
            after_removal
                .data_packs
                .enabled
                .contains(&"vanilla".to_owned()),
            "vanilla remains active"
        );
        assert!(
            after_removal
                .enabled_features
                .contains(&"minecraft:redstone_experiments".to_owned()),
            "persisted feature flags remain intact"
        );
        // Writing back succeeds with zero corruption.
        AnvilLevelInfo
            .write_world_info(&after_removal, world.path())
            .expect("re-write level.dat cleanly");
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn custom_jigsaw_structure_generates_blocks_and_is_locatable_by_id_and_tag() {
        use lodatium_data::Block;
        use lodatium_data::dimension::Dimension;
        use lodatium_nbt::{
            NbtCompound, nbt_compress::write_gzip_compound_tag_to_bytes, tag::NbtTag,
        };
        use lodatium_util::math::{position::BlockPos, vector2::Vector2};
        use lodatium_world::generation::generator::structure_finder::find_nearest_custom_structure_start;

        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("datapacks/shrine_pack");
        std::fs::create_dir_all(pack.join("data/shrine/structure")).unwrap();
        std::fs::create_dir_all(pack.join("data/shrine/worldgen/template_pool")).unwrap();
        std::fs::create_dir_all(pack.join("data/shrine/worldgen/structure")).unwrap();
        std::fs::create_dir_all(pack.join("data/shrine/worldgen/structure_set")).unwrap();
        std::fs::create_dir_all(pack.join("data/shrine/tags/worldgen/biome")).unwrap();
        std::fs::create_dir_all(pack.join("data/shrine/tags/worldgen/structure")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"min_format":129,"max_format":129,"description":"Custom Jigsaw Shrine"}}"#,
        )
        .unwrap();

        // Build a real gzipped Minecraft structure `.nbt` placing a 2-block-tall diamond pillar.
        let mut template_nbt = NbtCompound::new();
        template_nbt.put_int("DataVersion", 4325);
        template_nbt.put_list("size", vec![NbtTag::Int(3), NbtTag::Int(2), NbtTag::Int(3)]);
        let mut pal0 = NbtCompound::new();
        pal0.put_string("Name", "minecraft:diamond_block".to_owned());
        template_nbt.put_list("palette", vec![NbtTag::Compound(pal0)]);
        let make_block = |x: i32, y: i32, z: i32| {
            let mut b = NbtCompound::new();
            b.put_list("pos", vec![NbtTag::Int(x), NbtTag::Int(y), NbtTag::Int(z)]);
            b.put_int("state", 0);
            NbtTag::Compound(b)
        };
        template_nbt.put_list("blocks", vec![make_block(1, 0, 1), make_block(1, 1, 1)]);
        template_nbt.put_list("entities", Vec::new());
        let nbt_bytes = write_gzip_compound_tag_to_bytes(template_nbt).unwrap();
        std::fs::write(pack.join("data/shrine/structure/altar.nbt"), nbt_bytes).unwrap();

        std::fs::write(
            pack.join("data/shrine/worldgen/template_pool/altar.json"),
            r#"{
                "fallback": "minecraft:empty",
                "elements": [
                    {
                        "weight": 1,
                        "element": {
                            "element_type": "minecraft:single_pool_element",
                            "location": "shrine:altar",
                            "projection": "rigid",
                            "processors": "minecraft:empty"
                        }
                    }
                ]
            }"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/shrine/tags/worldgen/biome/has_altar.json"),
            r##"{"values": ["#minecraft:is_overworld"]}"##,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/shrine/tags/worldgen/structure/custom_altars.json"),
            r#"{"values": ["shrine:altar"]}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/shrine/worldgen/structure/altar.json"),
            r##"{
                "type": "minecraft:jigsaw",
                "biomes": "#shrine:has_altar",
                "step": "surface_structures",
                "spawn_overrides": {},
                "start_pool": "shrine:altar",
                "size": 1,
                "start_height": {"absolute": 200},
                "max_distance_from_center": 32,
                "use_expansion_hack": false
            }"##,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/shrine/worldgen/structure_set/altars.json"),
            r#"{
                "structures": [{"structure": "shrine:altar", "weight": 1}],
                "placement": {
                    "type": "minecraft:random_spread",
                    "spacing": 2,
                    "separation": 1,
                    "salt": 13579
                }
            }"#,
        )
        .unwrap();

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let source = crate::command::CommandSender::Console.into_source(&server);

        // 1. `/locate structure shrine:altar` and `/locate structure #shrine:custom_altars` succeed!
        server
            .command_dispatcher
            .load()
            .execute_input("locate structure shrine:altar", &source)
            .expect("/locate structure must find custom Jigsaw structure by ID");
        server
            .command_dispatcher
            .load()
            .execute_input("locate structure #shrine:custom_altars", &source)
            .expect("/locate structure must find custom Jigsaw structure by #tag");

        // 2. Locate exact chunk and verify chunk generation actually places the template's blocks!
        let overworld = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let world_gen = overworld.level.world_gen.load_full();
        let (located_pos, found_id) = find_nearest_custom_structure_start(
            BlockPos::ZERO,
            &["shrine:altar".to_owned()],
            16,
            &world_gen,
        )
        .expect("custom Jigsaw structure must be located near origin");
        assert_eq!(found_id, "shrine:altar");

        let chunk_x = located_pos.0.x >> 4;
        let chunk_z = located_pos.0.z >> 4;
        // Start pos sits at chunk corner `(chunk_x * 16, 200, chunk_z * 16)`, so random
        // 90/180/270-degree Jigsaw rotation can extend into `(chunk_x - 1, chunk_z)` or
        // `(chunk_x, chunk_z - 1)` — scanning this 2x2 neighborhood also tests cross-chunk
        // `custom_structure_references`!
        let mut diamond_blocks_placed = 0usize;
        for cx in (chunk_x - 1)..=chunk_x {
            for cz in (chunk_z - 1)..=chunk_z {
                diamond_blocks_placed += overworld
                    .level
                    .get_or_fetch_chunk(Vector2::new(cx, cz), |chunk| {
                        let mut count = 0usize;
                        for y in 195..=205 {
                            for x in 0..16 {
                                for z in 0..16 {
                                    if chunk.section.get_block_absolute_y(x, y, z)
                                        == Some(Block::DIAMOND_BLOCK.default_state.id)
                                    {
                                        count += 1;
                                    }
                                }
                            }
                        }
                        count
                    })
                    .await;
            }
        }
        assert!(
            diamond_blocks_placed >= 2,
            "custom Jigsaw template must place its diamond blocks into the generated chunk neighborhood (found {diamond_blocks_placed} around chunk ({chunk_x}, {chunk_z}))"
        );

        server.shutdown().await;
        lodatium_command::argument_types::resource_or_tag::replace_custom_structures(
            std::iter::empty(),
        );
        lodatium_world::generation::datapack_worldgen::set_datapack_worldgen(
            lodatium_world::generation::datapack_worldgen::DatapackWorldgenSnapshot::default(),
        );
    }

    #[tokio::test]
    async fn je_26_4_time_query_timeline_and_data_modify_from_entity_uuid_index() {
        let dir = tempfile::tempdir().unwrap();
        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let source = crate::command::CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();

        // 1. JE 26.4 `/time query <timeline> [repetitions]` (used by BACAP)
        dispatcher
            .execute_input("time set 25000", &source)
            .expect("time set 25000");
        let daytime = dispatcher
            .execute_input("time query minecraft:day", &source)
            .expect("/time query minecraft:day must succeed");
        assert_eq!(daytime, 1000);
        let days = dispatcher
            .execute_input("time query minecraft:day repetitions", &source)
            .expect("/time query minecraft:day repetitions must succeed");
        assert_eq!(days, 1);

        // 2. `/data modify storage ... set from entity <selector> UUID[0]` (used by Incendium)
        dispatcher
            .execute_input("summon minecraft:marker 0 80 0", &source)
            .expect("summon marker");
        let modified = dispatcher
            .execute_input(
                "data modify storage test:incendium uuid0 set from entity @e[type=minecraft:marker,limit=1] UUID[0]",
                &source,
            )
            .expect("/data modify ... set from entity ... UUID[0] must succeed");
        assert_eq!(modified, 1);
        dispatcher
            .execute_input("data get storage test:incendium uuid0", &source)
            .expect("copied UUID[0] integer must exist in storage");

        server.shutdown().await;
    }

    fn write_env_test_datapack(pack: &std::path::Path) {
        std::fs::create_dir_all(pack.join("data/minecraft/timeline")).unwrap();
        std::fs::create_dir_all(pack.join("data/minecraft/dimension_type")).unwrap();
        std::fs::create_dir_all(pack.join("data/minecraft/worldgen/biome")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"pack_format":61,"min_format":61,"max_format":999,"description":"env"}}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/minecraft/timeline/day.json"),
            r#"{
                "clock": "minecraft:overworld",
                "period_ticks": 24000,
                "tracks": {
                    "minecraft:gameplay/monsters_burn": {
                        "modifier": "override",
                        "keyframes": [
                            {"ticks": 0, "value": false},
                            {"ticks": 12000, "value": true}
                        ]
                    },
                    "minecraft:gameplay/sky_light_level": {
                        "modifier": "override",
                        "ease": "constant",
                        "keyframes": [
                            {"ticks": 0, "value": 3.0},
                            {"ticks": 12000, "value": 12.0}
                        ]
                    }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/minecraft/dimension_type/overworld.json"),
            r##"{
                "ambient_light": 0.0,
                "attributes": {
                    "minecraft:gameplay/cat_waking_up_gift_chance": 0.85,
                    "minecraft:gameplay/eyeblossom_open": "true"
                },
                "coordinate_scale": 1.0,
                "has_ceiling": false,
                "has_skylight": true,
                "height": 384,
                "infiniburn": "#minecraft:infiniburn_overworld",
                "logical_height": 384,
                "min_y": -64,
                "monster_spawn_block_light_limit": 0,
                "monster_spawn_light_level": 0,
                "natural": true,
                "piglin_safe": false,
                "respawn_anchor_works": false,
                "timelines": "#minecraft:in_overworld"
            }"##,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/minecraft/worldgen/biome/plains.json"),
            r#"{
                "attributes": {
                    "minecraft:gameplay/snow_golem_melts": true,
                    "minecraft:gameplay/surface_slime_spawn_chance": 0.9
                },
                "downfall": 0.4,
                "effects": {"water_color": 4159204},
                "has_precipitation": true,
                "temperature": 0.8
            }"#,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn datapack_environment_attributes_and_timelines_override_world_queries() {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("datapacks").join("env_test");
        write_env_test_datapack(&pack);

        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let overworld =
            server.get_world_from_dimension(&lodatium_data::dimension::Dimension::OVERWORLD);
        let attrs = overworld.environment_attributes();

        overworld
            .level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .time_of_day = 1000;
        assert!(!attrs.get_dimension_value_bool(
            lodatium_data::environment_attribute::EnvironmentAttribute::GameplayMonstersBurn
        ));
        assert!(
            (attrs.get_dimension_value_f32(
                lodatium_data::environment_attribute::EnvironmentAttribute::GameplaySkyLightLevel
            ) - 3.0)
                .abs()
                < 1e-4
        );
        assert!(
            (attrs.get_dimension_value_f32(
                lodatium_data::environment_attribute::EnvironmentAttribute::GameplayCatWakingUpGiftChance
            ) - 0.85)
                .abs()
                < 1e-4
        );
        assert_eq!(
            attrs.get_dimension_value_tri_state(
                lodatium_data::environment_attribute::EnvironmentAttribute::GameplayEyeblossomOpen
            ),
            Some(true)
        );

        overworld
            .level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .time_of_day = 13000;
        assert!(attrs.get_dimension_value_bool(
            lodatium_data::environment_attribute::EnvironmentAttribute::GameplayMonstersBurn
        ));
        assert!(
            (attrs.get_dimension_value_f32(
                lodatium_data::environment_attribute::EnvironmentAttribute::GameplaySkyLightLevel
            ) - 12.0)
                .abs()
                < 1e-4
        );

        let reg = server.datapack_manager.environment_registry();
        let plains_ov = reg
            .biome_overrides
            .get("minecraft:plains")
            .expect("plains biome override must be loaded");
        assert!(plains_ov.apply_bool(
            lodatium_data::environment_attribute::EnvironmentAttribute::GameplaySnowGolemMelts,
            false
        ));
        assert!(
            (plains_ov.apply_f32(
                lodatium_data::environment_attribute::EnvironmentAttribute::GameplaySurfaceSlimeSpawnChance,
                0.0
            ) - 0.9)
                .abs()
                < 1e-4
        );

        server.shutdown().await;
    }

    fn write_dyn_reg_test_datapack(root: &std::path::Path) {
        let pack = root.join("datapacks/dyn_reg_test");
        let ns = pack.join("data/dyn_reg_test");
        for sub in [
            "jukebox_song",
            "instrument",
            "painting_variant",
            "trim_material",
            "trim_pattern",
            "banner_pattern",
            "enchantment",
        ] {
            std::fs::create_dir_all(ns.join(sub)).unwrap();
        }
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"pack_format":61,"description":"dynamic registries test"}}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("jukebox_song/custom_song.json"),
            r#"{"comparator_output":11,"description":{"text":"Custom"},"length_in_seconds":15.0,"sound_event":"dyn_reg_test:music.custom"}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("instrument/custom_horn.json"),
            r#"{"description":{"text":"Horn"},"range":128.0,"sound_event":"dyn_reg_test:horn.custom","use_duration":4.0}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("painting_variant/custom_mural.json"),
            r#"{"asset_id":"dyn_reg_test:custom_mural","width":3,"height":2}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("trim_material/custom_mat.json"),
            r#"{"asset_name":"custom_mat","description":{"text":"Custom Mat"}}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("trim_pattern/custom_pat.json"),
            r#"{"asset_id":"dyn_reg_test:custom_pat","description":{"text":"Custom Pat"}}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("banner_pattern/custom_banner.json"),
            r#"{"asset_id":"dyn_reg_test:custom_banner","translation_key":"block.dyn_reg_test.banner.custom"}"#,
        )
        .unwrap();
        std::fs::write(
            ns.join("enchantment/custom_strike.json"),
            r##"{"description":{"text":"Custom Strike"},"supported_items":"#minecraft:enchantable/sharp_weapon","weight":1,"max_level":3,"min_cost":{"base":1,"per_level_above_first":1},"max_cost":{"base":10,"per_level_above_first":1},"anvil_cost":1,"slots":["mainhand"],"effects":{"minecraft:damage":[{"effect":{"type":"minecraft:add","value":{"type":"minecraft:linear","base":2.0,"per_level_above_first":1.5}}}]}}"##,
        )
        .unwrap();
    }

    fn assert_dyn_reg_codecs_and_banner(
        player: &std::sync::Arc<crate::entity::player::Player>,
        sword_ench: &lodatium_data::data_component_impl::EnchantmentsImpl,
    ) {
        use lodatium_data::data_component::DataComponent;
        use lodatium_data::data_component_impl::{
            BannerPatternHolder, BannerPatternsImpl, EnchantmentsImpl, PaintingVariantImpl,
            ProvidesTrimMaterialImpl, TrimImpl,
        };
        use lodatium_data::item::Item;
        use lodatium_data::item_stack::ItemStack;
        use lodatium_inventory::Inventory;
        use lodatium_inventory::loom_screen_handler::LoomScreenHandler;
        use lodatium_nbt::tag::NbtTag;
        use lodatium_protocol::codec::data_component as dc_codec;
        use std::borrow::Cow;

        let pv = PaintingVariantImpl {
            value: Cow::Borrowed("dyn_reg_test:custom_mural"),
        };
        let mut buf = Vec::new();
        dc_codec::serialize(DataComponent::PaintingVariant, &pv, &mut buf).unwrap();
        let decoded_pv =
            dc_codec::deserialize(DataComponent::PaintingVariant, &mut buf.as_slice()).unwrap();
        assert_eq!(
            decoded_pv
                .as_any()
                .downcast_ref::<PaintingVariantImpl>()
                .unwrap()
                .value,
            "dyn_reg_test:custom_mural"
        );

        let trim = TrimImpl {
            material: NbtTag::String("dyn_reg_test:custom_mat".into()),
            pattern: NbtTag::String("dyn_reg_test:custom_pat".into()),
        };
        let mut buf = Vec::new();
        dc_codec::serialize(DataComponent::Trim, &trim, &mut buf).unwrap();
        let decoded_trim = dc_codec::deserialize(DataComponent::Trim, &mut buf.as_slice()).unwrap();
        assert_eq!(
            decoded_trim.as_any().downcast_ref::<TrimImpl>().unwrap(),
            &trim
        );
        let ptm = ProvidesTrimMaterialImpl {
            material: Cow::Borrowed("dyn_reg_test:custom_mat"),
        };
        let mut buf = Vec::new();
        dc_codec::serialize(DataComponent::ProvidesTrimMaterial, &ptm, &mut buf).unwrap();
        let decoded_ptm =
            dc_codec::deserialize(DataComponent::ProvidesTrimMaterial, &mut buf.as_slice())
                .unwrap();
        assert_eq!(
            decoded_ptm
                .as_any()
                .downcast_ref::<ProvidesTrimMaterialImpl>()
                .unwrap(),
            &ptm
        );

        let bp_tag = NbtTag::List(vec![NbtTag::Compound({
            let mut c = lodatium_nbt::compound::NbtCompound::new();
            c.put_string("pattern", "dyn_reg_test:custom_banner".to_owned());
            c.put_string("color", "red".to_owned());
            c
        })]);
        let bp = BannerPatternsImpl::read_data(&bp_tag).expect("custom banner pattern must decode");
        assert!(matches!(
            &bp.layers[0].pattern,
            BannerPatternHolder::Inline { asset_id, .. }
                if asset_id.to_string() == "dyn_reg_test:custom_banner"
        ));
        let mut loom = LoomScreenHandler::new(0, player.inventory());
        loom.input_inventory
            .set_stack(0, ItemStack::new(1, &Item::WHITE_BANNER));
        loom.input_inventory
            .set_stack(1, ItemStack::new(1, &Item::RED_DYE));
        loom.select_pattern("dyn_reg_test:custom_banner");
        let loom_out = loom.output_inventory.get_stack(0);
        let loom_bp = loom_out
            .get_data_component::<BannerPatternsImpl>()
            .expect("loom must apply custom banner pattern");
        assert!(matches!(
            &loom_bp.layers[0].pattern,
            BannerPatternHolder::Inline { asset_id, .. }
                if asset_id.to_string() == "dyn_reg_test:custom_banner"
        ));

        let mut buf = Vec::new();
        dc_codec::serialize(DataComponent::Enchantments, sword_ench, &mut buf).unwrap();
        let decoded_comp =
            dc_codec::deserialize(DataComponent::Enchantments, &mut buf.as_slice()).unwrap();
        let decoded_ench = decoded_comp
            .as_any()
            .downcast_ref::<EnchantmentsImpl>()
            .unwrap();
        assert_eq!(
            decoded_ench.enchantment[0].0.name,
            "dyn_reg_test:custom_strike"
        );
        assert_eq!(decoded_ench.enchantment[0].1, 2);
    }

    #[tokio::test]
    async fn datapack_dynamic_registries_work_in_gameplay() {
        use crate::block::entities::jukebox::JukeboxBlockEntity;
        use crate::enchantment::EnchantmentHelper;
        use crate::entity::ai::test_support::java_sound_recipient;
        use crate::entity::decoration::painting::PaintingEntity;
        use crate::item::ItemBehaviour;
        use crate::item::items::goat_horn::GoatHornItem;
        use lodatium_data::data_component_impl::{
            EnchantmentsImpl, InstrumentImpl, JukeboxPlayableImpl,
        };
        use lodatium_data::item::Item;
        use lodatium_data::item_stack::ItemStack;
        use lodatium_data::registry_runtime;
        use lodatium_inventory::Inventory;
        use lodatium_nbt::tag::NbtTag;
        use lodatium_util::Hand;
        use lodatium_util::math::position::BlockPos;
        use std::borrow::Cow;

        let dir = tempfile::tempdir().unwrap();
        write_dyn_reg_test_datapack(dir.path());
        let _lock = SERVER_TEST_LOCK.lock().await;
        let server = test_server(dir.path()).await;
        let world = server.worlds.load().first().cloned().unwrap();

        let playable =
            JukeboxPlayableImpl::read_data(&NbtTag::String("dyn_reg_test:custom_song".into()))
                .expect("custom jukebox song must decode");
        assert_eq!(playable.song, "dyn_reg_test:custom_song");
        let mut disc = ItemStack::new(1, &Item::MUSIC_DISC_CAT);
        disc.set_data_component(playable);
        let jukebox = JukeboxBlockEntity::new(BlockPos::new(0, 64, 0));
        jukebox.set_the_item(&world, disc);
        assert!(jukebox.is_playing());
        assert_eq!(jukebox.get_comparator_output(), 11);

        let (player, _peer) = java_sound_recipient(&server, &world, "dyn_reg_player").unwrap();
        let mut horn = ItemStack::new(1, &Item::GOAT_HORN);
        horn.set_data_component(InstrumentImpl {
            instrument: Cow::Borrowed("dyn_reg_test:custom_horn"),
        });
        player.inventory().set_stack(0, horn);
        GoatHornItem.normal_use_with_hand(&Item::GOAT_HORN, &player, 0.0, 0.0, Hand::Right);
        assert!(player.is_on_cooldown(Item::GOAT_HORN.registry_key));

        let (raw_id, w, h) = PaintingEntity::resolve_variant("dyn_reg_test:custom_mural")
            .expect("custom painting variant must resolve");
        assert_eq!((w, h), (3, 2));
        assert!(raw_id >= lodatium_data::painting_variant::PaintingVariant::all().len() as u32);

        let ench = lodatium_data::Enchantment::from_name("dyn_reg_test:custom_strike")
            .expect("custom enchantment must resolve");
        assert_eq!(ench.max_level, 3);
        assert!(ench.can_enchant(&Item::DIAMOND_SWORD));
        let mut sword = ItemStack::new(1, &Item::DIAMOND_SWORD);
        sword.enchant(ench, 2);
        let modified = EnchantmentHelper::modify_damage(&sword, 10.0);
        assert!(
            (modified - 13.5).abs() < 1e-4,
            "expected 13.5, got {modified}"
        );
        let comp = sword.get_data_component::<EnchantmentsImpl>().unwrap();
        assert_dyn_reg_codecs_and_banner(&player, comp);

        server.shutdown().await;
        registry_runtime::clear();
    }
}
