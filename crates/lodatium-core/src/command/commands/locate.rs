use std::borrow::Cow;

use lodatium_data::structures::{StructureKeys, StructurePlacementType, StructureSet};
use lodatium_data::tag::RegistryKey;
use lodatium_data::translation;
use lodatium_util::PermissionLvl;
use lodatium_util::math::position::BlockPos;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::click::ClickEvent;
use lodatium_util::text::hover::HoverEvent;
use lodatium_util::text::{TextComponent, color::NamedColor};
use lodatium_world::generation::generator::biome_finder::find_closest_biome_id_3d;
use lodatium_world::generation::generator::structure_finder::{
    StructureSearch, find_nearest_custom_structure_start, find_nearest_structure,
    find_nearest_structure_start, structure_set_containing,
};
use rustc_hash::FxHashSet;

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::resource_key::BIOME_REGISTRY;
use crate::command::argument_types::resource_or_tag::{
    POI_REGISTRY, ResourceOrTag, ResourceOrTagArgument, ResourceOrTagKeyArgument,
    STRUCTURE_REGISTRY,
};
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::{CommandErrorType, LiteralCommandErrorType};
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

const DESCRIPTION: &str = "Locates the closest structure, biome, or point of interest.";

const PERMISSION: &str = "minecraft:command.locate";

const ARG_STRUCTURE: &str = "structure";
const ARG_BIOME: &str = "biome";
const ARG_POI: &str = "poi";

/// The maximum structure search radius in chunk regions, matching vanilla's
/// `findNearestMapStructure` call in `LocateCommand`.
pub const STRUCTURE_SEARCH_RADIUS: i32 = 100;

/// Biome search parameters from vanilla's `LocateCommand`: a 6400 block
/// radius probed every 32 blocks horizontally and every 64 blocks vertically.
pub const BIOME_SEARCH_RADIUS: i32 = 6400;
pub const BIOME_SEARCH_HORIZONTAL_STEP: i32 = 32;
pub const BIOME_SEARCH_VERTICAL_STEP: i32 = 64;

/// The POI search radius in blocks, matching vanilla's `LocateCommand`.
const POI_SEARCH_RADIUS: i32 = 256;

static STRUCTURE_INVALID_ERROR_TYPE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_LOCATE_STRUCTURE_INVALID,
    translation::java::COMMANDS_LOCATE_STRUCTURE_INVALID,
);

static STRUCTURE_NOT_FOUND_ERROR_TYPE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_LOCATE_STRUCTURE_NOT_FOUND,
    translation::bedrock::COMMANDS_LOCATE_STRUCTURE_FAIL_NOSTRUCTUREFOUND,
);

// The stronghold rings are computed in the background and a command can't wait for them.
static STRUCTURE_PENDING_ERROR_TYPE: LiteralCommandErrorType = LiteralCommandErrorType::new(
    "Stronghold positions are still being calculated, try again shortly",
);

static BIOME_NOT_FOUND_ERROR_TYPE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_LOCATE_BIOME_NOT_FOUND,
    translation::bedrock::COMMANDS_LOCATE_BIOME_FAIL,
);

static POI_NOT_FOUND_ERROR_TYPE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::COMMANDS_LOCATE_POI_NOT_FOUND,
    translation::java::COMMANDS_LOCATE_POI_NOT_FOUND,
);

/// Builds the clickable green `[x, ~, z]` (or `[x, y, z]` when `absolute_y`)
/// coordinates component used by vanilla's locate feedback.
fn coordinates_text(pos: &BlockPos, absolute_y: bool) -> TextComponent {
    let x = pos.0.x;
    let z = pos.0.z;
    let y = if absolute_y {
        pos.0.y.to_string()
    } else {
        "~".to_string()
    };

    let coordinates = TextComponent::translate_cross(
        translation::java::CHAT_COORDINATES,
        translation::java::CHAT_COORDINATES,
        [
            TextComponent::text(x.to_string()),
            TextComponent::text(y.clone()),
            TextComponent::text(z.to_string()),
        ],
    );

    TextComponent::translate_cross(
        translation::java::CHAT_SQUARE_BRACKETS,
        translation::java::CHAT_SQUARE_BRACKETS,
        [coordinates],
    )
    .color_named(NamedColor::Green)
    .click_event(ClickEvent::SuggestCommand {
        command: Cow::from(format!("/tp @s {x} {y} {z}")),
    })
    .hover_event(HoverEvent::show_text(TextComponent::translate_cross(
        translation::java::CHAT_COORDINATES_TOOLTIP,
        translation::java::CHAT_COORDINATES_TOOLTIP,
        [],
    )))
}

