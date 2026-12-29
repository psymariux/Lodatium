use lodatium_data::placed_feature::PlacedFeature as PlacedFeatureKey;
use lodatium_data::structures::{Structure, StructureKeys, StructureType};
use lodatium_data::translation;
use lodatium_data::{Block, BlockStateId, Mirror, Rotation};
use lodatium_util::identifier::Identifier;
use lodatium_util::math::block_box::BlockBox;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::random::hash_block_pos;
use lodatium_util::text::TextComponent;
use lodatium_world::generation::proto_chunk::ProtoChunk;
use lodatium_world::world::{BlockAccessor, WorldPortalExt};

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::argument_type::JavaClientArgumentType;
use crate::command::argument_types::coordinates::block_pos::BlockPosArgumentType;
use crate::command::argument_types::core::float::FloatArgumentType;
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::argument_types::core::string::StringArgumentType;
use crate::command::argument_types::identifier::IdentifierArgumentType;
use crate::command::argument_types::registry_id::RegistryIdArgumentType;
use crate::command::argument_types::template::TemplateNameArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::command::suggestion::provider::{SuggestionProvider, SuggestionProviderResult};
use crate::command::suggestion::suggestions::SuggestionsBuilder;
use crate::world::block_placer::WorldBlockPlacer;
use lodatium_world::generation::feature::placed_features::with_placed_configured_feature;
use lodatium_world::generation::structure::structures::StructureGeneratorContext;
use lodatium_world::generation::structure::structures::jigsaw::{
    PoolElementStructurePiece, place_pool_element_templates,
};
use lodatium_world::generation::structure::structures::jigsaw_placement::{
    DimensionPadding, JigsawPlacement, LiquidSettings, MaxDistance, PoolAliasLookup,
};
use lodatium_world::generation::structure::template::BlockPlacer;

use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::random::legacy_rand::LegacyRand;
use lodatium_util::random::{RandomGenerator, RandomImpl};

const DESCRIPTION: &str = "Places a structure template in the world.";
const PERMISSION: &str = "minecraft:command.place";

static TEMPLATE_NOT_FOUND: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_PLACE_TEMPLATE_INVALID,
    "commands.place.template.invalid",
);
static JIGSAW_FAILED: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_PLACE_JIGSAW_FAILED,
    "commands.place.jigsaw.failed",
);
static STRUCTURE_INVALID: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_PLACE_STRUCTURE_INVALID,
    "commands.place.structure.invalid",
);
static FEATURE_INVALID: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_PLACE_FEATURE_INVALID,
    "commands.place.feature.invalid",
);
static INVALID_ROTATION: CommandErrorType<1> =
    CommandErrorType::new("Invalid rotation: %s", "Invalid rotation: %s");
static INVALID_MIRROR: CommandErrorType<1> =
    CommandErrorType::new("Invalid mirror: %s", "Invalid mirror: %s");

fn parse_rotation(raw: &str) -> Result<Rotation, CommandSyntaxError> {
    match raw {
        "none" => Ok(Rotation::None),
        "clockwise_90" => Ok(Rotation::Clockwise90),
        "180" => Ok(Rotation::Rotate180),
        "counterclockwise_90" => Ok(Rotation::CounterClockwise90),
        other => {
            Err(INVALID_ROTATION.create_without_context(TextComponent::text(other.to_owned())))
        }
    }
}

fn parse_mirror(raw: &str) -> Result<Mirror, CommandSyntaxError> {
    match raw {
        "none" => Ok(Mirror::None),
        "left_right" => Ok(Mirror::LeftRight),
        "front_back" => Ok(Mirror::FrontBack),
        other => Err(INVALID_MIRROR.create_without_context(TextComponent::text(other.to_owned()))),
    }
}

const fn rotated_bounds(size: Vector3<i32>, rotation: Rotation) -> Vector3<i32> {
    match rotation {
        Rotation::Clockwise90 | Rotation::CounterClockwise90 => {
            Vector3::new(size.z, size.y, size.x)
        }
        Rotation::None | Rotation::Rotate180 => size,
    }
}

struct StaticWordSuggestions(&'static [&'static str]);

impl SuggestionProvider for StaticWordSuggestions {
    fn suggest(
        &self,
        _context: &CommandContext,
        mut builder: SuggestionsBuilder,
    ) -> SuggestionProviderResult {
        for word in self.0 {
            builder = builder.suggest(*word);
        }
        builder.build()
    }
}

