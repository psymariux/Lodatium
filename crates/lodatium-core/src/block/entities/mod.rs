use std::{
    any::Any,
    cell::RefCell,
    sync::{
        Arc, Mutex, OnceLock, PoisonError, RwLock, Weak,
        atomic::{AtomicI64, Ordering},
    },
};

use lodatium_data::data_component_impl::{ContainerImpl, ContainerLootImpl, LockImpl};
use lodatium_data::item_stack::ItemStack;
use lodatium_data::{Block, block_properties::BLOCK_ENTITY_TYPES};
use lodatium_nbt::compound::NbtCompound;
use lodatium_util::math::position::BlockPos;

use crate::entity::{EntityBase, player::Player};
use crate::plugin::api::events::world::loot_generate::LootGenerateEvent;
use crate::world::World;
use crate::world::loot::{
    LootContextParameters, generate_loot_from_handle, unpack_loot_into_slots,
};
use lodatium_data::BlockStateId;
use lodatium_inventory::Inventory;
use lodatium_inventory::player::player_inventory::PlayerInventory;
use lodatium_inventory::screen_handler::{
    InventoryPlayer, ScreenHandlerFactory, SharedScreenHandler,
};
use lodatium_util::text::TextComponent;

pub mod barrel;
pub mod beacon;
pub mod bed;
pub mod bedrock;
pub mod bell;
pub mod blasting_furnace;
pub mod brewing_stand;
pub mod chest;
pub mod chest_like_block_entity;
pub mod chiseled_bookshelf;
pub mod command_block;
pub mod comparator;
pub mod daylight_detector;
pub mod dropper;
pub mod end_portal;
pub mod ender_chest;
pub mod furnace;
pub mod furnace_like_block_entity;
pub mod hopper;
pub mod jigsaw_block;
pub mod jukebox;
pub mod lectern;
pub mod map;
pub mod mob_spawner;
pub mod piston;
pub mod shulker_box;
pub mod sign;
pub mod smoker;
pub mod trapped_chest;

pub mod banner;
pub mod beehive;
pub mod brushable_block;
pub mod calibrated_sculk_sensor;
pub mod campfire;
pub mod conduit;
pub mod copper_golem_statue;
pub mod crafter;
pub mod creaking_heart;
pub mod decorated_pot;
pub mod dispenser;
pub mod enchanting_table;
pub mod end_gateway;
pub mod hanging_sign;
pub mod potent_sulfur;
pub mod sculk_catalyst;
pub mod sculk_sensor;
pub mod sculk_shrieker;
pub mod shelf;
pub mod skull;
pub(crate) mod spawn_data;
pub mod structure_block;
pub mod test_block;
pub mod test_instance_block;
pub mod trial_spawner;
pub mod vault;

pub use furnace_like_block_entity::ExperienceContainer;
pub use lodatium_inventory::PropertyDelegate;