/// The first argument of the success messages: the searched id, with the
/// concretely found entry appended for tag searches, like vanilla's
/// `LocateCommand.showLocateResult`.
fn result_name(searched: &ResourceOrTag, found: &str) -> String {
    match searched {
        ResourceOrTag::Resource(_) => searched.printable(),
        ResourceOrTag::Tag(_) => format!("{} ({found})", searched.printable()),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct WantedStructures {
    vanilla: Vec<StructureKeys>,
    custom: Vec<String>,
}

/// The structures a `/locate structure` argument names: one for a plain id,
/// every member for a `#tag`. Vanilla's `LocateCommand.getHolders` resolves
/// both against the `worldgen/structure` registry the same way.
/// `None` means the id or tag is unknown; a known empty tag is still valid.
fn wanted_structures(searched: &ResourceOrTag) -> Option<WantedStructures> {
    match searched {
        ResourceOrTag::Resource(id) => {
            if id.is_vanilla()
                && let Some(key) = StructureKeys::from_name(id.path())
            {
                return Some(WantedStructures {
                    vanilla: vec![key],
                    custom: Vec::new(),
                });
            }
            let full_id = id.to_string();
            if lodatium_world::generation::datapack_worldgen::datapack_worldgen()
                .compiled_structures
                .contains_key(&full_id)
            {
                return Some(WantedStructures {
                    vanilla: Vec::new(),
                    custom: vec![full_id],
                });
            }
            None
        }
        ResourceOrTag::Tag(id) => lodatium_data::tag_runtime::get_tag_values_resolved(
            RegistryKey::WorldgenStructure,
            &id.to_string(),
        )
        .map(|names| {
            let snap = lodatium_world::generation::datapack_worldgen::datapack_worldgen();
            let mut vanilla = Vec::new();
            let mut custom = Vec::new();
            for name in names {
                let clean = name.strip_prefix("minecraft:").unwrap_or(&name);
                if (!name.contains(':') || name.starts_with("minecraft:"))
                    && let Some(key) = StructureKeys::from_name(clean)
                {
                    vanilla.push(key);
                } else {
                    let norm = if name.contains(':') {
                        name
                    } else {
                        format!("minecraft:{name}")
                    };
                    if snap.compiled_structures.contains_key(&norm) {
                        custom.push(norm);
                    }
                }
            }
            WantedStructures { vanilla, custom }
        }),
    }
}

/// Unfloored horizontal distance, for picking the nearest of several hits
/// without two candidates collapsing onto the same integer.
fn horizontal_distance_exact(origin: &BlockPos, target: &BlockPos) -> f64 {
    let dx = f64::from(target.0.x - origin.0.x);
    let dz = f64::from(target.0.z - origin.0.z);
    dx.hypot(dz)
}

/// Vanilla reports the horizontal block distance for structures and POIs.
fn horizontal_distance(origin: &BlockPos, target: &BlockPos) -> i32 {
    horizontal_distance_exact(origin, target).floor().max(0.0) as i32
}

/// ... and the full 3D block distance for biomes.
fn absolute_distance(origin: &BlockPos, target: &BlockPos) -> i32 {
    let dx = f64::from(target.0.x - origin.0.x);
    let dy = f64::from(target.0.y - origin.0.y);
    let dz = f64::from(target.0.z - origin.0.z);
    (dx * dx + dy * dy + dz * dz).sqrt().floor().max(0.0) as i32
}

fn send_success(
    context: &CommandContext<'_>,
    java_key: &'static str,
    bedrock_key: &'static str,
    name: String,
    target: &BlockPos,
    absolute_y: bool,
    distance: i32,
) {
    context.source.send_feedback(
        TextComponent::translate_cross(
            java_key,
            bedrock_key,
            [
                TextComponent::text(name),
                coordinates_text(target, absolute_y),
                TextComponent::text(distance.to_string()),
            ],
        ),
        false,
    );
}

struct LocateStructureExecutor;

impl CommandExecutor for LocateStructureExecutor {
    #[allow(clippy::too_many_lines)]
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let searched = context.get_argument::<ResourceOrTag>(ARG_STRUCTURE)?;

        let Some(wanted) = wanted_structures(searched) else {
            return Err(STRUCTURE_INVALID_ERROR_TYPE
                .create_without_context(TextComponent::text(searched.printable())));
        };

        // A structure is located through the placement of the set that holds
        // it, but only that structure counts as a hit: `minecraft:fortress`
        // must not report a bastion just because both share
        // `minecraft:nether_complexes`. Mirrors the `placementScans` map in
        // vanilla's `ChunkGenerator.findNearestMapStructure`.
        let world = context.source.world();
        let world_gen = world.level.world_gen.load_full();

        let mut scans: Vec<(usize, Vec<StructureKeys>)> = Vec::new();
        for key in wanted.vanilla {
            let Some(set_index) = structure_set_containing(key) else {
                continue;
            };
            if !world_gen.can_locate_structure(set_index, key) {
                continue;
            }
            if let Some((_, keys)) = scans.iter_mut().find(|(index, _)| *index == set_index) {
                keys.push(key);
            } else {
                scans.push((set_index, vec![key]));
            }
        }

        let origin = BlockPos::floored_v(context.source.position);

        let mut found: Option<(BlockPos, String)> = None;
        for (set_index, keys) in scans {
            let set = &StructureSet::ALL[set_index];
            let nearest = match &set.placement.placement_type {
                StructurePlacementType::ConcentricRings(_) => {
                    match find_nearest_structure(
                        origin,
                        &[&set.placement],
                        STRUCTURE_SEARCH_RADIUS,
                        &world_gen,
                    ) {
                        StructureSearch::Found(pos) => Some((pos, keys[0])),
                        StructureSearch::Pending => {
                            return Err(STRUCTURE_PENDING_ERROR_TYPE.create_without_context());
                        }
                        StructureSearch::NotFound => None,
                    }
                }
                // Everything else is spread over a grid whose candidate chunks
                // are only *possible* sites: the biome at a candidate can still
                // reject every structure in the set. Resolving the start makes
                // sure the reported position actually holds one, and says which.
                StructurePlacementType::RandomSpread(_) => find_nearest_structure_start(
                    origin,
                    set,
                    &keys,
                    STRUCTURE_SEARCH_RADIUS,
                    &world_gen,
                ),
            };

            if let Some((pos, key)) = nearest
                && found.as_ref().is_none_or(|(best, _)| {
                    horizontal_distance_exact(&origin, &pos)
                        < horizontal_distance_exact(&origin, best)
                })
            {
                found = Some((pos, format!("minecraft:{}", key.to_name())));
            }
        }

        if !wanted.custom.is_empty()
            && let Some((pos, custom_id)) = find_nearest_custom_structure_start(
                origin,
                &wanted.custom,
                STRUCTURE_SEARCH_RADIUS,
                &world_gen,
            )
            && found.as_ref().is_none_or(|(best, _)| {
                horizontal_distance_exact(&origin, &pos) < horizontal_distance_exact(&origin, best)
            })
        {
            found = Some((pos, custom_id));
        }

        let Some((target, found_id)) = found else {
            return Err(STRUCTURE_NOT_FOUND_ERROR_TYPE
                .create_without_context(TextComponent::text(searched.printable())));
        };

        let distance = horizontal_distance(&origin, &target);
        send_success(
            context,
            translation::java::COMMANDS_LOCATE_STRUCTURE_SUCCESS,
            translation::bedrock::COMMANDS_LOCATE_STRUCTURE_SUCCESS,
            result_name(searched, &found_id),
            &target,
            false,
            distance,
        );

        Ok(distance)
    }
}

struct LocateBiomeExecutor;

impl CommandExecutor for LocateBiomeExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let searched = context.get_argument::<ResourceOrTag>(ARG_BIOME)?.clone();

        let targets: FxHashSet<u8> = match &searched {
            ResourceOrTag::Resource(id) => {
                lodatium_world::biome::datapack::resolve_biome_id(&id.to_string())
                    .into_iter()
                    .collect()
            }
            ResourceOrTag::Tag(id) => {
                let tag_key = id.to_string();
                let mut ids: FxHashSet<u8> = lodatium_data::tag_runtime::get_tag_ids_resolved(
                    RegistryKey::WorldgenBiome,
                    &tag_key,
                )
                .into_iter()
                .flatten()
                .filter_map(|raw_id| u8::try_from(raw_id).ok())
                .collect();
                if let Some(names) = lodatium_data::tag_runtime::get_tag_values_resolved(
                    RegistryKey::WorldgenBiome,
                    &tag_key,
                ) {
                    for name in &names {
                        if let Some(raw_id) =
                            lodatium_world::biome::datapack::resolve_biome_id(name)
                        {
                            ids.insert(raw_id);
                        }
                    }
                }
                ids
            }
        };

        let not_found = || {
            BIOME_NOT_FOUND_ERROR_TYPE
                .create_without_context(TextComponent::text(searched.printable()))
        };
        if targets.is_empty() {
            return Err(not_found());
        }

        let origin = BlockPos::floored_v(context.source.position);
        let world = context.source.world().clone();
        let world_gen = world.level.world_gen.load_full();

        let found = find_closest_biome_id_3d(
            &world_gen,
            origin,
            &targets,
            BIOME_SEARCH_RADIUS,
            BIOME_SEARCH_HORIZONTAL_STEP,
            BIOME_SEARCH_VERTICAL_STEP,
        );

        let Some((target, biome_id)) = found else {
            return Err(not_found());
        };

        let biome_name = lodatium_world::biome::datapack::resolve_biome_name(biome_id);
        let distance = absolute_distance(&origin, &target);
        send_success(
            context,
            translation::java::COMMANDS_LOCATE_BIOME_SUCCESS,
            translation::bedrock::COMMANDS_LOCATE_BIOME_SUCCESS,
            result_name(&searched, &biome_name),
            &target,
            true,
            distance,
        );

        Ok(distance)
    }
}

