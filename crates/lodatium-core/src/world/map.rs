use crate::block::entities::banner::{BannerBlockEntity, banner_base_color};
use crate::entity::player::Player;
use crate::plugin::api::events::server::map_initialize::MapInitializeEvent;
use crate::world::{BlockEntityLookup, World};
use dashmap::DashMap;
use lodatium_data::data_component_impl::{CustomNameImpl, DataComponentImpl, MapIdImpl};
use lodatium_data::map_decoration::MapDecorationType;
use lodatium_data::{
    dimension::Dimension,
    map_color::MapColor,
    structures::{StructureKeys, StructurePlacementType, StructureSet},
    tag::{RegistryKey, WorldgenBiome},
};
use lodatium_data::{item::Item, item_stack::ItemStack};
use lodatium_protocol::{codec::var_int::VarInt, java::client::play::MapIcon};
use lodatium_util::Hand;
use lodatium_util::math::{position::BlockPos, vector2::Vector2};
use lodatium_util::text::TextComponent;
use lodatium_world::{
    generation::generator::structure_finder::{
        StructureSearch, find_nearest_structure, find_nearest_structure_start,
        structure_set_containing,
    },
    world_info::{
        WorldInfoError,
        data_files::{
            MAP_COLORS_LEN, MAX_MAP_SCALE, MapBannerSaveData, MapFrameSaveData, MapSavedData,
            NO_MAP_ID, read_map_data, read_map_index, write_map_data, write_map_index,
        },
    },
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};
use tracing::warn;

const MAP_BRIGHTNESS_LOW: u8 = 0;
const MAP_BRIGHTNESS_NORMAL: u8 = 1;
const MAP_BRIGHTNESS_HIGH: u8 = 2;
const MAP_BRIGHTNESS_LOWEST: u8 = 3;

pub struct MapManager {
    world_path: PathBuf,
    pub maps: DashMap<i32, Option<Arc<Mutex<MapData>>>>,
    last_map_id: AtomicI32,
    index_dirty: AtomicBool,
}

impl MapManager {
    #[must_use]
    pub fn new(world_path: PathBuf, legacy_next_map_id: i32) -> Self {
        let (last_map_id, index_dirty) = match read_map_index(&world_path) {
            Ok(Some(id)) => (id, false),
            Ok(None) if legacy_next_map_id > 0 => (legacy_next_map_id - 1, true),
            Ok(None) => (NO_MAP_ID, false),
            Err(err) => {
                warn!("Failed to load maps/last_id.dat, starting from empty map index: {err}");
                (NO_MAP_ID, false)
            }
        };
        Self {
            world_path,
            maps: DashMap::new(),
            last_map_id: AtomicI32::new(last_map_id),
            index_dirty: AtomicBool::new(index_dirty),
        }
    }

    pub fn next_map_id(&self) -> i32 {
        let id = self.last_map_id.fetch_add(1, Ordering::SeqCst) + 1;
        self.index_dirty.store(true, Ordering::Release);
        id
    }

    #[must_use]
    pub fn get_map(&self, id: i32) -> Option<Arc<Mutex<MapData>>> {
        if let Some(cached) = self.maps.get(&id) {
            return cached.value().clone();
        }
        let loaded = match read_map_data(&self.world_path, id) {
            Ok(Some(saved)) => MapData::from_saved_data(saved).map(|map| Arc::new(Mutex::new(map))),
            Ok(None) => None,
            Err(err) => {
                warn!("Failed to load map {id}: {err}");
                None
            }
        };
        self.maps.entry(id).or_insert(loaded).value().clone()
    }

    #[must_use]
    pub fn create_map(
        &self,
        id: i32,
        dimension: Dimension,
        x: i32,
        z: i32,
        scale: i8,
    ) -> Arc<Mutex<MapData>> {
        let map = Arc::new(Mutex::new(MapData::new(dimension, x, z, scale)));
        self.maps.insert(id, Some(map.clone()));
        map
    }

    #[must_use]
    pub fn create_fresh_map(
        &self,
        id: i32,
        dimension: Dimension,
        x: f64,
        z: f64,
        scale: i8,
    ) -> Arc<Mutex<MapData>> {
        let map = Arc::new(Mutex::new(MapData::create_fresh(dimension, x, z, scale)));
        self.maps.insert(id, Some(map.clone()));
        map
    }