struct TemplateOptionsPlacer<'a, P: BlockPlacer> {
    inner: &'a mut P,
    origin: Vector3<i32>,
    mirror: Mirror,
    bounds_size: Vector3<i32>,
    integrity: f32,
    rng: LegacyRand,
    last_pos: Option<Vector3<i32>>,
    last_skipped: bool,
}

impl<'a, P: BlockPlacer> TemplateOptionsPlacer<'a, P> {
    const fn new(
        inner: &'a mut P,
        origin: Vector3<i32>,
        mirror: Mirror,
        bounds_size: Vector3<i32>,
        integrity: f32,
        seed: i32,
    ) -> Self {
        Self {
            inner,
            origin,
            mirror,
            bounds_size,
            integrity,
            rng: LegacyRand::from_seed(seed as u64),
            last_pos: None,
            last_skipped: false,
        }
    }
}

impl<P: BlockPlacer> BlockPlacer for TemplateOptionsPlacer<'_, P> {
    fn get_block_state(&self, pos: &Vector3<i32>) -> BlockStateId {
        self.inner.get_block_state(pos)
    }

    fn set_block_state(&mut self, pos: &Vector3<i32>, state: &lodatium_data::BlockState) {
        if self.integrity < 1.0 && self.rng.next_f32() >= self.integrity {
            self.last_skipped = true;
            self.last_pos = None;
            return;
        }
        let target_pos = if self.mirror == Mirror::None {
            *pos
        } else {
            let local = Vector3::new(
                pos.x - self.origin.x,
                pos.y - self.origin.y,
                pos.z - self.origin.z,
            );
            let mirrored = self.mirror.transform_pos(local, self.bounds_size);
            Vector3::new(
                self.origin.x + mirrored.x,
                self.origin.y + mirrored.y,
                self.origin.z + mirrored.z,
            )
        };
        let target_state = if self.mirror == Mirror::None {
            state
        } else {
            Block::from_id(state.id.to_block_id()).mirror(state.id, self.mirror)
        };
        self.inner.set_block_state(&target_pos, target_state);
        self.last_pos = Some(target_pos);
        self.last_skipped = false;
    }

    fn add_block_entity(&mut self, mut nbt: lodatium_nbt::compound::NbtCompound) {
        if self.last_skipped {
            return;
        }
        if let Some(pos) = self.last_pos {
            nbt.put_int("x", pos.x);
            nbt.put_int("y", pos.y);
            nbt.put_int("z", pos.z);
        }
        self.inner.add_block_entity(nbt);
    }

    fn get_height(&self, heightmap: lodatium_util::HeightMap, x: i32, z: i32) -> Option<i32> {
        self.inner.get_height(heightmap, x, z)
    }
}

const CHUNK_DIM: i32 = 16;

/// Clamps a world Y into valid chunk bounds, placing the surface one block below the target.
fn ground_y(block_y: i32, chunk_min_y: i32, chunk_height: i32) -> i32 {
    (block_y - 1).clamp(chunk_min_y, chunk_min_y + chunk_height - 1)
}

/// Vanilla-style chunk-seed derivation used by structure pieces and feature generators.
const fn chunk_population_seed(cx: i32, cz: i32, world_seed: u64) -> u64 {
    (cx as i64)
        .wrapping_mul(341873128712)
        .wrapping_add((cz as i64).wrapping_mul(132897987541))
        .wrapping_add(world_seed as i64) as u64
}

/// Minimal `WorldPortalExt` implementation for synthetic chunk placement.
struct CommandBlockRegistry;

impl WorldPortalExt for CommandBlockRegistry {
    fn can_place_at(
        &self,
        block: &lodatium_data::Block,
        state: &lodatium_data::BlockState,
        block_accessor: &dyn BlockAccessor,
        block_pos: &BlockPos,
    ) -> bool {
        crate::block::registry::default_registry().can_place_at(
            None,
            None,
            block_accessor,
            None,
            block,
            state,
            block_pos,
            None,
            None,
        )
    }