struct LocatePoiExecutor;

impl CommandExecutor for LocatePoiExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let searched = context.get_argument::<ResourceOrTag>(ARG_POI)?;

        // POI entries store namespaced type ids, tag data uses bare
        // vanilla names; normalize everything to `namespace:path`.
        let targets: FxHashSet<String> = match searched {
            ResourceOrTag::Resource(id) => std::iter::once(id.to_string()).collect(),
            ResourceOrTag::Tag(id) => lodatium_data::tag_runtime::get_tag_values_resolved(
                RegistryKey::PointOfInterestType,
                &id.to_string(),
            )
            .into_iter()
            .flatten()
            .map(|name| {
                if name.contains(':') {
                    name
                } else {
                    format!("minecraft:{name}")
                }
            })
            .collect(),
        };

        let origin = BlockPos::floored_v(context.source.position);
        let world = context.source.world().clone();

        let found = {
            let mut poi_storage = world
                .portal_poi
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            poi_storage.find_closest_matching(origin, POI_SEARCH_RADIUS, |poi_type| {
                targets.contains(poi_type)
            })
        };

        let Some((target, poi_type)) = found else {
            return Err(POI_NOT_FOUND_ERROR_TYPE
                .create_without_context(TextComponent::text(searched.printable())));
        };

        let distance = horizontal_distance(&origin, &target);
        send_success(
            context,
            translation::java::COMMANDS_LOCATE_POI_SUCCESS,
            translation::java::COMMANDS_LOCATE_POI_SUCCESS,
            result_name(searched, &poi_type),
            &target,
            false,
            distance,
        );

        Ok(distance)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("locate", DESCRIPTION)
            .requires(PERMISSION)
            .then(
                literal("structure").then(
                    argument(
                        ARG_STRUCTURE,
                        ResourceOrTagKeyArgument(STRUCTURE_REGISTRY.clone()),
                    )
                    .executes(LocateStructureExecutor),
                ),
            )
            .then(
                literal("biome").then(
                    argument(ARG_BIOME, ResourceOrTagArgument(BIOME_REGISTRY.clone()))
                        .executes(LocateBiomeExecutor),
                ),
            )
            .then(
                literal("poi").then(
                    argument(ARG_POI, ResourceOrTagArgument(POI_REGISTRY.clone()))
                        .executes(LocatePoiExecutor),
                ),
            ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use lodatium_util::identifier::Identifier;

    fn resource(path: &'static str) -> ResourceOrTag {
        ResourceOrTag::Resource(Identifier::vanilla_static(path))
    }

    /// The reported bug: both nether structures share `nether_complexes`, so
    /// resolving by set made `/locate structure minecraft:fortress` either
    /// fail or report a bastion.
    #[test]
    fn nether_structures_resolve_separately_within_one_set() {
        assert_eq!(
            wanted_structures(&resource("fortress")),
            Some(WantedStructures {
                vanilla: vec![StructureKeys::Fortress],
                custom: Vec::new(),
            })
        );
        assert_eq!(
            wanted_structures(&resource("bastion_remnant")),
            Some(WantedStructures {
                vanilla: vec![StructureKeys::BastionRemnant],
                custom: Vec::new(),
            })
        );

        let fortress_set = structure_set_containing(StructureKeys::Fortress).unwrap();
        let bastion_set = structure_set_containing(StructureKeys::BastionRemnant).unwrap();
        assert_eq!(fortress_set, bastion_set);
        assert_eq!(StructureSet::NAMES[fortress_set], "nether_complexes");
    }

    /// Set names are not structure ids and must no longer be accepted.
    #[test]
    fn structure_set_names_are_not_locatable() {
        assert!(wanted_structures(&resource("nether_complexes")).is_none());
        assert!(wanted_structures(&resource("villages")).is_none());
    }

    #[test]
    fn tags_expand_to_their_members() {
        let village = ResourceOrTag::Tag(Identifier::vanilla_static("village"));
        let members = wanted_structures(&village).unwrap();
        assert_eq!(members.vanilla.len(), 5);
        assert!(members.vanilla.contains(&StructureKeys::VillagePlains));
        assert!(members.vanilla.contains(&StructureKeys::VillageTaiga));
    }

    /// Every structure the command can name must belong to a set, or it has no
    /// placement to search and would silently never be found.
    #[test]
    fn every_structure_belongs_to_a_set() {
        for name in StructureKeys::all_names() {
            let key = StructureKeys::from_name(name).expect("known structure name");
            assert!(
                structure_set_containing(key).is_some(),
                "{name} is in no structure set"
            );
        }
    }
}