    pub fn save_all(&self) -> Result<(), WorldInfoError> {
        let mut first_err: Option<WorldInfoError> = None;

        if self.index_dirty.swap(false, Ordering::AcqRel) {
            let last_id = self.last_map_id.load(Ordering::Acquire);
            if let Err(err) = write_map_index(&self.world_path, last_id) {
                self.index_dirty.store(true, Ordering::Release);
                first_err = Some(err);
            }
        }

        let entries: Vec<(i32, Arc<Mutex<MapData>>)> = self
            .maps
            .iter()
            .filter_map(|entry| {
                entry
                    .value()
                    .as_ref()
                    .map(|map| (*entry.key(), map.clone()))
            })
            .collect();

        for (id, map_arc) in entries {
            let snapshot = {
                let mut map = map_arc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !map.save_dirty {
                    continue;
                }
                map.save_dirty = false;
                map.to_saved_data()
            };

            if let Err(err) = write_map_data(&self.world_path, id, &snapshot) {
                let mut map = map_arc
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                map.save_dirty = true;
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }

        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }
}

#[derive(Clone)]
struct MapBanner {
    saved: MapBannerSaveData,
    icon: Option<MapIcon>,
}

impl MapBanner {
    fn from_world(world: &World, pos: BlockPos) -> Option<MapBannerSaveData> {
        let BlockEntityLookup::Loaded(Some(entity)) = world.get_block_entity_if_chunk_loaded(&pos)
        else {
            return None;
        };
        if !entity.as_any().is::<BannerBlockEntity>() {
            return None;
        }
        let color = banner_base_color(world.get_block(&pos))?;
        Some(MapBannerSaveData {
            pos: [pos.0.x, pos.0.y, pos.0.z],
            color: color.name().to_owned(),
            name: entity
                .get_custom_name()
                .map(|name| CustomNameImpl { name }.write_data()),
        })
    }
}

const MAP_HALF_SIZE: f32 = 63.0;
const MAX_TRACKED_DECORATIONS: usize = 256;

fn clamp_map_coordinate(delta: f32) -> i8 {
    if delta <= -MAP_HALF_SIZE {
        i8::MIN
    } else if delta >= MAP_HALF_SIZE {
        i8::MAX
    } else {
        (delta * 2.0 + 0.5) as i8
    }
}

pub struct MapData {
    pub scale: i8,
    pub locked: bool,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub dimension: Dimension,
    pub center_x: i32,
    pub center_z: i32,
    pub colors: Box<[u8; MAP_COLORS_LEN]>,
    pub decorations: Vec<MapDecoration>,
    banners: Vec<MapBanner>,
    holder_steps: HashMap<i32, u8>,
    pub frames: Vec<MapFrameSaveData>,
    pub dirty: bool,
    pub save_dirty: bool,
    pub fully_updated: bool,
    pub synced_players: HashSet<i32>,
}

impl MapData {
    #[must_use]
    pub fn new(dimension: Dimension, x: i32, z: i32, scale: i8) -> Self {
        Self {
            scale: scale.clamp(0, MAX_MAP_SCALE),
            locked: false,
            tracking_position: true,
            unlimited_tracking: false,
            dimension,
            center_x: x,
            center_z: z,
            colors: Box::new([0; MAP_COLORS_LEN]),
            decorations: Vec::new(),
            banners: Vec::new(),
            holder_steps: HashMap::new(),
            frames: Vec::new(),
            dirty: true,
            save_dirty: true,
            fully_updated: false,
            synced_players: HashSet::new(),
        }
    }

    #[must_use]
    pub fn create_fresh(dimension: Dimension, x: f64, z: f64, scale: i8) -> Self {
        let scale = scale.clamp(0, MAX_MAP_SCALE);
        let size = 128 * (1 << scale);
        let grid_x = ((x + 64.0) / f64::from(size)).floor() as i32;
        let grid_z = ((z + 64.0) / f64::from(size)).floor() as i32;
        let center_x = grid_x * size + size / 2 - 64;
        let center_z = grid_z * size + size / 2 - 64;
        Self::new(dimension, center_x, center_z, scale)
    }

    pub fn add_target_decoration(&mut self, target: BlockPos, icon_type: i32) {
        let scale = 1 << self.scale;
        let dx = (target.0.x - self.center_x) as f32 / scale as f32;
        let dz = (target.0.z - self.center_z) as f32 / scale as f32;
        let icon_x = (dx * 2.0 + 0.5).floor().clamp(-128.0, 127.0) as i8;
        let icon_z = (dz * 2.0 + 0.5).floor().clamp(-128.0, 127.0) as i8;
        self.decorations.push(MapDecoration {
            icon_type,
            x: icon_x,
            z: icon_z,
            direction: 8,
            display_name: None,
        });
        self.dirty = true;
    }