    fn mirror(
        &self,
        block: &lodatium_data::Block,
        state_id: BlockStateId,
        mirror: Mirror,
    ) -> &'static lodatium_data::BlockState {
        block.mirror(state_id, mirror)
    }

    fn rotate(
        &self,
        block: &lodatium_data::Block,
        state_id: BlockStateId,
        rotation: Rotation,
    ) -> &'static lodatium_data::BlockState {
        block.rotate(state_id, rotation)
    }

    fn spawn_mobs_for_chunk_generation(
        &self,
        _cache: &mut dyn lodatium_world::generation::proto_chunk::GenerationCache,
        _biome: &'static lodatium_data::biome::Biome,
        _chunk_x: i32,
        _chunk_z: i32,
    ) {
    }
}

struct PlaceTemplateExecutor;

impl CommandExecutor for PlaceTemplateExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let template_name = context.get_argument::<String>("template")?.clone();

        let block_pos = BlockPosArgumentType::get_block_pos(context, "pos").unwrap_or_else(|_| {
            let p = context.source.position;
            BlockPos::new(p.x as i32, p.y as i32, p.z as i32)
        });
        let rotation = StringArgumentType::get(context, "rotation")
            .ok()
            .map_or(Ok(Rotation::None), parse_rotation)?;
        let mirror = StringArgumentType::get(context, "mirror")
            .ok()
            .map_or(Ok(Mirror::None), parse_mirror)?;
        let integrity = FloatArgumentType::get(context, "integrity").unwrap_or(1.0);
        let seed = IntegerArgumentType::get(context, "seed").unwrap_or(0);

        let template_name = template_name
            .strip_prefix("minecraft:")
            .unwrap_or(&template_name)
            .to_string();
        let Some(template) =
            lodatium_world::generation::structure::template::get_template(&template_name)
        else {
            return Err(
                TEMPLATE_NOT_FOUND.create_without_context(TextComponent::text(template_name))
            );
        };

        let mut placer = WorldBlockPlacer::new(context.world());
        if mirror == Mirror::None && integrity >= 1.0 {
            lodatium_world::generation::structure::template::place_template(
                &mut placer,
                &template,
                block_pos.0,
                (0, 0),
                rotation,
                false,
                false,
                &[],
                None,
            );
        } else {
            let bounds = rotated_bounds(template.size, rotation);
            let mut wrapped = TemplateOptionsPlacer::new(
                &mut placer,
                block_pos.0,
                mirror,
                bounds,
                integrity,
                seed,
            );
            lodatium_world::generation::structure::template::place_template(
                &mut wrapped,
                &template,
                block_pos.0,
                (0, 0),
                rotation,
                false,
                false,
                &[],
                None,
            );
        }

        placer.finalize();
        context
            .world()
            .queue_block_updates(&placer.changed_positions);
        context.world().flush_block_updates();

        context.source.send_feedback(
            lodatium_macros::translate_cross!(
                translation::java::COMMANDS_PLACE_TEMPLATE_SUCCESS,
                translation::bedrock::COMMANDS_PLACE_SUCCESS,
                TextComponent::text(template_name),
                TextComponent::text(block_pos.0.x.to_string()),
                TextComponent::text(block_pos.0.y.to_string()),
                TextComponent::text(block_pos.0.z.to_string())
            ),
            true,
        );

        Ok(1)
    }
}

struct PlaceJigsawExecutor;