pub trait BlockEntity: Any + Send + Sync {
    fn write_nbt(&self, nbt: &mut NbtCompound);
    fn from_nbt(nbt: &NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized;
    fn is_ticking(&self) -> bool {
        false
    }
    fn tick(&self, _world: &Arc<World>) {}
    fn requires_serial_tick(&self) -> bool {
        self.game_event_listener().is_some()
    }
    fn game_event_listener(&self) -> Option<&dyn crate::world::game_event::GameEventListener> {
        None
    }
    fn pre_remove_side_effects(&self, _world: &Arc<World>, _state: BlockStateId) {}
    fn resource_location(&self) -> &'static str;
    fn get_position(&self) -> BlockPos;

    /// The pending loot table of a container that keeps it in a [`PendingLoot`].
    fn pending_loot(&self) -> Option<&PendingLoot> {
        None
    }

    /// Clears the pending loot-table key and runs `generate` with it and the seed.
    /// Implementations reserve the one-time unpack under the loot lock, release both container
    /// locks before generation, then place into still-empty slots.
    fn unpack_loot_table_with(&self, _generate: &mut dyn FnMut(String, i64) -> Vec<ItemStack>) {}

    /// Returns `true` if this block entity has a pending deferred loot table that has
    /// not yet been unpacked. Does not consume the loot table.
    fn has_loot_table(&self) -> bool {
        self.pending_loot().is_some_and(PendingLoot::is_pending)
    }

    /// Vanilla `getLootTable`: the pending loot table key, without consuming it.
    fn loot_table_key(&self) -> Option<String> {
        self.pending_loot().and_then(PendingLoot::key)
    }

    fn write_internal(&self, nbt: &mut NbtCompound) {
        nbt.put_string("id", self.resource_location().to_string());
        let position = self.get_position();
        nbt.put_int("x", position.0.x);
        nbt.put_int("y", position.0.y);
        nbt.put_int("z", position.0.z);
        self.write_nbt(nbt);
    }
    fn get_id(&self) -> u32 {
        let name = self
            .resource_location()
            .split(':')
            .next_back()
            .unwrap_or("");
        block_entity_type_ids().get(name).copied().unwrap_or(0)
    }

    /// Obtain NBT data for sending to the client in `ChunkData`
    fn chunk_data_nbt(&self) -> Option<NbtCompound> {
        None
    }

    /// NBT for the block entity update packet. `None` sends no packet, like a vanilla block
    /// entity without `getUpdatePacket`.
    fn update_packet_nbt(&self) -> Option<NbtCompound> {
        self.chunk_data_nbt()
    }

    /// Obtain block actor NBT for fields Bedrock does not include in its block state.
    fn bedrock_block_actor_data(&self, _state_id: BlockStateId) -> Option<NbtCompound> {
        None
    }

    fn get_inventory(self: Arc<Self>) -> Option<Arc<dyn Inventory>> {
        None
    }

    /// Vanilla `Container.stillValidBlockEntity`.
    fn still_valid_for(&self, player: &crate::entity::player::Player) -> bool {
        let position = self.get_position();
        player
            .world()
            .get_live_block_entity(&position)
            .is_some_and(|current| std::ptr::addr_eq(current.as_ref(), self))
            && player.can_interact_with_block_at(&position, 4.0)
    }

    /// Vanilla `Container`: the inventory hoppers, droppers and crafters move items through.
    ///
    /// Hoppers on parallel threads write through `Inventory::update_stack`, so the returned
    /// inventory must override it with one lock for read and write (`update_locked_stack`).
    fn get_container(self: Arc<Self>) -> Option<Arc<dyn Inventory>> {
        self.get_inventory()
    }

    /// Copies the block entity's state on the item stack dropped for it.
    fn collect_item_components(&self, _stack: &mut ItemStack) {}

    fn is_loot_item(&self, block: &Block, stack: &ItemStack) -> bool {
        Block::from_item_id(stack.item.id) == Some(block)
    }

    /// Copies components onto a loot-table block drop, with the mining tool when available.
    fn collect_loot_components(&self, stack: &mut ItemStack, _tool: Option<&ItemStack>) {
        self.collect_item_components(stack);
    }

    /// Components included even when picking without block entity data.
    fn collect_clone_item_components(&self, _stack: &mut ItemStack) {}

    /// Copies all implicit components onto a Creative Ctrl+Pick Block item stack (`BlockEntity.collectComponents`).
    fn collect_pick_item_components(&self, stack: &mut ItemStack) {
        self.collect_item_components(stack);
    }

    /// Removes NBT keys already carried as implicit item components.
    fn remove_components_from_tag(&self, nbt: &mut NbtCompound) {
        if self.pending_loot().is_some() {
            nbt.child_tags.remove("LootTable");
            nbt.child_tags.remove("LootTableSeed");
        }
    }

    /// Restores the state from the item stack the block was placed from.
    fn apply_item_components(&self, _stack: &ItemStack) {}

    fn get_lock(&self) -> Option<lodatium_data::data_component_impl::LockImpl> {
        None
    }

    fn get_custom_name(&self) -> Option<lodatium_util::text::TextComponent> {
        None
    }

    fn drops_for_creative_player(&self) -> bool {
        false
    }

    fn set_block_state(&mut self, _block_state: BlockStateId) {}

    fn set_world(&self, world: Weak<World>) {
        if let Some(loot) = self.pending_loot() {
            let _ = loot.world.set(world);
        }
    }

    /// Runs instance-specific `BlockEntity.setChanged` effects after a live edit.
    fn set_changed(&self, _world: &Arc<World>) {}

    /// Runs post-load side effects matching vanilla `BlockEntity.loadAdditional` when NBT is
    /// applied to a live block entity in a world.
    fn on_nbt_loaded(&self, _world: &Arc<World>, _previous: Option<&dyn BlockEntity>) {}

    fn on_block_replaced(self: Arc<Self>, world: &Arc<World>, position: &BlockPos) {
        // An entity decoded just for this removal has no world yet, and emptying it rolls the loot.
        if self.pending_loot().is_some() {
            self.set_world(Arc::downgrade(world));
        }
        if let Some(inventory) = self.get_inventory() {
            world.scatter_inventory(position, &inventory);
        }
    }

    fn on_player_destroyed(
        &self,
        _world: &Arc<World>,
        _state: BlockStateId,
        _player: &Arc<crate::entity::player::Player>,
        _tool: &ItemStack,
    ) {
    }
    fn is_dirty(&self) -> bool {
        false
    }

    /// Returns whether this block entity differs from its saved NBT snapshot.
    ///
    /// Entities with ticking timers that avoid setting the dirty flag every tick
    /// override this to compare their live timer state at save boundaries.
    fn has_unsaved_changes(&self, _saved: &NbtCompound) -> bool {
        self.is_dirty()
    }

    fn clear_dirty(&self) {}

    /// Same idea as [`Self::is_dirty`]/[`Self::clear_dirty`], tracked separately.
    fn is_comparator_dirty(&self) -> bool {
        false
    }

    fn clear_comparator_dirty(&self) {}

    fn as_any(&self) -> &dyn Any;
    fn to_property_delegate(self: Arc<Self>) -> Option<Arc<dyn PropertyDelegate>> {
        None
    }
    fn to_experience_container(self: Arc<Self>) -> Option<Arc<dyn ExperienceContainer>> {
        None
    }

    /// Called when detached, including chunk unloads and replacements that suppress drops.
    fn set_removed(&self, _world: &World) {}
}

fn block_entity_type_ids() -> &'static rustc_hash::FxHashMap<&'static str, u32> {
    static IDS: std::sync::OnceLock<rustc_hash::FxHashMap<&'static str, u32>> =
        std::sync::OnceLock::new();
    IDS.get_or_init(|| {
        BLOCK_ENTITY_TYPES
            .iter()
            .enumerate()
            .map(|(index, &name)| (name, index as u32))
            .collect()
    })
}

/// Vanilla `RandomizableContainer`: the loot table a container has not rolled yet.
#[derive(Default)]
pub struct PendingLoot {
    table: Mutex<Option<String>>,
    seed: AtomicI64,
    world: OnceLock<Weak<World>>,
}

impl PendingLoot {
    /// Vanilla `tryLoadLootTable`. A container with a pending table reads no items.
    #[must_use]
    pub fn from_nbt(nbt: &NbtCompound) -> Self {
        Self {
            table: Mutex::new(nbt.get_string("LootTable").map(ToString::to_string)),
            seed: AtomicI64::new(nbt.get_numeric_long("LootTableSeed").unwrap_or(0)),
            world: OnceLock::new(),
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn key(&self) -> Option<String> {
        self.table().clone()
    }

    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.table().is_some()
    }

    /// Vanilla `trySaveLootTable`: writes a pending table, which then replaces the items.
    pub fn write_nbt(&self, nbt: &mut NbtCompound) -> bool {
        let Some(key) = self.key() else {
            return false;
        };
        nbt.put_string("LootTable", key);
        let seed = self.seed.load(Ordering::Relaxed);
        if seed != 0 {
            nbt.put_long("LootTableSeed", seed);
        }
        true
    }

    /// Takes the table of the placed item, returns whether it had one.
    pub fn apply_item_component(&self, stack: &ItemStack) -> bool {
        let Some(loot) = stack.get_data_component::<ContainerLootImpl>() else {
            return false;
        };
        let mut table = self.table();
        self.seed.store(loot.seed, Ordering::Relaxed);
        *table = Some(loot.loot_table.clone());
        true
    }

    pub fn collect_item_component(&self, stack: &mut ItemStack) {
        if let Some(loot_table) = self.key() {
            stack.set_data_component(ContainerLootImpl {
                loot_table,
                seed: self.seed.load(Ordering::Relaxed),
            });
        }
    }

    /// Rolls the pending table into `items`, returns whether there was one.
    pub fn unpack_into<const N: usize>(
        &self,
        items: &RwLock<[ItemStack; N]>,
        generate: &mut dyn FnMut(String, i64) -> Vec<ItemStack>,
    ) -> bool {
        unpack_loot_into_slots(
            &self.table,
            self.seed.load(Ordering::Relaxed),
            items,
            generate,
        )
        .is_some()
    }
}

thread_local! {
    /// Containers (world address, position) whose `LootGenerateEvent` is being handled on this thread.
    static LOOT_EVENT_DISPATCH: RefCell<Vec<(usize, BlockPos)>> = const { RefCell::new(Vec::new()) };
}

/// Keeps a container in [`LOOT_EVENT_DISPATCH`] while its event fires, also if a handler panics.
struct LootEventDispatch;

impl LootEventDispatch {
    fn enter(container: (usize, BlockPos)) -> Self {
        LOOT_EVENT_DISPATCH.with_borrow_mut(|containers| containers.push(container));
        Self
    }
}

impl Drop for LootEventDispatch {
    fn drop(&mut self) {
        LOOT_EVENT_DISPATCH.with_borrow_mut(Vec::pop);
    }
}

/// Vanilla `RandomizableContainer.unpackLootTable`: fills the container from its pending loot table once.
pub(crate) fn unpack_loot_table(world: &World, entity: &dyn BlockEntity, player: Option<&Player>) {
    // Fired before the loot lock -> a handler reading this container would unpack it again.
    // A cancel still clears the key, the container just stays empty.
    // TODO let `LootGenerateEvent` carry the container, context and generated items so a plugin can edit the loot.
    // TODO concurrent first unpacks on different threads each fire the event, only the one that takes the
    // key decides. One event per unpack needs an "unpacking" loot state that other threads wait on.
    let container = (std::ptr::from_ref(world) as usize, entity.get_position());
    // A handler reading this container lands here again: it stays packed, the outer call decides.
    if LOOT_EVENT_DISPATCH.with_borrow(|containers| containers.contains(&container)) {
        return;
    }
    let cancelled_key = entity.loot_table_key().filter(|key| {
        let _dispatch = LootEventDispatch::enter(container);
        world.cancelled_by_plugin(|| LootGenerateEvent::new(key.clone()))
    });
    let mut unpacked = None;
    entity.unpack_loot_table_with(&mut |loot_key, seed| {
        // The cancel only covers the key the event saw.
        let items = if cancelled_key.as_deref() == Some(loot_key.as_str()) {
            Vec::new()
        } else {
            generate_container_loot(world, entity, player, &loot_key, seed)
        };
        unpacked = Some(loot_key);
        items
    });
    // Outside the loot lock: advancement handlers must not run while it is held.
    // TODO vanilla `CriteriaTriggers.GENERATE_LOOT` runs before `setLootTable(null)` and `LootTable.fill`.
    if let (Some(player), Some(loot_key)) = (player, unpacked) {
        player.trigger_advancement(
            crate::entity::player::advancement::trigger::AdvancementTrigger::PlayerGeneratesContainerLoot {
                loot_table_id: loot_key,
            },
        );
    }
}

fn generate_container_loot(
    world: &World,
    entity: &dyn BlockEntity,
    player: Option<&Player>,
    loot_key: &str,
    seed: i64,
) -> Vec<ItemStack> {
    // Vanilla resolves an unknown key to `LootTable.EMPTY`: the key is cleared, nothing is placed.
    let Some(table) = world.get_loot_table(loot_key) else {
        return Vec::new();
    };
    let params = LootContextParameters {
        world: Some(world),
        // Vanilla `ORIGIN` is `Vec3.atCenterOf` of the block being unpacked.
        position: Some(entity.get_position().to_centered_f64()),
        this_entity: player.map(|player| player as &dyn EntityBase),
        luck: player.map_or(0.0, |player| {
            player
                .living_entity
                .get_attribute_value(&lodatium_data::attributes::Attributes::LUCK)
                as f32
        }),
        ..Default::default()
    };
    generate_loot_from_handle(&table, seed, &params)
}

/// Vanilla `unpackLootTable(null)`, which the container accessors run before touching a slot.
/// Call it before taking the items lock.
pub(crate) fn unpack_pending_loot(entity: &dyn BlockEntity) {
    if let Some(loot) = entity.pending_loot()
        && loot.is_pending()
        && let Some(world) = loot.world.get().and_then(Weak::upgrade)
    {
        unpack_loot_table(&world, entity, None);
    }
}

/// Vanilla `RandomizableContainerBlockEntity.createMenu`: the loot is rolled for the player before
/// `menu` reads the slots. Runs after the lock check in `open_handled_screen`.
struct LootScreenFactory<M> {
    /// Both halves of a double chest.
    containers: Vec<Arc<dyn BlockEntity>>,
    player: Arc<Player>,
    menu: M,
}

impl<M: ScreenHandlerFactory> ScreenHandlerFactory for LootScreenFactory<M> {
    fn create_screen_handler(
        &self,
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        player: &dyn InventoryPlayer,
    ) -> Option<SharedScreenHandler> {
        // Vanilla `canOpen`: a spectator must not roll the loot.
        if player.is_spectator() && self.containers.iter().any(|c| c.has_loot_table()) {
            return None;
        }
        for container in &self.containers {
            unpack_loot_table(&self.player.world(), container.as_ref(), Some(&self.player));
        }
        self.menu
            .create_screen_handler(sync_id, player_inventory, player)
    }