    /// Ports vanilla `MapItem.renderBiomePreviewMap`.
    pub fn render_biome_preview(&mut self, world: &World) {
        if world.dimension != self.dimension {
            return;
        }
        let scale = 1 << self.scale;
        let start_x = self.center_x / scale - 64;
        let start_z = self.center_z / scale - 64;
        let sea_level = world.sea_level;
        let world_gen = world.level.world_gen();

        let mut biome_ids = vec![0u8; MAP_COLORS_LEN];
        world_gen.sample_biome_ids_grid(start_x, start_z, scale, sea_level, 128, &mut biome_ids);
        let watery: Vec<bool> = biome_ids
            .iter()
            .map(|&id| {
                WorldgenBiome::MINECRAFT_WATER_ON_MAP_OUTLINES
                    .1
                    .contains(&u16::from(id))
            })
            .collect();

        for x in 1..127 {
            for z in 1..127 {
                let mut water_neighbors = 0u8;
                for dx in -1i32..=1 {
                    for dz in -1i32..=1 {
                        if dx == 0 && dz == 0 {
                            continue;
                        }
                        let nx = (x as i32 + dx) as usize;
                        let nz = (z as i32 + dz) as usize;
                        if watery[nz * 128 + nx] {
                            water_neighbors += 1;
                        }
                    }
                }

                let mut brightness = MAP_BRIGHTNESS_LOWEST;
                let mut color = MapColor::NONE_0;
                if watery[z * 128 + x] {
                    color = MapColor::COLOR_ORANGE;
                    if water_neighbors > 7 && z % 2 == 0 {
                        let stripe = ((x as i32 + ((z as f32).sin() * 7.0) as i32) / 8) % 5;
                        brightness = match stripe {
                            0 | 4 => MAP_BRIGHTNESS_LOW,
                            1 | 3 => MAP_BRIGHTNESS_NORMAL,
                            2 => MAP_BRIGHTNESS_HIGH,
                            _ => brightness,
                        };
                    } else if water_neighbors > 7 {
                        color = MapColor::NONE_0;
                    } else if water_neighbors > 5 {
                        brightness = MAP_BRIGHTNESS_NORMAL;
                    } else if water_neighbors > 1 {
                        brightness = MAP_BRIGHTNESS_LOW;
                    }
                } else if water_neighbors > 0 {
                    color = MapColor::COLOR_BROWN;
                    brightness = if water_neighbors > 3 {
                        MAP_BRIGHTNESS_NORMAL
                    } else {
                        MAP_BRIGHTNESS_LOWEST
                    };
                }

                if color != MapColor::NONE_0 {
                    self.set_color(x, z, color.id * 4 + brightness);
                }
            }
        }

        self.fully_updated = true;
    }

    #[must_use]
    pub fn from_saved_data(saved: MapSavedData) -> Option<Self> {
        let dimension = Dimension::from_name(&saved.dimension)?.clone();
        let mut map = Self {
            scale: saved.scale.clamp(0, MAX_MAP_SCALE),
            locked: saved.locked,
            tracking_position: saved.tracking_position,
            unlimited_tracking: saved.unlimited_tracking,
            dimension,
            center_x: saved.center_x,
            center_z: saved.center_z,
            colors: saved.colors,
            decorations: Vec::new(),
            banners: Vec::new(),
            holder_steps: HashMap::new(),
            frames: saved.frames,
            dirty: true,
            save_dirty: false,
            fully_updated: true,
            synced_players: HashSet::new(),
        };
        for mut saved in saved.banners {
            saved.name = saved
                .name
                .as_ref()
                .and_then(TextComponent::try_from_nbt)
                .map(|name| CustomNameImpl { name }.write_data());
            let icon = map.banner_icon(&saved, None);
            map.banners.push(MapBanner { saved, icon });
        }
        Some(map)
    }

    #[must_use]
    pub fn to_saved_data(&self) -> MapSavedData {
        MapSavedData {
            dimension: self.dimension.minecraft_name.to_string(),
            center_x: self.center_x,
            center_z: self.center_z,
            scale: self.scale.clamp(0, MAX_MAP_SCALE),
            colors: self.colors.clone(),
            tracking_position: self.tracking_position,
            unlimited_tracking: self.unlimited_tracking,
            locked: self.locked,
            banners: self
                .banners
                .iter()
                .map(|banner| banner.saved.clone())
                .collect(),
            frames: self.frames.clone(),
        }
    }

    /// Returns the full color data if `player_id` has not received the current colors yet.
    pub fn take_colors_for(&mut self, player_id: i32) -> Option<Box<[u8; MAP_COLORS_LEN]>> {
        if !self.dirty && self.synced_players.contains(&player_id) {
            return None;
        }
        self.synced_players.insert(player_id);
        self.dirty = false;
        Some(self.colors.clone())
    }

    pub fn decoration_icons(&self) -> impl Iterator<Item = MapIcon> + '_ {
        self.decorations
            .iter()
            .map(|decoration| MapIcon {
                icon_type: VarInt(decoration.icon_type),
                x: decoration.x,
                z: decoration.z,
                direction: decoration.direction,
                display_name: decoration
                    .display_name
                    .as_ref()
                    .map(|name| TextComponent::text(name.clone())),
            })
            .chain(self.banners.iter().filter_map(|marker| marker.icon.clone()))
    }

    fn banner_icon(&self, banner: &MapBannerSaveData, world: Option<&World>) -> Option<MapIcon> {
        // Saved decorations use block coordinates, newly placed ones use block centers.
        let offset = if world.is_some() { 0.5 } else { 0.0 };
        let scale = f64::from(1 << self.scale);
        let x = ((f64::from(banner.pos[0]) + offset - f64::from(self.center_x)) / scale) as f32;
        let z = ((f64::from(banner.pos[2]) + offset - f64::from(self.center_z)) / scale) as f32;
        if (x.abs() > MAP_HALF_SIZE || z.abs() > MAP_HALF_SIZE)
            && (world.is_some() || !self.unlimited_tracking)
        {
            return None;
        }
        let kind = MapDecorationType::from_name(&format!("banner_{}", banner.color))?;
        let direction = if let Some(world) = world
            && self.dimension == Dimension::THE_NETHER
        {
            let s = (world.get_world_age() / 10) as i32;
            let noise = s
                .wrapping_mul(s)
                .wrapping_mul(34_187_121)
                .wrapping_add(s.wrapping_mul(121));
            ((noise >> 15) & 15) as i8
        } else {
            8
        };
        Some(MapIcon::new(
            VarInt(kind.id as i32),
            clamp_map_coordinate(x),
            clamp_map_coordinate(z),
            direction,
            banner.name.as_ref().map(TextComponent::from_nbt),
        ))
    }

