//! Block renames for structure templates older than the world fixer chain.
//!
//! Datapacks still ship `.nbt` templates saved years ago, so this covers vanilla's
//! `LegacyBlockRenameFix` and `CauldronRenameFix` entries since the 1.13 flattening.

use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};

use crate::ensure_namespaced;

/// Version vanilla's `StructureTemplateManager` assumes for a template without `DataVersion`.
const DEFAULT_TEMPLATE_DATA_VERSION: i32 = 500;

const CAULDRON_RENAME_VERSION: i32 = 2679;

/// `(data version, old name, new name)` groups in ascending version order, as in `DataFixers`.
const BLOCK_RENAMES: &[(i32, &[(&str, &str)])] = &[
    (
        1474,
        &[("minecraft:purple_shulker_box", "minecraft:shulker_box")],
    ),
    (
        1475,
        &[
            ("minecraft:flowing_water", "minecraft:water"),
            ("minecraft:flowing_lava", "minecraft:lava"),
        ],
    ),
    (
        1480,
        &[
            ("minecraft:blue_coral", "minecraft:tube_coral_block"),
            ("minecraft:pink_coral", "minecraft:brain_coral_block"),
            ("minecraft:purple_coral", "minecraft:bubble_coral_block"),
            ("minecraft:red_coral", "minecraft:fire_coral_block"),
            ("minecraft:yellow_coral", "minecraft:horn_coral_block"),
            ("minecraft:blue_coral_plant", "minecraft:tube_coral"),
            ("minecraft:pink_coral_plant", "minecraft:brain_coral"),
            ("minecraft:purple_coral_plant", "minecraft:bubble_coral"),
            ("minecraft:red_coral_plant", "minecraft:fire_coral"),
            ("minecraft:yellow_coral_plant", "minecraft:horn_coral"),
            ("minecraft:blue_coral_fan", "minecraft:tube_coral_fan"),
            ("minecraft:pink_coral_fan", "minecraft:brain_coral_fan"),
            ("minecraft:purple_coral_fan", "minecraft:bubble_coral_fan"),
            ("minecraft:red_coral_fan", "minecraft:fire_coral_fan"),
            ("minecraft:yellow_coral_fan", "minecraft:horn_coral_fan"),
            ("minecraft:blue_dead_coral", "minecraft:dead_tube_coral"),
            ("minecraft:pink_dead_coral", "minecraft:dead_brain_coral"),
            ("minecraft:purple_dead_coral", "minecraft:dead_bubble_coral"),
            ("minecraft:red_dead_coral", "minecraft:dead_fire_coral"),
            ("minecraft:yellow_dead_coral", "minecraft:dead_horn_coral"),
        ],
    ),
    (
        1484,
        &[
            ("minecraft:sea_grass", "minecraft:seagrass"),
            ("minecraft:tall_sea_grass", "minecraft:tall_seagrass"),
        ],
    ),
    (
        1487,
        &[
            (
                "minecraft:prismarine_bricks_slab",
                "minecraft:prismarine_brick_slab",
            ),
            (
                "minecraft:prismarine_bricks_stairs",
                "minecraft:prismarine_brick_stairs",
            ),
        ],
    ),
    (
        1488,
        &[
            ("minecraft:kelp_top", "minecraft:kelp"),
            ("minecraft:kelp", "minecraft:kelp_plant"),
        ],
    ),
    (1490, &[("minecraft:melon_block", "minecraft:melon")]),
    (
        1510,
        &[
            ("minecraft:portal", "minecraft:nether_portal"),
            ("minecraft:oak_bark", "minecraft:oak_wood"),
            ("minecraft:spruce_bark", "minecraft:spruce_wood"),
            ("minecraft:birch_bark", "minecraft:birch_wood"),
            ("minecraft:jungle_bark", "minecraft:jungle_wood"),
            ("minecraft:acacia_bark", "minecraft:acacia_wood"),
            ("minecraft:dark_oak_bark", "minecraft:dark_oak_wood"),
            ("minecraft:stripped_oak_bark", "minecraft:stripped_oak_wood"),
            (
                "minecraft:stripped_spruce_bark",
                "minecraft:stripped_spruce_wood",
            ),
            (
                "minecraft:stripped_birch_bark",
                "minecraft:stripped_birch_wood",
            ),
            (
                "minecraft:stripped_jungle_bark",
                "minecraft:stripped_jungle_wood",
            ),
            (
                "minecraft:stripped_acacia_bark",
                "minecraft:stripped_acacia_wood",
            ),
            (
                "minecraft:stripped_dark_oak_bark",
                "minecraft:stripped_dark_oak_wood",
            ),
            ("minecraft:mob_spawner", "minecraft:spawner"),
        ],
    ),
    (
        1515,
        &[
            ("minecraft:tube_coral_fan", "minecraft:tube_coral_wall_fan"),
            (
                "minecraft:brain_coral_fan",
                "minecraft:brain_coral_wall_fan",
            ),
            (
                "minecraft:bubble_coral_fan",
                "minecraft:bubble_coral_wall_fan",
            ),
            ("minecraft:fire_coral_fan", "minecraft:fire_coral_wall_fan"),
            ("minecraft:horn_coral_fan", "minecraft:horn_coral_wall_fan"),
        ],
    ),
    (
        1802,
        &[
            ("minecraft:stone_slab", "minecraft:smooth_stone_slab"),
            ("minecraft:sign", "minecraft:oak_sign"),
            ("minecraft:wall_sign", "minecraft:oak_wall_sign"),
        ],
    ),
    (2209, &[("minecraft:bee_hive", "minecraft:beehive")]),
    (
        2508,
        &[
            ("minecraft:warped_fungi", "minecraft:warped_fungus"),
            ("minecraft:crimson_fungi", "minecraft:crimson_fungus"),
        ],
    ),
    (
        2528,
        &[
            ("minecraft:soul_fire_torch", "minecraft:soul_torch"),
            (
                "minecraft:soul_fire_wall_torch",
                "minecraft:soul_wall_torch",
            ),
            ("minecraft:soul_fire_lantern", "minecraft:soul_lantern"),
        ],
    ),
    (2680, &[("minecraft:grass_path", "minecraft:dirt_path")]),
    (
        2690,
        &[
            (
                "minecraft:weathered_copper_block",
                "minecraft:oxidized_copper_block",
            ),
            (
                "minecraft:semi_weathered_copper_block",
                "minecraft:weathered_copper_block",
            ),
            (
                "minecraft:lightly_weathered_copper_block",
                "minecraft:exposed_copper_block",
            ),
            (
                "minecraft:weathered_cut_copper",
                "minecraft:oxidized_cut_copper",
            ),
            (
                "minecraft:semi_weathered_cut_copper",
                "minecraft:weathered_cut_copper",
            ),
            (
                "minecraft:lightly_weathered_cut_copper",
                "minecraft:exposed_cut_copper",
            ),
            (
                "minecraft:weathered_cut_copper_stairs",
                "minecraft:oxidized_cut_copper_stairs",
            ),
            (
                "minecraft:semi_weathered_cut_copper_stairs",
                "minecraft:weathered_cut_copper_stairs",
            ),
            (
                "minecraft:lightly_weathered_cut_copper_stairs",
                "minecraft:exposed_cut_copper_stairs",
            ),
            (
                "minecraft:weathered_cut_copper_slab",
                "minecraft:oxidized_cut_copper_slab",
            ),
            (
                "minecraft:semi_weathered_cut_copper_slab",
                "minecraft:weathered_cut_copper_slab",
            ),
            (
                "minecraft:lightly_weathered_cut_copper_slab",
                "minecraft:exposed_cut_copper_slab",
            ),
            (
                "minecraft:waxed_semi_weathered_copper",
                "minecraft:waxed_weathered_copper",
            ),
            (
                "minecraft:waxed_lightly_weathered_copper",
                "minecraft:waxed_exposed_copper",
            ),
            (
                "minecraft:waxed_semi_weathered_cut_copper",
                "minecraft:waxed_weathered_cut_copper",
            ),
            (
                "minecraft:waxed_lightly_weathered_cut_copper",
                "minecraft:waxed_exposed_cut_copper",
            ),
            (
                "minecraft:waxed_semi_weathered_cut_copper_stairs",
                "minecraft:waxed_weathered_cut_copper_stairs",
            ),
            (
                "minecraft:waxed_lightly_weathered_cut_copper_stairs",
                "minecraft:waxed_exposed_cut_copper_stairs",
            ),
            (
                "minecraft:waxed_semi_weathered_cut_copper_slab",
                "minecraft:waxed_weathered_cut_copper_slab",
            ),
            (
                "minecraft:waxed_lightly_weathered_cut_copper_slab",
                "minecraft:waxed_exposed_cut_copper_slab",
            ),
        ],
    ),
    (
        2691,
        &[
            ("minecraft:waxed_copper", "minecraft:waxed_copper_block"),
            (
                "minecraft:oxidized_copper_block",
                "minecraft:oxidized_copper",
            ),
            (
                "minecraft:weathered_copper_block",
                "minecraft:weathered_copper",
            ),
            ("minecraft:exposed_copper_block", "minecraft:exposed_copper"),
        ],
    ),
    (
        2696,
        &[
            ("minecraft:grimstone", "minecraft:deepslate"),
            (
                "minecraft:grimstone_slab",
                "minecraft:cobbled_deepslate_slab",
            ),
            (
                "minecraft:grimstone_stairs",
                "minecraft:cobbled_deepslate_stairs",
            ),
            (
                "minecraft:grimstone_wall",
                "minecraft:cobbled_deepslate_wall",
            ),
            (
                "minecraft:polished_grimstone",
                "minecraft:polished_deepslate",
            ),
            (
                "minecraft:polished_grimstone_slab",
                "minecraft:polished_deepslate_slab",
            ),
            (
                "minecraft:polished_grimstone_stairs",
                "minecraft:polished_deepslate_stairs",
            ),
            (
                "minecraft:polished_grimstone_wall",
                "minecraft:polished_deepslate_wall",
            ),
            ("minecraft:grimstone_tiles", "minecraft:deepslate_tiles"),
            (
                "minecraft:grimstone_tile_slab",
                "minecraft:deepslate_tile_slab",
            ),
            (
                "minecraft:grimstone_tile_stairs",
                "minecraft:deepslate_tile_stairs",
            ),
            (
                "minecraft:grimstone_tile_wall",
                "minecraft:deepslate_tile_wall",
            ),
            ("minecraft:grimstone_bricks", "minecraft:deepslate_bricks"),
            (
                "minecraft:grimstone_brick_slab",
                "minecraft:deepslate_brick_slab",
            ),
            (
                "minecraft:grimstone_brick_stairs",
                "minecraft:deepslate_brick_stairs",
            ),
            (
                "minecraft:grimstone_brick_wall",
                "minecraft:deepslate_brick_wall",
            ),
            (
                "minecraft:chiseled_grimstone",
                "minecraft:chiseled_deepslate",
            ),
        ],
    ),
    (
        2700,
        &[
            ("minecraft:cave_vines_head", "minecraft:cave_vines"),
            ("minecraft:cave_vines_body", "minecraft:cave_vines_plant"),
        ],
    ),
    (
        2717,
        &[(
            "minecraft:azalea_leaves_flowers",
            "minecraft:flowering_azalea_leaves",
        )],
    ),
    (3692, &[("minecraft:grass", "minecraft:short_grass")]),
    (4541, &[("minecraft:chain", "minecraft:iron_chain")]),
];