impl CommandExecutor for PlaceJigsawExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let pool = context.get_argument::<Identifier>("pool")?.to_string();
        let target = context.get_argument::<Identifier>("target")?.to_string();
        let max_depth = *context.get_argument::<i32>("max_depth")?;

        let block_pos = BlockPosArgumentType::get_block_pos(context, "pos").unwrap_or_else(|_| {
            let p = context.source.position;
            BlockPos::new(p.x as i32, p.y as i32, p.z as i32)
        });

        let (_piece_count, placer) = {
            let seed = hash_block_pos(block_pos.0.x, block_pos.0.y, block_pos.0.z) as u64;
            let random = RandomGenerator::Legacy(LegacyRand::from_seed(seed));
            let world_gen = context.world().level.world_gen();
            let settings = world_gen.noise_settings();
            let mut structure_context = StructureGeneratorContext {
                seed: seed as i64,
                chunk_x: 0,
                chunk_z: 0,
                random,
                sea_level: settings.sea_level,
                min_y: (settings.shape.min_y as i32).max(world_gen.dimension().min_y),
                height: settings
                    .shape
                    .height
                    .min(world_gen.dimension().height as u16),
                height_sampler: None,
                structure_key: None,
            };

            let position = JigsawPlacement::add_pieces(
                &mut structure_context,
                &pool,
                Some(&target),
                max_depth,
                block_pos,
                false,
                false,
                &MaxDistance::new(128),
                DimensionPadding::ZERO,
                LiquidSettings::ApplyWaterlog,
                &PoolAliasLookup::default(),
            )
            .ok_or_else(|| {
                JIGSAW_FAILED.create_without_context(TextComponent::text(pool.clone()))
            })?;

            let collector = position
                .collector
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let piece_count = collector.pieces.len();

            let mut placer = WorldBlockPlacer::new(context.world());
            for piece in &collector.pieces {
                if let Some(jigsaw_piece) =
                    piece.as_any().downcast_ref::<PoolElementStructurePiece>()
                {
                    place_pool_element_templates(jigsaw_piece, &mut placer, None, false);
                }
            }

            (piece_count, placer)
        };

        placer.finalize();
        context
            .world()
            .queue_block_updates(&placer.changed_positions);
        context.world().flush_block_updates();

        context.source.send_feedback(
            lodatium_macros::translate_cross!(
                translation::java::COMMANDS_PLACE_JIGSAW_SUCCESS,
                translation::bedrock::COMMANDS_PLACE_SUCCESS,
                TextComponent::text(block_pos.0.x.to_string()),
                TextComponent::text(block_pos.0.y.to_string()),
                TextComponent::text(block_pos.0.z.to_string())
            ),
            true,
        );

        Ok(1)
    }
}

struct PlaceStructureExecutor;