    pub(crate) fn track_frame(&mut self, frame: MapFrameSaveData) {
        if let Some(old) = self.frames.iter_mut().find(|old| old.pos == frame.pos) {
            if *old == frame {
                return;
            }
            *old = frame;
        } else {
            self.frames.push(frame);
        }
        self.save_dirty = true;
    }

    pub(crate) fn remove_frame(&mut self, pos: [i32; 3]) {
        let before = self.frames.len();
        self.frames.retain(|frame| frame.pos != pos);
        self.save_dirty |= before != self.frames.len();
    }

    fn over_decoration_limit(&self, world: &World, map_id: i32) -> bool {
        let scale = 1 << self.scale;
        let mut count = self.banners.iter().filter(|b| b.icon.is_some()).count();
        count += self
            .frames
            .iter()
            .filter(|frame| {
                self.unlimited_tracking
                    || (frame.pos[0].abs_diff(self.center_x) <= 63 * scale
                        && frame.pos[2].abs_diff(self.center_z) <= 63 * scale)
            })
            .count();
        count += self
            .decorations
            .iter()
            .filter(|d| {
                MapDecorationType::from_id(d.icon_type as u32).is_some_and(|kind| kind.track_count)
            })
            .count();
        let players = world.players.load();
        if count + players.len() <= MAX_TRACKED_DECORATIONS {
            return false;
        }
        if self.tracking_position && self.dimension == world.dimension {
            let matches = |stack: &ItemStack| {
                stack.item == &Item::FILLED_MAP
                    && stack
                        .get_data_component::<MapIdImpl>()
                        .is_some_and(|id| id.id == map_id)
            };
            count += players
                .iter()
                .filter(|player| {
                    let pos = player.position();
                    let radius = 320.0 * f64::from(1 << self.scale);
                    if !self.unlimited_tracking
                        && ((pos.x - f64::from(self.center_x)).abs() >= radius
                            || (pos.z - f64::from(self.center_z)).abs() >= radius)
                    {
                        return false;
                    }
                    let inventory = player.inventory();
                    matches(&inventory.get_stack_in_hand(Hand::Left))
                        || inventory
                            .main_inventory
                            .read()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .iter()
                            .any(matches)
                })
                .count();
        }
        count > MAX_TRACKED_DECORATIONS
    }

    pub(crate) fn toggle_banner(&mut self, world: &World, pos: BlockPos, map_id: i32) -> bool {
        let Some(saved) = MapBanner::from_world(world, pos) else {
            return false;
        };
        let Some(icon) = self.banner_icon(&saved, Some(world)) else {
            return false;
        };
        let index = self.banners.iter().position(|b| b.saved.pos == saved.pos);
        if let Some(i) = index
            && self.banners[i].saved == saved
        {
            self.banners.remove(i);
        } else {
            if self.over_decoration_limit(world, map_id) {
                return false;
            }
            let marker = MapBanner {
                saved,
                icon: Some(icon),
            };
            if let Some(i) = index {
                self.banners[i] = marker;
            } else {
                self.banners.push(marker);
            }
        }
        self.mark_dirty();
        true
    }

