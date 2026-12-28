//! Vanilla `DataFixTypes.ADVANCEMENTS`. The file is JSON keyed by advancement id, so its fixes work
//! on ids instead of NBT.

/// The current id of an advancement saved at `from_version`, if a later fix renamed it.
#[must_use]
pub fn renamed_id(id: &str, from_version: i32) -> Option<&'static str> {
    // Vanilla `StonecutterRecipeRenameFix.ADVANCEMENT_RENAMES`, the only one since
    // `MINIMUM_FIXABLE_DATA_VERSION`.
    if from_version >= 4769 {
        return None;
    }
    Some(match id {
        "minecraft:recipes/building_blocks/chiseled_stone_bricks_stone_from_stonecutting" => {
            "minecraft:recipes/building_blocks/chiseled_stone_bricks_from_stone_stonecutting"
        }
        "minecraft:recipes/building_blocks/end_stone_brick_slab_from_end_stone_brick_stonecutting" => {
            "minecraft:recipes/building_blocks/end_stone_brick_slab_from_end_stone_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/end_stone_brick_stairs_from_end_stone_brick_stonecutting" => {
            "minecraft:recipes/building_blocks/end_stone_brick_stairs_from_end_stone_bricks_stonecutting"
        }
        "minecraft:recipes/decorations/end_stone_brick_wall_from_end_stone_brick_stonecutting" => {
            "minecraft:recipes/decorations/end_stone_brick_wall_from_end_stone_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/mossy_stone_brick_slab_from_mossy_stone_brick_stonecutting" => {
            "minecraft:recipes/building_blocks/mossy_stone_brick_slab_from_mossy_stone_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/mossy_stone_brick_stairs_from_mossy_stone_brick_stonecutting" => {
            "minecraft:recipes/building_blocks/mossy_stone_brick_stairs_from_mossy_stone_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/mossy_stone_brick_wall_from_mossy_stone_brick_stonecutting" => {
            "minecraft:recipes/decorations/mossy_stone_brick_wall_from_mossy_stone_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/prismarine_brick_slab_from_prismarine_stonecutting" => {
            "minecraft:recipes/building_blocks/prismarine_brick_slab_from_prismarine_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/prismarine_brick_stairs_from_prismarine_stonecutting" => {
            "minecraft:recipes/building_blocks/prismarine_brick_stairs_from_prismarine_bricks_stonecutting"
        }
        "minecraft:recipes/building_blocks/quartz_slab_from_stonecutting" => {
            "minecraft:recipes/building_blocks/quartz_slab_from_quartz_block_stonecutting"
        }
        "minecraft:recipes/decorations/stone_brick_walls_from_stone_stonecutting" => {
            "minecraft:recipes/decorations/stone_brick_wall_from_stone_stonecutting"
        }
        _ => return None,
    })
}