#[allow(clippy::too_many_lines)]
impl CommandExecutor for PlaceStructureExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let structure_id = context.get_argument::<Identifier>("structure")?;
        let structure_name = structure_id.to_string();

        let key = StructureKeys::from_name(&structure_name).ok_or_else(|| {
            STRUCTURE_INVALID.create_without_context(TextComponent::text(structure_name.clone()))
        })?;

        let structure = Structure::get(&key);

        let block_pos = BlockPosArgumentType::get_block_pos(context, "pos").unwrap_or_else(|_| {
            let p = context.source.position;
            BlockPos::new(p.x as i32, p.y as i32, p.z as i32)
        });

        let seed = hash_block_pos(block_pos.0.x, block_pos.0.y, block_pos.0.z) as u64;

        let (_piece_count, placer) = {
            let world_gen = context.world().level.world_gen();
            let settings = world_gen.noise_settings();

            if structure.structure_type == StructureType::Jigsaw {
                let pool = structure.start_pool.ok_or_else(|| {
                    STRUCTURE_INVALID
                        .create_without_context(TextComponent::text(structure_name.clone()))
                })?;
                let size = structure.size.ok_or_else(|| {
                    STRUCTURE_INVALID
                        .create_without_context(TextComponent::text(structure_name.clone()))
                })?;

                let mut random = RandomGenerator::Legacy(LegacyRand::from_seed(seed));
                let pool_alias_lookup =
                    PoolAliasLookup::from_bindings(structure.pool_aliases, &mut random);

                let position = JigsawPlacement::add_pieces(
                    &mut StructureGeneratorContext {
                        seed: seed as i64,
                        chunk_x: block_pos.0.x >> 4,
                        chunk_z: block_pos.0.z >> 4,
                        random,
                        sea_level: settings.sea_level,
                        min_y: (settings.shape.min_y as i32).max(world_gen.dimension().min_y),
                        height: settings
                            .shape
                            .height
                            .min(world_gen.dimension().height as u16),
                        height_sampler: None,
                        structure_key: Some(key),
                    },
                    pool,
                    structure.start_jigsaw_name,
                    size,
                    block_pos,
                    structure.use_expansion_hack.unwrap_or(false),
                    structure.project_start_to_heightmap.is_some(),
                    &MaxDistance::new(structure.max_distance_from_center.unwrap_or(128)),
                    DimensionPadding::ZERO,
                    LiquidSettings::ApplyWaterlog,
                    &pool_alias_lookup,
                )
                .ok_or_else(|| {
                    JIGSAW_FAILED
                        .create_without_context(TextComponent::text(structure_name.clone()))
                })?;

                let collector = position
                    .collector
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let piece_count = collector.pieces.len();

                let mut placer = WorldBlockPlacer::new(context.world());
                for piece in &collector.pieces {
                    if let Some(jigsaw_piece) =
                        piece.as_any().downcast_ref::<PoolElementStructurePiece>()
                    {
                        place_pool_element_templates(jigsaw_piece, &mut placer, None, false);
                    }
                }

                (piece_count, placer)
            } else {
                let random = RandomGenerator::Legacy(LegacyRand::from_seed(seed));

                let position = lodatium_world::generation::structure::generate_structure_position(
                    &key,
                    structure,
                    StructureGeneratorContext {
                        seed: seed as i64,
                        chunk_x: block_pos.0.x >> 4,
                        chunk_z: block_pos.0.z >> 4,
                        random,
                        sea_level: settings.sea_level,
                        min_y: (settings.shape.min_y as i32).max(world_gen.dimension().min_y),
                        height: settings
                            .shape
                            .height
                            .min(world_gen.dimension().height as u16),
                        height_sampler: None,
                        structure_key: Some(key),
                    },
                )
                .ok_or_else(|| {
                    STRUCTURE_INVALID
                        .create_without_context(TextComponent::text(structure_name.clone()))
                })?;

                let mut collector = position
                    .collector
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let piece_count = collector.pieces.len();

                let mut placer = WorldBlockPlacer::new(context.world());

                for piece in &collector.pieces {
                    if let Some(jigsaw_piece) =
                        piece.as_any().downcast_ref::<PoolElementStructurePiece>()
                    {
                        place_pool_element_templates(jigsaw_piece, &mut placer, None, false);
                    }
                }

                let has_non_jigsaw = collector.pieces.iter().any(|p| {
                    p.as_any()
                        .downcast_ref::<PoolElementStructurePiece>()
                        .is_none()
                });

                if has_non_jigsaw {
                    let reg = CommandBlockRegistry;

                    let mut min_x = i32::MAX;
                    let mut min_z = i32::MAX;
                    let mut max_x = i32::MIN;
                    let mut max_z = i32::MIN;

                    for piece in &collector.pieces {
                        if piece
                            .as_any()
                            .downcast_ref::<PoolElementStructurePiece>()
                            .is_none()
                        {
                            let bb = piece.bounding_box();
                            min_x = min_x.min(bb.min.x);
                            min_z = min_z.min(bb.min.z);
                            max_x = max_x.max(bb.max.x);
                            max_z = max_z.max(bb.max.z);
                        }
                    }

                    let start_cx = min_x >> 4;
                    let end_cx = max_x >> 4;
                    let start_cz = min_z >> 4;
                    let end_cz = max_z >> 4;

                    for cx in start_cx..=end_cx {
                        for cz in start_cz..=end_cz {
                            let mut chunk = ProtoChunk::new(cx, cz, &world_gen);
                            let chunk_min_y = chunk.bottom_y() as i32;
                            let chunk_height = chunk.height() as i32;
                            let surface_y = ground_y(block_pos.0.y, chunk_min_y, chunk_height);

                            // Seed heightmaps and fill below-surface with stone so
                            // pieces that carve through solid terrain have material
                            let ground = surface_y as i16;
                            chunk.flat_surface_height_map = [ground; 256];
                            chunk.flat_ocean_floor_height_map = [ground; 256];
                            chunk.flat_motion_blocking_height_map = [ground; 256];
                            chunk.flat_motion_blocking_no_leaves_height_map = [ground; 256];

                            for x in 0..CHUNK_DIM {
                                for z in 0..CHUNK_DIM {
                                    for y in chunk_min_y..surface_y {
                                        chunk.set_block_state(x, y, z, Block::STONE.default_state);
                                    }
                                    chunk.set_block_state(
                                        x,
                                        surface_y,
                                        z,
                                        Block::GRASS_BLOCK.default_state,
                                    );
                                }
                            }

                            let chunk_box = BlockBox::new(
                                cx << 4,
                                chunk_min_y,
                                cz << 4,
                                (cx << 4) + CHUNK_DIM - 1,
                                chunk_min_y + chunk_height - 1,
                                (cz << 4) + CHUNK_DIM - 1,
                            );

                            let snapshot =
                                snapshot_blocks(&chunk, cx, cz, chunk_min_y, chunk_height);

                            let mut rng = RandomGenerator::Legacy(LegacyRand::from_seed(
                                chunk_population_seed(cx, cz, seed),
                            ));

                            for piece in &mut collector.pieces {
                                if piece
                                    .as_any()
                                    .downcast_ref::<PoolElementStructurePiece>()
                                    .is_some()
                                {
                                    continue;
                                }
                                if piece.bounding_box().intersects(&chunk_box) {
                                    piece.place(
                                        &mut chunk,
                                        &reg,
                                        &mut rng,
                                        seed as i64,
                                        &chunk_box,
                                    );
                                }
                            }

                            apply_delta(
                                &chunk,
                                &snapshot,
                                cx,
                                cz,
                                chunk_min_y,
                                chunk_height,
                                &mut placer,
                            );

                            for nbt in chunk.pending_block_entities.drain(..) {
                                placer.block_entity_nbts.push(nbt);
                            }
                            for nbt in chunk.take_pending_structure_entities() {
                                placer.structure_entity_nbts.push((nbt, true));
                            }
                            for (nbt, finalize) in chunk.take_pending_template_entities() {
                                placer.structure_entity_nbts.push((nbt, finalize));
                            }
                        }
                    }
                }

                (piece_count, placer)
            }
        };

        placer.finalize();
        context
            .world()
            .queue_block_updates(&placer.changed_positions);
        context.world().flush_block_updates();

        context.source.send_feedback(
            lodatium_macros::translate_cross!(
                translation::java::COMMANDS_PLACE_STRUCTURE_SUCCESS,
                translation::bedrock::COMMANDS_PLACE_SUCCESS,
                TextComponent::text(structure_name),
                TextComponent::text(block_pos.0.x.to_string()),
                TextComponent::text(block_pos.0.y.to_string()),
                TextComponent::text(block_pos.0.z.to_string())
            ),
            true,
        );

        Ok(1)
    }
}