    fn check_banners(&mut self, world: &World, player: &Player, scale: i32, changed_columns: u128) {
        let id = player.entity_id();
        if !self.holder_steps.contains_key(&id) {
            let players = world.players.load();
            self.holder_steps
                .retain(|key, _| players.iter().any(|p| p.entity_id() == *key));
        }
        let step = self.holder_steps.entry(id).or_default();
        *step = (*step + 1) & 15;
        if self.banners.is_empty() || world.dimension.has_ceiling {
            return;
        }
        let player_pos = player.position();
        let px = (player_pos.x - f64::from(self.center_x)).floor() as i32 / scale;
        let pz = (player_pos.z - f64::from(self.center_z)).floor() as i32 / scale;
        let radius = 128 / scale;
        // MapItem.update continues into the next column while pixels keep changing.
        let mut sampled = 0u128;
        let mut consecutive = false;
        for column in (px - radius + 1).max(-64)..(px + radius).min(64) {
            if column & 15 == i32::from(*step) || consecutive {
                let bit = 1u128 << (column + 64);
                sampled |= bit;
                consecutive = changed_columns & bit != 0;
            }
        }
        let before = self.banners.len();
        self.banners.retain(|marker| {
            let [x, y, z] = marker.saved.pos;
            let column = x.div_euclid(scale) - self.center_x / scale;
            let row = z.div_euclid(scale) - self.center_z / scale;
            if !(-64..64).contains(&column)
                || sampled & (1u128 << (column + 64)) == 0
                || !(-65..64).contains(&row)
                || !(pz - radius - 1..pz + radius).contains(&row)
            {
                return true;
            }
            let pos = BlockPos::new(x, y, z);
            MapBanner::from_world(world, pos).as_ref() == Some(&marker.saved)
                || !world.is_loaded(&pos)
        });
        if self.banners.len() != before {
            self.mark_dirty();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.save_dirty = true;
        self.synced_players.clear();
    }

    pub fn set_color(&mut self, x: usize, z: usize, color: u8) {
        if x < 128 && z < 128 {
            let idx = z * 128 + x;
            if self.colors[idx] != color {
                self.colors[idx] = color;
                self.mark_dirty();
            }
        }
    }

    fn sample_map_cell(world: &World, base_x: i32, base_z: i32, scale: i32) -> (u8, f64, u32) {
        let mut height_sum = 0.0;
        let mut water_depth: u32 = 0;
        let mut color_counts = [0u16; 64];

        for sx in 0..scale {
            for sz in 0..scale {
                let wx = base_x + sx;
                let wz = base_z + sz;
                if world.dimension.has_ceiling {
                    let mut hash = wx.wrapping_add(wz.wrapping_mul(231_871));
                    hash = hash
                        .wrapping_mul(hash)
                        .wrapping_mul(31_287_121)
                        .wrapping_add(hash.wrapping_mul(11));
                    let color_id = if (hash >> 20) & 1 == 0 {
                        lodatium_data::Block::DIRT.map_color
                    } else {
                        lodatium_data::Block::STONE.map_color
                    };
                    if let Some(slot) = color_counts.get_mut(usize::from(color_id)) {
                        *slot = slot.saturating_add(1);
                    }
                    height_sum += 100.0;
                } else {
                    if !world.level.is_chunk_loaded(&Vector2::new(wx >> 4, wz >> 4)) {
                        continue;
                    }
                    let mut y = world.get_top_block(Vector2::new(wx, wz));
                    let mut block = world.get_block(&BlockPos::new(wx, y, wz));
                    while y > world.min_y && block.map_color == 0 {
                        y -= 1;
                        block = world.get_block(&BlockPos::new(wx, y, wz));
                    }
                    let (_, fluid_state) =
                        world.get_fluid_and_fluid_state(&BlockPos::new(wx, y, wz));
                    if !fluid_state.is_empty {
                        let mut wy = y;
                        while wy > world.min_y
                            && !world
                                .get_fluid_and_fluid_state(&BlockPos::new(wx, wy, wz))
                                .1
                                .is_empty
                        {
                            water_depth += 1;
                            wy -= 1;
                        }
                    }
                    height_sum += f64::from(y + 1);
                    if let Some(slot) = color_counts.get_mut(usize::from(block.map_color)) {
                        *slot = slot.saturating_add(1);
                    }
                }
            }
        }

        let mut color = 0u8;
        let mut best_count = 0u16;
        for (id, &count) in color_counts.iter().enumerate().skip(1) {
            if count > best_count {
                best_count = count;
                color = id as u8;
            }
        }
        let cell_area = f64::from(scale * scale);
        (color, height_sum / cell_area, water_depth)
    }

    pub fn update(&mut self, player: &Player) {
        let world = player.world();
        if world.dimension != self.dimension {
            return;
        }
        let scale = 1i32 << self.scale;
        let mut changed_columns = 0u128;
        let center_x = self.center_x;
        let center_z = self.center_z;

        let player_pos = player.position();
        let player_x = player_pos.x.floor() as i32;
        let player_z = player_pos.z.floor() as i32;

        let center_img_x = (player_x - center_x).div_euclid(scale) + 64;
        let center_img_z = (player_z - center_z).div_euclid(scale) + 64;
        let mut radius = 128 / scale;
        if world.dimension.has_ceiling {
            radius /= 2;
        }

        let min_x = (center_img_x - radius + 1).max(0);
        let max_x = (center_img_x + radius).min(128);
        let min_z = (center_img_z - radius + 1).max(0);
        let max_z = (center_img_z + radius).min(128);
        let cell_area = f64::from(scale * scale);

        for img_x in min_x..max_x {
            let mut prev_avg_height = 0.0;
            for img_z in min_z..max_z {
                let dx = img_x - center_img_x;
                let dz = img_z - center_img_z;
                if dx * dx + dz * dz >= radius * radius {
                    continue;
                }

                let base_x = (img_x - 64) * scale + center_x;
                let base_z = (img_z - 64) * scale + center_z;
                if !world
                    .level
                    .is_chunk_loaded(&Vector2::new(base_x >> 4, base_z >> 4))
                {
                    continue;
                }

                let (color, avg_height, water_depth) =
                    Self::sample_map_cell(&world, base_x, base_z, scale);
                let dither = f64::from((img_x + img_z) & 1);
                let brightness = if color == MapColor::WATER.id {
                    let d2 = (f64::from(water_depth) / cell_area).mul_add(0.1, dither * 0.2);
                    if d2 < 0.5 {
                        MAP_BRIGHTNESS_HIGH
                    } else if d2 > 0.9 {
                        MAP_BRIGHTNESS_LOW
                    } else {
                        MAP_BRIGHTNESS_NORMAL
                    }
                } else {
                    let d2 = (avg_height - prev_avg_height) * 4.0 / f64::from(scale + 4)
                        + dither.mul_add(0.4, -0.2);
                    if d2 > 0.6 {
                        MAP_BRIGHTNESS_HIGH
                    } else if d2 < -0.6 {
                        MAP_BRIGHTNESS_LOW
                    } else {
                        MAP_BRIGHTNESS_NORMAL
                    }
                };
                prev_avg_height = avg_height;

                let packed = if color == 0 {
                    0
                } else {
                    color * 4 + brightness
                };
                if self.colors[(img_z * 128 + img_x) as usize] != packed {
                    changed_columns |= 1u128 << img_x;
                    self.set_color(img_x as usize, img_z as usize, packed);
                }
            }
        }
        self.fully_updated = true;
        self.check_banners(&world, player, scale, changed_columns);
    }
}

#[derive(Clone)]
pub struct MapDecoration {
    pub icon_type: i32,
    pub x: i8,
    pub z: i8,
    pub direction: i8,
    pub display_name: Option<String>,
}

/// Finds the nearest structure matching a `#tag` or single structure ID for an exploration map.
#[must_use]
pub fn find_nearest_structure_for_destination(
    world: &World,
    origin: BlockPos,
    destination: &str,
    search_radius: i32,
) -> Option<BlockPos> {
    let structure_keys: Vec<StructureKeys> = if let Some(raw_tag) = destination.strip_prefix('#') {
        let tag_key = if raw_tag.contains(':') {
            raw_tag.to_string()
        } else {
            format!("minecraft:{raw_tag}")
        };
        lodatium_data::tag_runtime::get_tag_values_resolved(
            RegistryKey::WorldgenStructure,
            &tag_key,
        )?
        .iter()
        .filter_map(|name| StructureKeys::from_name(name))
        .collect()
    } else {
        let key_name = destination
            .strip_prefix("minecraft:")
            .unwrap_or(destination);
        vec![StructureKeys::from_name(key_name)?]
    };

    if structure_keys.is_empty() {
        return None;
    }

    let world_gen = world.level.world_gen();
    let mut scans: Vec<(usize, Vec<StructureKeys>)> = Vec::new();
    for key in structure_keys {
        let Some(set_index) = structure_set_containing(key) else {
            continue;
        };
        if !world_gen.can_locate_structure(set_index, key) {
            continue;
        }
        if let Some((_, keys)) = scans.iter_mut().find(|(idx, _)| *idx == set_index) {
            keys.push(key);
        } else {
            scans.push((set_index, vec![key]));
        }
    }

    let mut best: Option<(BlockPos, i64)> = None;
    for (set_index, keys) in scans {
        let set = &StructureSet::ALL[set_index];
        let found = match &set.placement.placement_type {
            StructurePlacementType::ConcentricRings(_) => {
                match find_nearest_structure(origin, &[&set.placement], search_radius, &world_gen) {
                    StructureSearch::Found(pos) => Some(pos),
                    StructureSearch::Pending | StructureSearch::NotFound => None,
                }
            }
            StructurePlacementType::RandomSpread(_) => {
                find_nearest_structure_start(origin, set, &keys, search_radius, &world_gen)
                    .map(|(pos, _)| pos)
            }
        };

        if let Some(pos) = found {
            let dx = i64::from(pos.0.x - origin.0.x);
            let dz = i64::from(pos.0.z - origin.0.z);
            let dist_sq = dx * dx + dz * dz;
            if best.is_none_or(|(_, best_dist)| dist_sq < best_dist) {
                best = Some((pos, dist_sq));
            }
        }
    }

    best.map(|(pos, _)| pos)
}

/// Creates a new exploration map pointing at `target` with biome outline preview and target icon.
#[must_use]
pub fn create_exploration_map(
    world: &World,
    target: BlockPos,
    zoom: i8,
    decoration_id: i32,
) -> Option<i32> {
    let server = world.server.upgrade()?;
    let map_id = server.next_map_id();
    let map = server.map_manager.create_fresh_map(
        map_id,
        world.dimension.clone(),
        f64::from(target.0.x),
        f64::from(target.0.z),
        zoom,
    );
    let mut data = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    data.unlimited_tracking = true;
    data.render_biome_preview(world);
    data.add_target_decoration(target, decoration_id);
    drop(data);
    server
        .plugin_manager
        .fire_blocking(&server, MapInitializeEvent::new(map_id));
    Some(map_id)
}

/// Resolves `minecraft:map_post_processing` (`MapItem.onCraftedPostProcess`) on a crafted map stack.
pub fn resolve_map_post_processing(
    stack: &mut lodatium_data::item_stack::ItemStack,
    server: &crate::server::Server,
) -> bool {
    use lodatium_data::data_component::DataComponent;
    use lodatium_data::data_component_impl::{MapIdImpl, MapPostProcessing, MapPostProcessingImpl};

    let Some(post) = stack
        .get_data_component::<MapPostProcessingImpl>()
        .and_then(|p| p.processing)
    else {
        return false;
    };
    let Some(orig_id) = stack.get_data_component::<MapIdImpl>().map(|m| m.id) else {
        return false;
    };
    let Some(orig_arc) = server.map_manager.get_map(orig_id) else {
        return false;
    };
    let Ok(orig) = orig_arc.try_lock() else {
        return false;
    };
    let new_id = server.next_map_id();
    match post {
        MapPostProcessing::Scale => {
            let new_scale = (orig.scale + 1).min(MAX_MAP_SCALE);
            let new_arc = server.map_manager.create_fresh_map(
                new_id,
                orig.dimension.clone(),
                f64::from(orig.center_x),
                f64::from(orig.center_z),
                new_scale,
            );
            if let Ok(mut new_map) = new_arc.try_lock() {
                new_map.tracking_position = orig.tracking_position;
                new_map.unlimited_tracking = orig.unlimited_tracking;
            }
        }
        MapPostProcessing::Lock => {
            let new_arc = server.map_manager.create_map(
                new_id,
                orig.dimension.clone(),
                orig.center_x,
                orig.center_z,
                orig.scale,
            );
            if let Ok(mut new_map) = new_arc.try_lock() {
                new_map.locked = true;
                new_map.tracking_position = orig.tracking_position;
                new_map.unlimited_tracking = orig.unlimited_tracking;
                *new_map.colors = *orig.colors;
                new_map.decorations.clone_from(&orig.decorations);
                new_map.banners.clone_from(&orig.banners);
                new_map.frames.clone_from(&orig.frames);
                new_map.dirty = true;
                new_map.save_dirty = true;
                new_map.fully_updated = true;
            }
        }
    }
    stack
        .patch
        .retain(|(id, _)| *id != DataComponent::MapPostProcessing);
    stack.set_data_component(MapIdImpl { id: new_id });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestServer;
    use crate::{block::registry::BlockActionResult, entity::ai::test_support};
    use lodatium_data::{Block, BlockDirection};
    use lodatium_util::math::vector3::Vector3;
    use lodatium_world::{chunk::ChunkData, world::BlockFlags};

    #[tokio::test]
    async fn banner_marker_tracks_the_named_block_across_reload()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Mapper")?;
        let pos = BlockPos::new(3, 64, 5);
        world
            .level
            .loaded_chunks
            .insert(pos.chunk_position(), ChunkData::empty_sync(0, 0));
        world.set_block_state(
            &pos.down(),
            Block::STONE.default_state.id,
            BlockFlags::empty(),
        );
        world.set_block_state(
            &pos,
            Block::RED_BANNER.default_state.id,
            BlockFlags::empty(),
        );
        let banner = world.get_block_entity(&pos).ok_or("missing banner")?;
        let mut stack = ItemStack::new(1, &Item::RED_BANNER);
        let name = TextComponent::text("Home").bold();
        stack.set_data_component(CustomNameImpl { name: name.clone() });
        banner.apply_item_components(&stack);

        let id = server.next_map_id();
        let map = server
            .map_manager
            .create_map(id, Dimension::OVERWORLD.clone(), 0, 0, 1);
        let mut filled = ItemStack::new(1, &Item::FILLED_MAP);
        filled.set_data_component(MapIdImpl { id });
        let uses = || {
            player.get_stat(
                lodatium_data::statistic::StatisticCategory::Used,
                i32::from(Item::FILLED_MAP.id),
            )
        };
        let mut use_map = |location| {
            crate::item::record_item_use(&player, filled.item);
            server.item_registry.use_on_block(
                &mut filled,
                &player,
                location,
                BlockDirection::Up,
                Vector3::default(),
                &Block::RED_BANNER,
                &server,
            )
        };
        assert!(use_map(pos) == BlockActionResult::Success);
        assert_eq!(uses(), 1);
        assert!(use_map(pos.up()) == BlockActionResult::Fail);
        assert_eq!(uses(), 1);
        let saved = {
            let map = map
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let icon = map.decoration_icons().next().ok_or("missing marker")?;
            assert_eq!(
                icon,
                MapIcon::new(
                    VarInt(MapDecorationType::BANNER_RED.id as i32),
                    4,
                    6,
                    8,
                    Some(name)
                )
            );
            map.to_saved_data()
        };
        assert!(use_map(pos) == BlockActionResult::Success);
        assert!(
            map.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .decoration_icons()
                .next()
                .is_none()
        );
        let mut restored = MapData::from_saved_data(saved).ok_or("missing map")?;
        assert_eq!(restored.decoration_icons().count(), 1);
        banner.apply_item_components(&ItemStack::new(1, &Item::RED_BANNER));
        for _ in 0..16 {
            restored.update(&player);
        }
        assert!(restored.to_saved_data().banners.is_empty());
        assert!(restored.save_dirty);

        // The limit check is strict, and removing an existing marker is always allowed.
        for entity_id in 0..=256 {
            restored.track_frame(MapFrameSaveData {
                pos: [entity_id % 16, 64, entity_id / 16],
                rotation: 0,
                entity_id,
            });
        }
        assert!(!restored.toggle_banner(&world, pos, id));
        restored.remove_frame([0, 64, 16]);
        assert!(restored.toggle_banner(&world, pos, id));
        assert!(restored.toggle_banner(&world, pos, id));
        Ok(())
    }