/// Renames the blocks of a structure template saved by an older version, in place.
pub fn update_structure_blocks(template: &mut NbtCompound) {
    let from_version = template
        .get_int("DataVersion")
        .unwrap_or(DEFAULT_TEMPLATE_DATA_VERSION);
    if BLOCK_RENAMES
        .last()
        .is_none_or(|&(version, _)| from_version >= version)
    {
        return;
    }

    if let Some(NbtTag::List(palette)) = template.child_tags.get_mut("palette") {
        fix_palette(palette, from_version);
    }
    if let Some(NbtTag::List(palettes)) = template.child_tags.get_mut("palettes") {
        for palette in palettes {
            if let NbtTag::List(palette) = palette {
                fix_palette(palette, from_version);
            }
        }
    }
    if let Some(NbtTag::List(blocks)) = template.child_tags.get_mut("blocks") {
        for block in blocks {
            if let NbtTag::Compound(block) = block
                && let Some(NbtTag::Compound(nbt)) = block.child_tags.get_mut("nbt")
            {
                fix_jigsaw_final_state(nbt, from_version);
            }
        }
    }
}

fn fix_palette(palette: &mut [NbtTag], from_version: i32) {
    for entry in palette {
        if let NbtTag::Compound(state) = entry {
            fix_block_state(state, from_version);
        }
    }
}