struct PlaceFeatureExecutor;

impl CommandExecutor for PlaceFeatureExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let feature_id = context.get_argument::<Identifier>("feature")?;
        let feature_name = feature_id.to_string();

        let key = PlacedFeatureKey::from_name(&feature_name).ok_or_else(|| {
            FEATURE_INVALID.create_without_context(TextComponent::text(feature_name.clone()))
        })?;

        let block_pos = BlockPosArgumentType::get_block_pos(context, "pos").unwrap_or_else(|_| {
            let p = context.source.position;
            BlockPos::new(p.x as i32, p.y as i32, p.z as i32)
        });

        let world_gen = context.world().level.world_gen();
        let cx = block_pos.0.x >> 4;
        let cz = block_pos.0.z >> 4;
        let mut chunk = ProtoChunk::new(cx, cz, &world_gen);
        let generation_bottom_y = chunk.generation_bottom_y();
        let generation_height = chunk.generation_height();
        let chunk_min_y = chunk.bottom_y() as i32;
        let chunk_height = chunk.height() as i32;
        let surface_y = ground_y(block_pos.0.y, chunk_min_y, chunk_height);

        let ground = surface_y as i16;
        chunk.flat_surface_height_map = [ground; 256];
        chunk.flat_ocean_floor_height_map = [ground; 256];
        chunk.flat_motion_blocking_height_map = [ground; 256];
        chunk.flat_motion_blocking_no_leaves_height_map = [ground; 256];

        // Feature generation runs against a synthetic solid terrain, not the
        // live chunk. Features that depend on existing air, caves, or fluids
        // may therefore differ from normal world generation.
        for x in 0..CHUNK_DIM {
            for z in 0..CHUNK_DIM {
                for y in chunk_min_y..surface_y {
                    chunk.set_block_state(x, y, z, Block::STONE.default_state);
                }
                chunk.set_block_state(x, surface_y, z, Block::GRASS_BLOCK.default_state);
            }
        }

        let snapshot = snapshot_blocks(&chunk, cx, cz, chunk_min_y, chunk_height);

        let reg = CommandBlockRegistry;
        let seed = hash_block_pos(block_pos.0.x, block_pos.0.y, block_pos.0.z) as u64;
        let mut random = RandomGenerator::Legacy(LegacyRand::from_seed(seed));

        with_placed_configured_feature(key, |configured| {
            configured.generate(
                &mut chunk,
                &reg,
                generation_bottom_y,
                generation_height,
                key,
                &mut random,
                block_pos,
            );
        })
        .ok_or_else(|| {
            FEATURE_INVALID.create_without_context(TextComponent::text(feature_name.clone()))
        })?;

        let mut placer = WorldBlockPlacer::new(context.world());
        apply_delta(
            &chunk,
            &snapshot,
            cx,
            cz,
            chunk_min_y,
            chunk_height,
            &mut placer,
        );

        for nbt in chunk.pending_block_entities.drain(..) {
            placer.block_entity_nbts.push(nbt);
        }

        placer.finalize();
        for tick in chunk.block_ticks {
            context
                .world()
                .schedule_block_tick(tick.value, tick.position, 0, tick.priority);
        }
        context
            .world()
            .queue_block_updates(&placer.changed_positions);
        context.world().flush_block_updates();

        context.source.send_feedback(
            lodatium_macros::translate_cross!(
                translation::java::COMMANDS_PLACE_FEATURE_SUCCESS,
                translation::bedrock::COMMANDS_PLACE_SUCCESS,
                TextComponent::text(feature_name),
                TextComponent::text(block_pos.0.x.to_string()),
                TextComponent::text(block_pos.0.y.to_string()),
                TextComponent::text(block_pos.0.z.to_string())
            ),
            true,
        );

        Ok(1)
    }
}