    fn get_display_name(&self) -> TextComponent {
        self.menu.get_display_name()
    }
}

pub(crate) fn loot_screen_factory(
    containers: Vec<Arc<dyn BlockEntity>>,
    player: &Arc<Player>,
    menu: impl ScreenHandlerFactory + 'static,
) -> Box<dyn ScreenHandlerFactory> {
    Box::new(LootScreenFactory {
        containers,
        player: player.clone(),
        menu,
    })
}

/// Shared `BaseContainerBlockEntity` / `BeaconBlockEntity` `CustomName` + `lock` state (`26.3`).
#[derive(Default)]
pub struct ContainerMetadata {
    pub custom_name: std::sync::Mutex<Option<lodatium_util::text::TextComponent>>,
    pub lock: std::sync::Mutex<Option<lodatium_data::data_component_impl::LockImpl>>,
}

// NbtPredicate accepts compounds but vanilla saves custom_data predicates as SNBT.
// Exact lock components need the same representation on both sides of the comparison.
fn decode_lock(lock: &mut LockImpl) {
    use lodatium_command::{snbt::SnbtParser, string_reader::StringReader};
    use lodatium_nbt::tag::NbtTag;

    fn decode_item(item: &mut NbtCompound) {
        if let Some(NbtTag::Compound(components)) = item.child_tags.get_mut("components") {
            for (name, value) in &mut components.child_tags {
                match (name.strip_prefix("minecraft:").unwrap_or(name), value) {
                    ("lock", NbtTag::Compound(nested)) => decode_item(nested),
                    ("bundle_contents", NbtTag::List(items)) => {
                        for item in items {
                            if let NbtTag::Compound(item) = item {
                                decode_item(item);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let Some(NbtTag::Compound(tests)) = item.child_tags.get_mut("predicates") else {
            return;
        };
        for (id, value) in &mut tests.child_tags {
            match (id.strip_prefix("minecraft:").unwrap_or(id), &mut *value) {
                ("custom_data", NbtTag::String(snbt)) => {
                    let mut reader = StringReader::new(snbt.as_ref());
                    if let Ok(parsed @ NbtTag::Compound(_)) =
                        SnbtParser::parse_for_commands(&mut reader)
                        && reader.remaining_part().trim().is_empty()
                    {
                        *value = parsed;
                    }
                }
                ("container" | "bundle_contents", NbtTag::Compound(contents)) => {
                    let Some(NbtTag::Compound(items)) = contents.child_tags.get_mut("items") else {
                        continue;
                    };
                    for field in ["contains", "count"] {
                        let Some(NbtTag::List(entries)) = items.child_tags.get_mut(field) else {
                            continue;
                        };
                        for entry in entries {
                            if let NbtTag::Compound(entry) = entry {
                                if field == "contains" {
                                    decode_item(entry);
                                } else if let Some(NbtTag::Compound(test)) =
                                    entry.child_tags.get_mut("test")
                                {
                                    decode_item(test);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    decode_item(&mut lock.predicate);
}

pub(crate) fn can_unlock(lock: &LockImpl, mut key: ItemStack) -> bool {
    use lodatium_data::data_component::DataComponent;
    use lodatium_data::data_component_impl::{BundleContentsImpl, ContainerImpl, get_mut};

    fn decode_key(stack: &mut ItemStack) {
        // Materializing default components would change exact stack comparisons.
        for (id, value) in &mut stack.patch {
            let Some(value) = value.as_deref_mut() else {
                continue;
            };
            match id {
                DataComponent::Lock => decode_lock(get_mut(value)),
                DataComponent::Container => {
                    for (_, item) in &mut get_mut::<ContainerImpl>(value).items {
                        decode_key(item);
                    }
                }
                DataComponent::BundleContents => {
                    for item in &mut get_mut::<BundleContentsImpl>(value).items {
                        decode_key(item);
                    }
                }
                _ => {}
            }
        }
    }

    decode_key(&mut key);
    lock.unlocks_with(&key)
}

impl ContainerMetadata {
    #[must_use]
    pub fn from_nbt(nbt: &NbtCompound) -> Self {
        let custom_name = nbt
            .get("CustomName")
            .or_else(|| nbt.get("custom_name"))
            .and_then(lodatium_data::data_component_impl::CustomNameImpl::read_data)
            .map(|c| c.name);
        let mut lock = nbt
            .get("lock")
            .or_else(|| nbt.get("Lock"))
            .and_then(LockImpl::read_data);
        if let Some(lock) = &mut lock {
            decode_lock(lock);
        }
        Self {
            custom_name: std::sync::Mutex::new(custom_name),
            lock: std::sync::Mutex::new(lock),
        }
    }

    pub fn write_nbt(&self, nbt: &mut NbtCompound) {
        use lodatium_data::data_component_impl::{CustomNameImpl, DataComponentImpl};
        if let Some(name) = self
            .custom_name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            nbt.put("CustomName", CustomNameImpl { name }.write_data());
        }
        if let Some(lock) = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            nbt.put("lock", lock.write_data());
        }
    }

    pub fn apply_item_components(&self, stack: &ItemStack) {
        if let Some(name) =
            stack.get_data_component::<lodatium_data::data_component_impl::CustomNameImpl>()
        {
            *self
                .custom_name
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(name.name.clone());
        }
        if let Some(mut lock) = stack.get_data_component::<LockImpl>().cloned() {
            decode_lock(&mut lock);
            *self
                .lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(lock);
        }
    }

    pub fn collect_name_only(&self, stack: &mut ItemStack) {
        if let Some(name) = self
            .custom_name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            stack.set_data_component(lodatium_data::data_component_impl::CustomNameImpl { name });
        }
    }

    pub fn collect_item_components(&self, stack: &mut ItemStack) {
        self.collect_name_only(stack);
        if let Some(lock) = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            stack.set_data_component(lock);
        }
    }

    #[must_use]
    pub fn get_lock(&self) -> Option<lodatium_data::data_component_impl::LockImpl> {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn get_custom_name(&self) -> Option<lodatium_util::text::TextComponent> {
        self.custom_name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

pub fn apply_container_items_to_slice(stack: &ItemStack, items: &mut [ItemStack]) -> bool {
    let Some(container) =
        stack.get_data_component::<lodatium_data::data_component_impl::ContainerImpl>()
    else {
        return false;
    };
    for (slot, item) in &container.items {
        if let Some(target) = items.get_mut(*slot as usize) {
            *target = item.clone();
        }
    }
    true
}

pub fn collect_container_items_from_slice(items: &[ItemStack], stack: &mut ItemStack) {
    let contents = container_contents(items);
    if !contents.items.is_empty() {
        stack.set_data_component(contents);
    }
}

fn container_contents(items: &[ItemStack]) -> ContainerImpl {
    let items = items
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.is_empty())
        .map(|(slot, item)| (slot as u8, item.clone()))
        .collect();
    ContainerImpl { items }
}

#[must_use]
pub fn block_entity_from_generic<T: BlockEntity>(nbt: &NbtCompound) -> T {
    let x = nbt.get_int("x").unwrap_or(0);
    let y = nbt.get_int("y").unwrap_or(0);
    let z = nbt.get_int("z").unwrap_or(0);
    T::from_nbt(nbt, BlockPos::new(x, y, z))
}

type BlockEntityFromNbtFn = fn(&NbtCompound, BlockPos) -> Arc<dyn BlockEntity>;
type BlockEntityCreateFn = fn(BlockPos) -> Arc<dyn BlockEntity>;
type BlockEntityCreateForStateFn = fn(&Block, BlockStateId, BlockPos) -> Arc<dyn BlockEntity>;

struct BlockEntityFactory {
    id: &'static str,
    name: &'static str,
    from_nbt: BlockEntityFromNbtFn,
    create: Option<BlockEntityCreateFn>,
    create_for_state: Option<BlockEntityCreateForStateFn>,
}

macro_rules! block_entity_entry {
    ($name:literal, $ty:ty) => {
        BlockEntityFactory {
            id: <$ty>::ID,
            name: $name,
            from_nbt: |nbt, pos| Arc::new(<$ty>::from_nbt(nbt, pos)),
            create: Some(|pos| Arc::new(<$ty>::new(pos))),
            create_for_state: None,
        }
    };
    ($name:literal, $ty:ty, create: $create:expr) => {
        BlockEntityFactory {
            id: <$ty>::ID,
            name: $name,
            from_nbt: |nbt, pos| Arc::new(<$ty>::from_nbt(nbt, pos)),
            create: Some($create),
            create_for_state: None,
        }
    };
    ($name:literal, $ty:ty, create: $create:expr, for_state: $for_state:expr) => {
        BlockEntityFactory {
            id: <$ty>::ID,
            name: $name,
            from_nbt: |nbt, pos| Arc::new(<$ty>::from_nbt(nbt, pos)),
            create: Some($create),
            create_for_state: Some($for_state),
        }
    };
    ($name:literal, $ty:ty, for_state: $for_state:expr) => {
        BlockEntityFactory {
            id: <$ty>::ID,
            name: $name,
            from_nbt: |nbt, pos| Arc::new(<$ty>::from_nbt(nbt, pos)),
            create: Some(|pos| Arc::new(<$ty>::new(pos))),
            create_for_state: Some($for_state),
        }
    };
}

fn create_structure_block_for_state(
    _block: &Block,
    state_id: BlockStateId,
    pos: BlockPos,
) -> Arc<dyn BlockEntity> {
    let mode = structure_block::StructureBlockBlockEntity::mode_from_block_state(state_id)
        .unwrap_or(lodatium_data::block_properties::StructureblockMode::Load);
    Arc::new(structure_block::StructureBlockBlockEntity::new_with_mode(
        pos, mode,
    ))
}

fn create_test_block_for_state(
    _block: &Block,
    state_id: BlockStateId,
    pos: BlockPos,
) -> Arc<dyn BlockEntity> {
    let mode = test_block::TestBlockMode::from_block_state(state_id)
        .unwrap_or(test_block::TestBlockMode::Start);
    Arc::new(test_block::TestBlockBlockEntity::new_with_mode(pos, mode))
}

fn create_crafter_for_state(
    _block: &Block,
    state_id: BlockStateId,
    pos: BlockPos,
) -> Arc<dyn BlockEntity> {
    let props = lodatium_data::block_properties::CrafterLikeProperties::from_state_id(state_id);
    let crafter = crafter::CrafterBlockEntity::new(pos);
    crafter.set_triggered(props.triggered);
    Arc::new(crafter)
}

fn create_command_block_for_state(
    block: &Block,
    _state_id: BlockStateId,
    pos: BlockPos,
) -> Arc<dyn BlockEntity> {
    Arc::new(command_block::CommandBlockEntity::new(
        pos,
        true,
        block == &Block::CHAIN_COMMAND_BLOCK,
    ))
}

const BLOCK_ENTITY_FACTORIES: &[BlockEntityFactory] = &[
    block_entity_entry!("furnace", furnace::FurnaceBlockEntity),
    block_entity_entry!("chest", chest::ChestBlockEntity),
    block_entity_entry!("trapped_chest", trapped_chest::TrappedChestBlockEntity),
    block_entity_entry!("ender_chest", ender_chest::EnderChestBlockEntity),
    block_entity_entry!("jukebox", jukebox::JukeboxBlockEntity),
    block_entity_entry!("dispenser", dispenser::DispenserBlockEntity),
    block_entity_entry!("dropper", dropper::DropperBlockEntity),
    block_entity_entry!("sign", sign::SignBlockEntity, create: |pos| Arc::new(sign::SignBlockEntity::empty(pos))),
    block_entity_entry!("hanging_sign", hanging_sign::HangingSignBlockEntity, create: |pos| Arc::new(hanging_sign::HangingSignBlockEntity::empty(pos))),
    block_entity_entry!("mob_spawner", mob_spawner::MobSpawnerBlockEntity, create: |pos| Arc::new(mob_spawner::MobSpawnerBlockEntity::new(pos, None))),
    block_entity_entry!("creaking_heart", creaking_heart::CreakingHeartBlockEntity),
    block_entity_entry!("piston", piston::PistonBlockEntity, create: |pos| Arc::new(piston::PistonBlockEntity::from_nbt(&NbtCompound::new(), pos))),
    block_entity_entry!("brewing_stand", brewing_stand::BrewingStandBlockEntity),
    block_entity_entry!(
        "enchanting_table",
        enchanting_table::EnchantingTableBlockEntity
    ),
    block_entity_entry!("end_portal", end_portal::EndPortalBlockEntity),
    block_entity_entry!("beacon", beacon::BeaconBlockEntity),
    block_entity_entry!("skull", skull::SkullBlockEntity),
    block_entity_entry!(
        "daylight_detector",
        daylight_detector::DaylightDetectorBlockEntity
    ),
    block_entity_entry!("hopper", hopper::HopperBlockEntity),
    block_entity_entry!("comparator", comparator::ComparatorBlockEntity),
    block_entity_entry!("banner", banner::BannerBlockEntity),
    block_entity_entry!("structure_block", structure_block::StructureBlockBlockEntity, for_state: create_structure_block_for_state),
    block_entity_entry!("end_gateway", end_gateway::EndGatewayBlockEntity),
    block_entity_entry!(
        "command_block",
        command_block::CommandBlockEntity,
        create: |pos| Arc::new(command_block::CommandBlockEntity::new(pos, true, false)),
        for_state: create_command_block_for_state
    ),
    block_entity_entry!("shulker_box", shulker_box::ShulkerBoxBlockEntity),
    block_entity_entry!("conduit", conduit::ConduitBlockEntity),
    block_entity_entry!("barrel", barrel::BarrelBlockEntity),
    block_entity_entry!("smoker", smoker::SmokerBlockEntity),
    block_entity_entry!(
        "blast_furnace",
        blasting_furnace::BlastingFurnaceBlockEntity
    ),
    block_entity_entry!("lectern", lectern::LecternBlockEntity),
    block_entity_entry!("bell", bell::BellBlockEntity),
    block_entity_entry!("jigsaw", jigsaw_block::JigsawBlockEntity),
    block_entity_entry!("campfire", campfire::CampfireBlockEntity),
    block_entity_entry!("beehive", beehive::BeehiveBlockEntity),
    block_entity_entry!("sculk_sensor", sculk_sensor::SculkSensorBlockEntity),
    block_entity_entry!(
        "calibrated_sculk_sensor",
        calibrated_sculk_sensor::CalibratedSculkSensorBlockEntity
    ),
    block_entity_entry!("sculk_catalyst", sculk_catalyst::SculkCatalystBlockEntity),
    block_entity_entry!("sculk_shrieker", sculk_shrieker::SculkShriekerBlockEntity),
    block_entity_entry!(
        "chiseled_bookshelf",
        chiseled_bookshelf::ChiseledBookshelfBlockEntity
    ),
    block_entity_entry!("shelf", shelf::ShelfBlockEntity),
    block_entity_entry!(
        "brushable_block",
        brushable_block::BrushableBlockBlockEntity
    ),
    block_entity_entry!("decorated_pot", decorated_pot::DecoratedPotBlockEntity),
    block_entity_entry!("crafter", crafter::CrafterBlockEntity, for_state: create_crafter_for_state),
    block_entity_entry!("trial_spawner", trial_spawner::TrialSpawnerBlockEntity),
    block_entity_entry!("vault", vault::VaultBlockEntity),
    block_entity_entry!("test_block", test_block::TestBlockBlockEntity, for_state: create_test_block_for_state),
    block_entity_entry!(
        "test_instance_block",
        test_instance_block::TestInstanceBlockBlockEntity
    ),
    block_entity_entry!(
        "copper_golem_statue",
        copper_golem_statue::CopperGolemStatueBlockEntity
    ),
    block_entity_entry!("potent_sulfur", potent_sulfur::PotentSulfurBlockEntity),
    BlockEntityFactory {
        id: bed::BedBlockEntity::ID,
        name: "bed",
        from_nbt: |nbt, pos| Arc::new(bed::BedBlockEntity::from_nbt(nbt, pos)),
        create: None,
        create_for_state: None,
    },
    BlockEntityFactory {
        id: map::MAP_BLOCK_ENTITY_ID,
        name: "map",
        from_nbt: |nbt, pos| Arc::new(map::MapBlockEntity::from_nbt(nbt, pos)),
        create: Some(|pos| Arc::new(map::MapBlockEntity::new(pos, 0))),
        create_for_state: None,
    },
];

fn factories_by_id() -> &'static rustc_hash::FxHashMap<&'static str, &'static BlockEntityFactory> {
    static BY_ID: std::sync::OnceLock<
        rustc_hash::FxHashMap<&'static str, &'static BlockEntityFactory>,
    > = std::sync::OnceLock::new();
    BY_ID.get_or_init(|| {
        BLOCK_ENTITY_FACTORIES
            .iter()
            .map(|factory| (factory.id, factory))
            .collect()
    })
}

fn factories_by_name() -> &'static rustc_hash::FxHashMap<&'static str, &'static BlockEntityFactory>
{
    static BY_NAME: std::sync::OnceLock<
        rustc_hash::FxHashMap<&'static str, &'static BlockEntityFactory>,
    > = std::sync::OnceLock::new();
    BY_NAME.get_or_init(|| {
        BLOCK_ENTITY_FACTORIES
            .iter()
            .map(|factory| (factory.name, factory))
            .collect()
    })
}

#[must_use]
pub fn block_entity_from_nbt(nbt: &NbtCompound) -> Option<Arc<dyn BlockEntity>> {
    let id = nbt.get_string("id")?;
    let x = nbt.get_int("x")?;
    let y = nbt.get_int("y")?;
    let z = nbt.get_int("z")?;
    let factory = factories_by_id().get(id)?;
    Some((factory.from_nbt)(nbt, BlockPos::new(x, y, z)))
}

#[must_use]
pub fn create_block_entity_for_state(
    state_id: BlockStateId,
    position: BlockPos,
) -> Option<Arc<dyn BlockEntity>> {
    let block = Block::from_state_id(state_id);
    if !block.has_block_entity() {
        return None;
    }
    let name = BLOCK_ENTITY_TYPES.get(block.block_entity_type as usize)?;
    let factory = factories_by_name().get(name)?;
    factory.create_for_state.map_or_else(
        || factory.create.map(|create| create(position)),
        |create_for_state| Some(create_for_state(block, state_id, position)),
    )
}

#[must_use]
pub fn create_block_entity(
    block_entity_type_id: u16,
    position: BlockPos,
) -> Option<Arc<dyn BlockEntity>> {
    if block_entity_type_id == u16::MAX {
        return None;
    }
    let name = BLOCK_ENTITY_TYPES.get(block_entity_type_id as usize)?;
    let factory = factories_by_name().get(name)?;
    factory.create.map(|create| create(position))
}

#[cfg(test)]
mod test {
    use super::{
        BlockEntity, block_entity_from_nbt, create_block_entity, furnace::FurnaceBlockEntity,
    };
    use lodatium_data::{block_properties::BLOCK_ENTITY_TYPES, item::Item, item_stack::ItemStack};
    use lodatium_inventory::Inventory;
    use lodatium_nbt::compound::NbtCompound;
    use lodatium_util::math::position::BlockPos;
    use std::sync::Arc;

    /// A loaded block entity is serialized back into its chunk with
    /// `write_internal`, so whatever it holds has to survive that round trip or
    /// it is gone the next time the chunk is read.
    #[tokio::test]
    async fn furnace_contents_survive_a_chunk_round_trip() {
        let position = BlockPos::new(0, 100, 0);
        let furnace = Arc::new(FurnaceBlockEntity::new(position));
        furnace.set_stack(0, ItemStack::new(5, &Item::DIAMOND));

        let mut nbt = NbtCompound::new();
        furnace.write_internal(&mut nbt);

        let inventory = block_entity_from_nbt(&nbt).and_then(BlockEntity::get_inventory);
        assert!(
            inventory.is_some(),
            "furnace should be readable back from its own NBT"
        );

        if let Some(inventory) = inventory {
            let stack = inventory.get_stack(0);
            assert_eq!(stack.get_item().id, Item::DIAMOND.id);
            assert_eq!(stack.item_count, 5);
        }
    }

    #[test]
    fn every_block_entity_type_can_be_created_and_reloaded_from_nbt() {
        let pos = BlockPos::new(1, 64, 2);
        for (index, &name) in BLOCK_ENTITY_TYPES.iter().enumerate() {
            let entity = create_block_entity(index as u16, pos);
            assert!(
                entity.is_some(),
                "missing factory for block entity type `{name}`"
            );
            let Some(entity) = entity else {
                continue;
            };
            assert_eq!(entity.get_id(), index as u32, "id mismatch for `{name}`");

            let mut nbt = NbtCompound::new();
            entity.write_internal(&mut nbt);
            assert!(
                block_entity_from_nbt(&nbt).is_some(),
                "block entity `{name}` failed to reload from its own NBT"
            );
        }
    }

    fn blocks_with_block_entities() -> impl Iterator<Item = &'static lodatium_data::Block> {
        (0..lodatium_data::BlockId::COUNT)
            .filter_map(lodatium_data::BlockId::new)
            .map(lodatium_data::BlockId::to_block)
            .filter(|block| block.has_block_entity())
    }

    /// Vanilla `EntityBlock.newBlockEntity` gives every state an entity of the block's own type.
    #[test]
    fn every_block_state_creates_an_entity_of_its_blocks_type() {
        use super::create_block_entity_for_state;
        let pos = BlockPos::new(1, 64, 2);
        let mut mismatches = Vec::new();
        for block in blocks_with_block_entities() {
            for state in block.states {
                match create_block_entity_for_state(state.id, pos) {
                    Some(entity) if entity.get_id() == u32::from(block.block_entity_type) => {}
                    Some(entity) => mismatches.push(format!(
                        "{}: created `{}`",
                        block.name,
                        entity.resource_location()
                    )),
                    None => mismatches.push(format!("{}: no block entity", block.name)),
                }
            }
        }
        mismatches.dedup();
        assert!(mismatches.is_empty(), "{mismatches:#?}");
    }

    /// Vanilla `StructureBlockEntity` and `TestBlockEntity` read their mode from the
    /// block state they are created for.
    #[test]
    fn structure_and_test_block_entities_take_their_mode_from_the_state() {
        use super::{
            create_block_entity_for_state,
            structure_block::StructureBlockBlockEntity,
            test_block::{TestBlockBlockEntity, TestBlockMode},
        };
        use lodatium_data::Block;
        let pos = BlockPos::new(0, 64, 0);
        for state in Block::STRUCTURE_BLOCK.states {
            let entity = create_block_entity_for_state(state.id, pos);
            let structure = entity
                .as_ref()
                .and_then(|e| e.as_any().downcast_ref::<StructureBlockBlockEntity>());
            assert_eq!(
                structure.map(StructureBlockBlockEntity::mode),
                StructureBlockBlockEntity::mode_from_block_state(state.id),
                "structure block state {}",
                state.id.as_u16()
            );
        }
        for state in Block::TEST_BLOCK.states {
            let entity = create_block_entity_for_state(state.id, pos);
            let test_block = entity
                .as_ref()
                .and_then(|e| e.as_any().downcast_ref::<TestBlockBlockEntity>());
            assert_eq!(
                test_block.map(TestBlockBlockEntity::mode),
                TestBlockMode::from_block_state(state.id),
                "test block state {}",
                state.id.as_u16()
            );
        }
    }

    /// Block entity types whose vanilla 26.4.1 block returns a server-side ticker from
    /// `getTicker`. They have to be in the world's ticking set, or they stop working.
    #[test]
    fn block_entities_with_a_vanilla_server_ticker_are_ticking() {
        const SERVER_TICKED: &[&str] = &[
            "furnace",
            "blast_furnace",
            "smoker",
            "brewing_stand",
            "beacon",
            "beehive",
            "bell",
            "campfire",
            "conduit",
            "crafter",
            "creaking_heart",
            "daylight_detector",
            "end_gateway",
            "hopper",
            "jukebox",
            "mob_spawner",
            "trial_spawner",
            "vault",
            "potent_sulfur",
            "sculk_sensor",
            "calibrated_sculk_sensor",
            "sculk_shrieker",
            "shulker_box",
            "sign",
            "hanging_sign",
            "piston",
        ];
        let pos = BlockPos::new(0, 64, 0);
        for &name in SERVER_TICKED {
            let index = BLOCK_ENTITY_TYPES
                .iter()
                .position(|&candidate| candidate == name);
            let entity = index.and_then(|index| create_block_entity(index as u16, pos));
            assert!(
                entity.is_some_and(|entity| entity.is_ticking()),
                "`{name}` has a vanilla server ticker but is not ticking"
            );
        }
    }
}

#[cfg(test)]
mod loot_table_tests {
    use super::BlockEntity;
    use crate::{
        entity::ai::test_support,
        plugin::{
            BoxFuture, EventPriority, EventRwHandler,
            api::events::world::loot_generate::LootGenerateEvent,
        },
        server::Server,
        world::{BlockFlags, World},
    };
    use lodatium_data::{
        Block, data_component_impl::ContainerLootImpl, dimension::Dimension, item::Item,
        item_stack::ItemStack,
    };
    use lodatium_inventory::Inventory;
    use lodatium_nbt::compound::NbtCompound;
    use lodatium_util::{GameMode, Hand, math::position::BlockPos, math::vector3::Vector3};
    use lodatium_world::chunk::ChunkData;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const POS: BlockPos = BlockPos::new(2, 65, 8);
    /// Always rolls exactly one diamond block.
    const TABLE: &str = "minecraft:blocks/diamond_block";
    const CONTAINERS: [&Block; 8] = [
        &Block::BARREL,
        &Block::DISPENSER,
        &Block::DROPPER,
        &Block::HOPPER,
        &Block::CRAFTER,
        &Block::SHULKER_BOX,
        &Block::CHEST,
        &Block::TRAPPED_CHEST,
    ];

    fn load_world(server: &Server) -> Arc<World> {
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        world
            .level
            .loaded_chunks
            .insert(POS.chunk_position(), ChunkData::empty_sync(0, 0));
        world
    }

    fn place(world: &Arc<World>, pos: BlockPos, block: &Block) {
        world.set_block_state(&pos, block.default_state.id, BlockFlags::NOTIFY_ALL);
    }

    fn place_pending(world: &Arc<World>, pos: BlockPos, block: &Block) {
        place(world, pos, block);
        let mut nbt = NbtCompound::new();
        nbt.put_string("LootTable", TABLE.into());
        nbt.put_long("LootTableSeed", 42);
        assert!(world.load_block_entity_nbt(pos, &nbt).is_some());
    }

    /// Saves the chunk's block entities and drops the live ones, like an unload and reload.
    fn reload(world: &World) {
        use lodatium_world::level::ChunkSaveHook;
        let (_, chunk) = world
            .level
            .loaded_chunks
            .remove(&POS.chunk_position())
            .unwrap();
        world.before_chunk_save(&chunk, true);
        world
            .level
            .loaded_chunks
            .insert(POS.chunk_position(), chunk);
    }

    fn entity(world: &World, pos: BlockPos) -> Arc<dyn BlockEntity> {
        world.get_block_entity(&pos).unwrap()
    }

    fn inventory(world: &World, pos: BlockPos) -> Arc<dyn Inventory> {
        entity(world, pos).get_inventory().unwrap()
    }

    fn saved(world: &World, pos: BlockPos) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        entity(world, pos).write_internal(&mut nbt);
        nbt
    }

    fn diamond_blocks(inventory: &dyn Inventory) -> u32 {
        (0..inventory.size())
            .map(|slot| inventory.get_stack(slot))
            .filter(|stack| stack.item.id == Item::DIAMOND_BLOCK.id)
            .map(|stack| u32::from(stack.item_count))
            .sum()
    }

    fn dropped(world: &World, item: &Item) -> Vec<ItemStack> {
        world
            .get_nearby_entities(POS.to_centered_f64(), 24.0)
            .values()
            .filter_map(|entity| entity.get_item_entity())
            .map(|entity| entity.get_item_stack().lock().unwrap().clone())
            .filter(|stack| stack.item.id == item.id)
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pending_tables_survive_a_chunk_reload() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        for block in CONTAINERS {
            place_pending(&world, POS, block);
            reload(&world);
            let nbt = saved(&world, POS);
            assert_eq!(nbt.get_string("LootTable"), Some(TABLE), "{}", block.name);
            assert_eq!(nbt.get_long("LootTableSeed"), Some(42), "{}", block.name);
            assert!(nbt.get("Items").is_none(), "{}", block.name);
            place(&world, POS, &Block::AIR);
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opening_rolls_once_and_never_for_a_spectator() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let at = Vector3::new(4.5, 65.0, 4.5);
        let spectator = server
            .spawn_simulated_player(&world, "Watcher", at, GameMode::Spectator)
            .await?;
        let player = server
            .spawn_simulated_player(&world, "Opener", at, GameMode::Survival)
            .await?;
        for block in CONTAINERS {
            place_pending(&world, POS, block);
            let open = |player: &Arc<crate::entity::player::Player>| {
                server
                    .block_registry
                    .get_screen_handler_factory(block, player, &POS, &server, &world)
                    .and_then(|factory| player.open_handled_screen(factory.as_ref(), Some(POS)))
            };
            assert!(open(spectator.player()).is_none(), "{}", block.name);
            assert!(entity(&world, POS).has_loot_table(), "{}", block.name);

            assert!(open(player.player()).is_some(), "{}", block.name);
            assert!(!entity(&world, POS).has_loot_table(), "{}", block.name);
            let contents = inventory(&world, POS);
            assert_eq!(diamond_blocks(contents.as_ref()), 1, "{}", block.name);

            for slot in 0..contents.size() {
                contents.remove_stack(slot);
            }
            player.player().close_handled_screen();
            reload(&world);
            assert!(!entity(&world, POS).has_loot_table(), "{}", block.name);
            assert_eq!(diamond_blocks(inventory(&world, POS).as_ref()), 0);
            place(&world, POS, &Block::AIR);
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slot_access_rolls_the_loot_like_java() -> TestResult {
        use crate::block::{
            BlockBehaviour, OnScheduledTickArgs,
            blocks::redstone::{dispenser::DispenserBlock, dropper::DropperBlock},
        };
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let above = POS.up();

        // A hopper pulls from an unopened barrel.
        place(&world, POS, &Block::HOPPER);
        place_pending(&world, above, &Block::BARREL);
        entity(&world, POS).tick(&world);
        assert_eq!(diamond_blocks(inventory(&world, POS).as_ref()), 1);
        assert!(!entity(&world, above).has_loot_table());

        // An unopened hopper pushes its own loot.
        let below = POS.offset(Vector3::new(3, 0, 0));
        let pushing = below.up();
        place(&world, below, &Block::BARREL);
        place_pending(&world, pushing, &Block::HOPPER);
        entity(&world, pushing).tick(&world);
        assert_eq!(diamond_blocks(inventory(&world, below).as_ref()), 1);

        // A comparator reads the rolled items.
        let compared = POS.offset(Vector3::new(6, 0, 0));
        place_pending(&world, compared, &Block::BARREL);
        let signal =
            crate::block::calculate_comparator_output(inventory(&world, compared).as_ref());
        assert!(signal > 0);

        // `/item` and `/loot` write through `set_stack`, which must not lose the item.
        let replaced = POS.offset(Vector3::new(9, 0, 0));
        place_pending(&world, replaced, &Block::BARREL);
        inventory(&world, replaced).set_stack(0, ItemStack::new(1, &Item::APPLE));
        reload(&world);
        assert_eq!(
            inventory(&world, replaced).get_stack(0).item.id,
            Item::APPLE.id
        );
        assert!(!entity(&world, replaced).has_loot_table());

        for block in [&Block::DISPENSER, &Block::DROPPER] {
            let pos = POS.offset(Vector3::new(0, 4, 0));
            place_pending(&world, pos, block);
            let args = OnScheduledTickArgs {
                world: &world,
                block,
                state_id: block.default_state.id,
                position: &pos,
            };
            if block == &Block::DISPENSER {
                DispenserBlock.on_scheduled_tick(args);
            } else {
                DropperBlock.on_scheduled_tick(args);
            }
            assert!(!entity(&world, pos).has_loot_table(), "{}", block.name);
            assert_eq!(diamond_blocks(inventory(&world, pos).as_ref()), 0);
            place(&world, pos, &Block::AIR);
        }

        // Java `CrafterBlockEntity.getItem` reads the slots without rolling, taking an item does.
        let crafter = POS.offset(Vector3::new(0, 8, 0));
        place_pending(&world, crafter, &Block::CRAFTER);
        let slots = inventory(&world, crafter);
        assert_eq!(diamond_blocks(slots.as_ref()), 0);
        assert!(entity(&world, crafter).has_loot_table());
        slots.remove_stack(0);
        assert!(!entity(&world, crafter).has_loot_table());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn breaking_an_unopened_container_drops_its_loot() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let blocks = [
            &Block::BARREL,
            &Block::DISPENSER,
            &Block::DROPPER,
            &Block::HOPPER,
            &Block::CHEST,
            &Block::TRAPPED_CHEST,
        ];
        for (broken, block) in blocks.into_iter().enumerate() {
            let pos = POS.offset(Vector3::new(2 * broken as i32, 0, 0));
            place_pending(&world, pos, block);
            // Only the saved entry is left, as for a container nobody has woken yet.
            reload(&world);
            place(&world, pos, &Block::AIR);
            let count: u32 = dropped(&world, &Item::DIAMOND_BLOCK)
                .iter()
                .map(|stack| u32::from(stack.item_count))
                .sum();
            assert_eq!(count, broken as u32 + 1, "{}", block.name);
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_item_carries_a_pending_table() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let expected = ContainerLootImpl {
            loot_table: TABLE.into(),
            seed: 42,
        };

        place_pending(&world, POS, &Block::SHULKER_BOX);
        world.break_block(&POS, None, BlockFlags::NOTIFY_ALL);
        let boxes = dropped(&world, &Item::SHULKER_BOX);
        assert_eq!(boxes.len(), 1);
        assert_eq!(
            boxes[0].get_data_component::<ContainerLootImpl>(),
            Some(&expected)
        );

        for block in CONTAINERS {
            place_pending(&world, POS, block);
            let mut picked = ItemStack::new(1, Item::from_id(block.item_id).unwrap());
            entity(&world, POS).collect_pick_item_components(&mut picked);
            assert_eq!(
                picked.get_data_component::<ContainerLootImpl>(),
                Some(&expected),
                "{}",
                block.name
            );
            place(&world, POS, &Block::AIR);

            place(&world, POS, block);
            entity(&world, POS).apply_item_components(&picked);
            reload(&world);
            let mut nbt = saved(&world, POS);
            assert_eq!(nbt.get_string("LootTable"), Some(TABLE), "{}", block.name);
            assert_eq!(nbt.get_long("LootTableSeed"), Some(42), "{}", block.name);
            entity(&world, POS).remove_components_from_tag(&mut nbt);
            assert!(nbt.get("LootTable").is_none(), "{}", block.name);
            assert!(nbt.get("LootTableSeed").is_none(), "{}", block.name);
            place(&world, POS, &Block::AIR);
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_into_an_unopened_chest_is_kept() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        for block in [&Block::CHEST, &Block::TRAPPED_CHEST] {
            place_pending(&world, POS, block);
            // A slot the seed leaves free, so the written item does not replace the loot.
            let contents = inventory(&world, POS);
            contents.set_stack(0, ItemStack::new(1, &Item::APPLE));
            reload(&world);
            let contents = inventory(&world, POS);
            assert_eq!(contents.get_stack(0).item.id, Item::APPLE.id);
            assert!(!entity(&world, POS).has_loot_table(), "{}", block.name);
            place(&world, POS, &Block::AIR);
        }
        Ok(())
    }

    fn place_double_chest(
        world: &Arc<World>,
        block: &Block,
        locks: [Option<&NbtCompound>; 2],
    ) -> [BlockPos; 2] {
        use lodatium_data::block_properties::{ChestLikeProperties, ChestType, HorizontalFacing};
        let halves = [POS, POS.offset(Vector3::new(1, 0, 0))];
        let sides = [ChestType::Left, ChestType::Right];
        for ((pos, side), lock) in halves.into_iter().zip(sides).zip(locks) {
            let mut props = ChestLikeProperties::default(block);
            props.facing = HorizontalFacing::North;
            props.r#type = side;
            world.set_block_state(&pos, props.to_state_id(block), BlockFlags::NOTIFY_LISTENERS);
            assert_eq!(
                ChestLikeProperties::from_state_id(world.get_block_state_id(&pos)).r#type,
                side
            );
            let mut nbt = NbtCompound::new();
            nbt.put_string("LootTable", TABLE.into());
            nbt.put_long("LootTableSeed", 42);
            if let Some(lock) = lock {
                nbt.put_compound("lock", lock.clone());
            }
            assert!(world.load_block_entity_nbt(pos, &nbt).is_some());
        }
        halves
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn either_locked_half_keeps_a_double_chest_shut() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let player = server
            .spawn_simulated_player(
                &world,
                "Opener",
                Vector3::new(4.5, 65.0, 4.5),
                GameMode::Survival,
            )
            .await?;
        let mut lock = NbtCompound::new();
        lock.put_string("items", "minecraft:stick".into());

        for block in [&Block::CHEST, &Block::TRAPPED_CHEST, &Block::COPPER_CHEST] {
            for locked in 0..2 {
                for clicked in 0..2 {
                    let mut locks = [None, None];
                    locks[locked] = Some(&lock);
                    let halves = place_double_chest(&world, block, locks);
                    let open = || {
                        let pos = halves[clicked];
                        server
                            .block_registry
                            .get_screen_handler_factory(
                                block,
                                player.player(),
                                &pos,
                                &server,
                                &world,
                            )
                            .and_then(|factory| {
                                player
                                    .player()
                                    .open_handled_screen(factory.as_ref(), Some(pos))
                            })
                    };
                    let pending = || halves.map(|pos| entity(&world, pos).has_loot_table());
                    let case = format!("{}, locked {locked}, clicked {clicked}", block.name);

                    player.set_held_item(Hand::Right, ItemStack::EMPTY.clone())?;
                    assert!(open().is_none(), "{case}");
                    assert_eq!(pending(), [true, true], "{case}");

                    player.set_held_item(Hand::Right, ItemStack::new(1, &Item::STICK))?;
                    assert!(open().is_some(), "{case}");
                    assert_eq!(pending(), [false, false], "{case}");
                    player.player().close_handled_screen();
                }
            }
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_double_chest_rolls_for_whoever_may_use_it() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let at = Vector3::new(4.5, 65.0, 4.5);
        let spectator = server
            .spawn_simulated_player(&world, "Watcher", at, GameMode::Spectator)
            .await?;
        let player = server
            .spawn_simulated_player(&world, "Opener", at, GameMode::Survival)
            .await?;
        let open = |player: &Arc<crate::entity::player::Player>| {
            server
                .block_registry
                .get_screen_handler_factory(&Block::CHEST, player, &POS, &server, &world)
                .and_then(|factory| player.open_handled_screen(factory.as_ref(), Some(POS)))
        };
        let pending =
            |halves: [BlockPos; 2]| halves.map(|pos| entity(&world, pos).has_loot_table());

        let mut lock = NbtCompound::new();
        lock.put_string("items", "minecraft:stick".into());
        let halves = place_double_chest(&world, &Block::CHEST, [Some(&lock); 2]);
        assert!(open(player.player()).is_none());
        assert_eq!(pending(halves), [true, true]);

        let halves = place_double_chest(&world, &Block::CHEST, [None; 2]);
        assert!(open(spectator.player()).is_none());
        assert_eq!(pending(halves), [true, true]);
        assert!(open(player.player()).is_some());
        for pos in halves {
            assert_eq!(diamond_blocks(inventory(&world, pos).as_ref()), 1);
            inventory(&world, pos).remove_stack(0);
        }
        player.player().close_handled_screen();

        let halves = place_double_chest(&world, &Block::CHEST, [None; 2]);
        place(&world, halves[0], &Block::AIR);
        let count: u32 = dropped(&world, &Item::DIAMOND_BLOCK)
            .iter()
            .map(|stack| u32::from(stack.item_count))
            .sum();
        assert_eq!(count, 1);
        assert!(entity(&world, halves[1]).has_loot_table());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mining_an_unopened_shulker_box_rolls_it_for_the_player() -> TestResult {
        use lodatium_data::data_component_impl::ContainerImpl;
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let player = server
            .spawn_simulated_player(
                &world,
                "Miner",
                Vector3::new(4.5, 65.0, 8.5),
                GameMode::Survival,
            )
            .await?;
        // The test world's spawn varies, and spawn protection stops anyone below level four.
        player
            .player()
            .permission_lvl
            .store(lodatium_util::permission::PermissionLvl::Four);
        place_pending(&world, POS, &Block::SHULKER_BOX);
        let broken = world.mine_block(
            &POS,
            player.player(),
            BlockFlags::NOTIFY_ALL,
            &ItemStack::EMPTY.clone(),
        );
        assert!(broken.is_some());
        let boxes = dropped(&world, &Item::SHULKER_BOX);
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0].get_data_component::<ContainerLootImpl>().is_none());
        let contents = boxes[0].get_data_component::<ContainerImpl>();
        assert!(contents.is_some_and(|contents| {
            contents
                .items
                .iter()
                .any(|(_, stack)| stack.item.id == Item::DIAMOND_BLOCK.id)
        }));
        Ok(())
    }

    struct CancelLoot(Arc<AtomicUsize>);

    impl EventRwHandler<LootGenerateEvent> for CancelLoot {
        fn handle<'a>(
            &'a self,
            _: &'a Arc<Server>,
            event: &'a mut LootGenerateEvent,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                self.0.fetch_add(1, Ordering::Relaxed);
                event.cancelled = true;
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_roll_leaves_the_container_empty() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = load_world(&server);
        let events = Arc::new(AtomicUsize::new(0));
        server.plugin_manager.register_blocking(
            Arc::new(CancelLoot(events.clone())),
            EventPriority::Normal,
            None,
        );
        place_pending(&world, POS, &Block::BARREL);
        assert!(inventory(&world, POS).is_empty());
        assert!(!entity(&world, POS).has_loot_table());
        assert_eq!(events.load(Ordering::Relaxed), 1);
        Ok(())
    }
}