    #[tokio::test]
    async fn banner_limit_tracks_live_frames_across_moves_and_removal()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::{
            Entity, EntityBase, RemovalReason, decoration::item_frame::ItemFrameEntity,
        };
        use lodatium_data::entity::EntityType;
        use lodatium_nbt::compound::NbtCompound;
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let id = server.next_map_id();
        let map = server
            .map_manager
            .create_map(id, Dimension::OVERWORLD.clone(), 0, 0, 1);
        let mut filled = ItemStack::new(1, &Item::FILLED_MAP);
        filled.set_data_component(MapIdImpl { id });
        let frame = Arc::new(ItemFrameEntity::new(Entity::new(
            world.clone(),
            Vector3::new(1.5, 64.5, 1.5),
            &EntityType::ITEM_FRAME,
        )));
        assert!(world.add_entity_silent(frame.clone()));
        let markers = || {
            map.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .frames
                .clone()
        };
        frame.set_item(filled.clone(), false);
        frame.send_map_data(&world);
        frame
            .teleport_with_cause(
                Vector3::new(5.5, 64.5, 1.5),
                None,
                None,
                world.clone(),
                crate::plugin::api::events::player::player_teleport::TeleportCause::Command,
            )
            .ok_or("frame teleport failed")?;
        // Inspect the saved markers before the next periodic send.
        assert_eq!(markers().len(), 1);
        assert_eq!(markers()[0].pos, [5, 64, 1]);
        let mut tag = NbtCompound::new();
        tag.put_compound(
            "Item",
            ItemStack::new(1, &Item::STONE)
                .to_nbt()
                .ok_or("missing item")?,
        );
        frame.read_custom_nbt(&tag);
        assert!(markers().is_empty());
        frame.set_item(filled, false);
        frame.send_map_data(&world);
        frame.on_remove(RemovalReason::UnloadedToChunk);
        assert_eq!(markers().len(), 1);
        frame.set_fixed(true);
        // An unloaded frame may still have the same numeric ID from an earlier session.
        map.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .track_frame(MapFrameSaveData {
                pos: [8, 64, 1],
                rotation: 0,
                entity_id: frame.get_entity().entity_id,
            });
        frame.kill(frame.as_ref());
        assert_eq!(markers().len(), 1);
        assert_eq!(markers()[0].pos, [8, 64, 1]);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn map_update_renders_water_depth_majority_color_wide_refresh_and_nether()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::{EntityBase, ai::test_support};

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "MapTest")?;
        player.get_entity().set_pos(Vector3::new(0.5, 70.0, 0.5));

        for cx in -4..=4 {
            for cz in -4..=4 {
                world
                    .level
                    .loaded_chunks
                    .insert(Vector2::new(cx, cz), ChunkData::empty_sync(cx, cz));
            }
        }

        // Shallow water (depth 1) at (2, 64, 2) vs deep water (depth 14) at (2, 64, 20).
        world.set_block_state(
            &BlockPos::new(2, 63, 2),
            Block::STONE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        world.set_block_state(
            &BlockPos::new(2, 64, 2),
            Block::WATER.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        for y in 51..=64 {
            world.set_block_state(
                &BlockPos::new(2, y, 20),
                Block::WATER.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
        }
        world.set_block_state(
            &BlockPos::new(2, 50, 20),
            Block::STONE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        // Far block beyond old radius 16 at (40, 64, 0).
        world.set_block_state(
            &BlockPos::new(40, 64, 0),
            Block::GOLD_BLOCK.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );

        let mut map = MapData::new(Dimension::OVERWORLD, 0, 0, 0);
        map.update(&player);
        let shallow = map.colors[66 * 128 + 66];
        let deep = map.colors[84 * 128 + 66];
        assert_eq!(shallow / 4, MapColor::WATER.id);
        assert_eq!(deep / 4, MapColor::WATER.id);
        assert_eq!(shallow % 4, MAP_BRIGHTNESS_HIGH);
        assert_eq!(deep % 4, MAP_BRIGHTNESS_LOW);
        assert_eq!(map.colors[64 * 128 + 104] / 4, Block::GOLD_BLOCK.map_color);

        // Scale 1 (2x2 per pixel): 3 stone + 1 grass block selects stone as majority.
        world.set_block_state(
            &BlockPos::new(10, 64, 10),
            Block::GRASS_BLOCK.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        for (x, z) in [(11, 10), (10, 11), (11, 11)] {
            world.set_block_state(
                &BlockPos::new(x, 64, z),
                Block::STONE.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
        }
        let mut scaled = MapData::new(Dimension::OVERWORLD, 0, 0, 1);
        scaled.update(&player);
        assert_eq!(scaled.colors[69 * 128 + 69] / 4, Block::STONE.map_color);

        // Ceiling dimension renders deterministic DIRT/STONE pattern.
        let mut nether_map = MapData::new(Dimension::THE_NETHER, 0, 0, 0);
        let nether_world = server
            .get_loaded_world(&Dimension::THE_NETHER)
            .unwrap_or_else(|| {
                server.create_world("world_nether".to_owned(), Dimension::THE_NETHER)
            });
        nether_world
            .level
            .loaded_chunks
            .insert(Vector2::new(0, 0), ChunkData::empty_sync(0, 0));
        player.get_entity().set_world(nether_world);
        nether_map.update(&player);
        let c = nether_map.colors[64 * 128 + 64] / 4;
        assert!(c == Block::DIRT.map_color || c == Block::STONE.map_color);

        server.shutdown().await;
        Ok(())
    }
}