fn snapshot_blocks(
    chunk: &ProtoChunk,
    cx: i32,
    cz: i32,
    min_y: i32,
    height: i32,
) -> Vec<BlockStateId> {
    let mut snap = Vec::with_capacity((CHUNK_DIM * height * CHUNK_DIM) as usize);
    for x in 0..CHUNK_DIM {
        for y in min_y..min_y + height {
            for z in 0..CHUNK_DIM {
                snap.push(chunk.get_block_state(&Vector3::new((cx << 4) + x, y, (cz << 4) + z)));
            }
        }
    }
    snap
}

fn apply_delta(
    chunk: &ProtoChunk,
    snapshot: &[BlockStateId],
    cx: i32,
    cz: i32,
    min_y: i32,
    height: i32,
    placer: &mut WorldBlockPlacer<'_>,
) {
    // The synthetic chunk is seeded with terrain so structure pieces can carve
    // against it. Applying the delta therefore intentionally propagates air
    // changes too, which can replace real terrain where a piece carved that
    // synthetic stone.
    let mut idx = 0usize;
    for x in 0..CHUNK_DIM {
        for y in min_y..min_y + height {
            for z in 0..CHUNK_DIM {
                let pos = Vector3::new((cx << 4) + x, y, (cz << 4) + z);
                let new_id = chunk.get_block_state(&pos);
                if new_id != snapshot[idx] {
                    placer.set_block_state(&pos, new_id.to_state());
                }
                idx += 1;
            }
        }
    }
}