fn fix_block_state(state: &mut NbtCompound, from_version: i32) {
    let Some(name) = state.get_string("Name") else {
        return;
    };
    let is_filled_cauldron = from_version < CAULDRON_RENAME_VERSION
        && name == "minecraft:cauldron"
        && state
            .get_compound("Properties")
            .and_then(|properties| properties.get_string("level"))
            .is_some_and(|level| level != "0");
    let renamed = if is_filled_cauldron {
        Some("minecraft:water_cauldron")
    } else {
        renamed_block(name, from_version)
    };
    if let Some(renamed) = renamed {
        state.put_string("Name", renamed.to_string());
    }
}

/// Mirrors `LegacyBlockRenameFix.fixFlatBlockState` for the state a jigsaw turns into.
fn fix_jigsaw_final_state(nbt: &mut NbtCompound, from_version: i32) {
    let Some(state) = nbt.get_string("final_state") else {
        return;
    };
    let name_end = state.find(['[', '{']).unwrap_or(state.len());
    if let Some(renamed) = renamed_block(&state[..name_end], from_version) {
        let fixed = format!("{renamed}{}", &state[name_end..]);
        nbt.put_string("final_state", fixed);
    }
}

/// Current name of `name`, or `None` when no fix since `from_version` touches it.
fn renamed_block(name: &str, from_version: i32) -> Option<&'static str> {
    let mut renamed = None;
    for (_, renames) in BLOCK_RENAMES
        .iter()
        .filter(|(version, _)| *version > from_version)
    {
        let current = renamed.map_or_else(|| ensure_namespaced(name), Into::into);
        if let Some((_, new)) = renames.iter().find(|(old, _)| *old == current) {
            renamed = Some(*new);
        }
    }
    renamed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_depend_on_the_saved_version() {
        // `stone_slab` became `smooth_stone_slab` in 1.14; the later `stone_slab` is a new block.
        assert_eq!(
            renamed_block("stone_slab", 1631),
            Some("minecraft:smooth_stone_slab")
        );
        assert_eq!(renamed_block("minecraft:stone_slab", 1952), None);
        // The copper stages swapped names twice, so each fix has to run once, in order.
        assert_eq!(
            renamed_block("minecraft:semi_weathered_copper_block", 2689),
            Some("minecraft:weathered_copper")
        );
        assert_eq!(renamed_block("minecraft:chain", 4541), None);
    }

    #[test]
    fn fixes_jigsaw_final_states_and_filled_cauldrons() {
        let mut jigsaw = NbtCompound::new();
        jigsaw.put_string("final_state", "chain[axis=x]".to_string());
        fix_jigsaw_final_state(&mut jigsaw, 2730);
        assert_eq!(
            jigsaw.get_string("final_state"),
            Some("minecraft:iron_chain[axis=x]")
        );

        let cauldron = |level: &str| {
            let mut properties = NbtCompound::new();
            properties.put_string("level", level.to_string());
            let mut state = NbtCompound::new();
            state.put_string("Name", "minecraft:cauldron".to_string());
            state.put_compound("Properties", properties);
            fix_block_state(&mut state, 2580);
            state.get_string("Name").map(str::to_owned)
        };
        assert_eq!(cauldron("3").as_deref(), Some("minecraft:water_cauldron"));
        assert_eq!(cauldron("0").as_deref(), Some("minecraft:cauldron"));
    }
}