fn template_subcommand() -> crate::command::argument_builder::LiteralArgumentBuilder {
    literal("template").then(
        argument("template", TemplateNameArgumentType)
            .executes(PlaceTemplateExecutor)
            .then(
                argument("pos", BlockPosArgumentType)
                    .executes(PlaceTemplateExecutor)
                    .then(
                        argument("rotation", StringArgumentType::SingleWord)
                            .suggests(StaticWordSuggestions(&[
                                "none",
                                "clockwise_90",
                                "180",
                                "counterclockwise_90",
                            ]))
                            .executes(PlaceTemplateExecutor)
                            .then(
                                argument("mirror", StringArgumentType::SingleWord)
                                    .suggests(StaticWordSuggestions(&[
                                        "none",
                                        "left_right",
                                        "front_back",
                                    ]))
                                    .executes(PlaceTemplateExecutor)
                                    .then(
                                        argument("integrity", FloatArgumentType::new(0.0, 1.0))
                                            .executes(PlaceTemplateExecutor)
                                            .then(
                                                argument("seed", IntegerArgumentType::any())
                                                    .executes(PlaceTemplateExecutor)
                                                    .then(
                                                        literal("strict")
                                                            .executes(PlaceTemplateExecutor),
                                                    ),
                                            ),
                                    ),
                            ),
                    ),
            ),
    )
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("place", DESCRIPTION)
            .requires(PERMISSION)
            .then(template_subcommand())
            .then(
                literal("jigsaw").then(
                    argument(
                        "pool",
                        RegistryIdArgumentType::with_names(
                            JavaClientArgumentType::ResourceKey {
                                identifier: Identifier::vanilla_static("worldgen/template_pool"),
                            },
                            || {
                                lodatium_world::generation::structure::template::all_pool_names()
                                    .iter()
                                    .map(|name| format!("minecraft:{name}"))
                                    .collect()
                            },
                            &["minecraft:village/plains/houses"],
                        ),
                    )
                    .then(
                        argument("target", IdentifierArgumentType).then(
                            argument("max_depth", IntegerArgumentType::new(1, 20))
                                .executes(PlaceJigsawExecutor)
                                .then(
                                    argument("pos", BlockPosArgumentType)
                                        .executes(PlaceJigsawExecutor),
                                ),
                        ),
                    ),
                ),
            )
            .then(
                literal("structure").then(
                    argument("structure", RegistryIdArgumentType::structure())
                        .executes(PlaceStructureExecutor)
                        .then(
                            argument("pos", BlockPosArgumentType).executes(PlaceStructureExecutor),
                        ),
                ),
            )
            .then(
                literal("feature").then(
                    argument("feature", RegistryIdArgumentType::placed_feature())
                        .executes(PlaceFeatureExecutor)
                        .then(argument("pos", BlockPosArgumentType).executes(PlaceFeatureExecutor)),
                ),
            ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RecordingPlacer {
        placed: Vec<(Vector3<i32>, BlockStateId)>,
        entities: Vec<lodatium_nbt::compound::NbtCompound>,
    }

    impl BlockPlacer for RecordingPlacer {
        fn get_block_state(&self, _pos: &Vector3<i32>) -> BlockStateId {
            Block::AIR.default_state.id
        }

        fn set_block_state(&mut self, pos: &Vector3<i32>, state: &lodatium_data::BlockState) {
            self.placed.push((*pos, state.id));
        }

        fn add_block_entity(&mut self, nbt: lodatium_nbt::compound::NbtCompound) {
            self.entities.push(nbt);
        }

        fn get_height(
            &self,
            _heightmap: lodatium_util::HeightMap,
            _x: i32,
            _z: i32,
        ) -> Option<i32> {
            None
        }
    }

    #[test]
    fn parse_rotation_and_mirror_validate_inputs() {
        assert_eq!(parse_rotation("none").ok(), Some(Rotation::None));
        assert_eq!(
            parse_rotation("clockwise_90").ok(),
            Some(Rotation::Clockwise90)
        );
        assert_eq!(parse_rotation("180").ok(), Some(Rotation::Rotate180));
        assert_eq!(
            parse_rotation("counterclockwise_90").ok(),
            Some(Rotation::CounterClockwise90)
        );
        assert!(parse_rotation("invalid").is_err());

        assert_eq!(parse_mirror("none").ok(), Some(Mirror::None));
        assert_eq!(parse_mirror("left_right").ok(), Some(Mirror::LeftRight));
        assert_eq!(parse_mirror("front_back").ok(), Some(Mirror::FrontBack));
        assert!(parse_mirror("invalid").is_err());
    }

    #[test]
    fn template_options_placer_applies_mirror_and_integrity() {
        let origin = Vector3::new(10, 64, 20);
        let bounds = Vector3::new(4, 2, 3);

        let mut zero_inner = RecordingPlacer {
            placed: Vec::new(),
            entities: Vec::new(),
        };
        let mut zero =
            TemplateOptionsPlacer::new(&mut zero_inner, origin, Mirror::None, bounds, 0.0, 42);
        zero.set_block_state(&Vector3::new(10, 64, 20), Block::STONE.default_state);
        zero.add_block_entity(lodatium_nbt::compound::NbtCompound::new());
        assert!(zero_inner.placed.is_empty());
        assert!(zero_inner.entities.is_empty());

        let mut full_inner = RecordingPlacer {
            placed: Vec::new(),
            entities: Vec::new(),
        };
        let mut full =
            TemplateOptionsPlacer::new(&mut full_inner, origin, Mirror::FrontBack, bounds, 1.0, 42);
        full.set_block_state(&Vector3::new(10, 64, 20), Block::STONE.default_state);
        full.add_block_entity(lodatium_nbt::compound::NbtCompound::new());
        assert_eq!(full_inner.placed.len(), 1);
        assert_eq!(full_inner.placed[0].0, Vector3::new(13, 64, 20));
        assert_eq!(full_inner.entities[0].get_int("x"), Some(13));
    }
}
