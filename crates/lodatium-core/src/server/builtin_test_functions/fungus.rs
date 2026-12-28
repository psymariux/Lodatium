use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::{Block, BlockDirection};
use lodatium_gametest::{GameTestContext, GameTestResult};
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::{GameMode, Hand};

use crate::server::server_test_manager::server_world;

fn has_block_in_column(
    test: &GameTestContext,
    world: &crate::world::World,
    center: &BlockPos,
    radius: i32,
    height: i32,
    target: &Block,
) -> bool {
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            for dy in 0..=height {
                if world.get_block(&test.absolute_pos(&center.add(dx, dy, dz))) == target {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) async fn test_nether_fungus_bonemeal(test: GameTestContext) -> GameTestResult<()> {
    test.set_dimensions(15, 28, 15).await?;
    test.build_floor(15, 15, &Block::NETHERRACK).await?;
    let world = server_world(&test)?;

    let crimson_base = BlockPos::new(3, 0, 3);
    let crimson_pos = crimson_base.up();
    let warped_base = BlockPos::new(11, 0, 3);
    let warped_pos = warped_base.up();
    let wrong_base = BlockPos::new(7, 0, 11);
    let wrong_pos = wrong_base.up();

    test.set_block_default(&crimson_base, &Block::CRIMSON_NYLIUM)
        .await?;
    test.set_block_default(&crimson_pos, &Block::CRIMSON_FUNGUS)
        .await?;
    test.set_block_default(&warped_base, &Block::WARPED_NYLIUM)
        .await?;
    test.set_block_default(&warped_pos, &Block::WARPED_FUNGUS)
        .await?;
    test.set_block_default(&wrong_base, &Block::WARPED_NYLIUM)
        .await?;
    test.set_block_default(&wrong_pos, &Block::CRIMSON_FUNGUS)
        .await?;

    let player = test
        .spawn_simulated_player(
            "FungusTester",
            Vector3::new(7.5, 1.0, 7.5),
            GameMode::Survival,
        )
        .await?;
    let bone_meal = ItemStack::new(64, &Item::BONE_MEAL);

    // Mismatched nylium must reject bone meal without consuming it.
    player.set_held_item(Hand::Right, bone_meal.clone())?;
    test.assert_true(
        player
            .use_block_face(
                &test.absolute_pos(&wrong_pos),
                BlockDirection::Up,
                Hand::Right,
            )
            .is_err(),
        "Crimson fungus on warped nylium must reject bone meal",
    )?;
    test.assert_true(
        player.held_item(Hand::Right).item_count == 64,
        "Crimson fungus on warped nylium must not consume bone meal",
    )?;
    test.assert_block_present(&wrong_pos, &Block::CRIMSON_FUNGUS)
        .await?;

    // Matching nylium grows a huge fungus within repeated attempts (0.4 chance per use).
    let mut crimson_grew = false;
    let mut warped_grew = false;
    for _ in 0..40 {
        if !crimson_grew {
            player.set_held_item(Hand::Right, bone_meal.clone())?;
            player.use_block_face(
                &test.absolute_pos(&crimson_pos),
                BlockDirection::Up,
                Hand::Right,
            )?;
            crimson_grew =
                has_block_in_column(&test, &world, &crimson_pos, 3, 24, &Block::CRIMSON_STEM);
        }
        if !warped_grew {
            player.set_held_item(Hand::Right, bone_meal.clone())?;
            player.use_block_face(
                &test.absolute_pos(&warped_pos),
                BlockDirection::Up,
                Hand::Right,
            )?;
            warped_grew =
                has_block_in_column(&test, &world, &warped_pos, 3, 24, &Block::WARPED_STEM);
        }
        if crimson_grew && warped_grew {
            break;
        }
    }

    test.assert_true(
        crimson_grew,
        "Crimson fungus on crimson nylium did not grow with bone meal",
    )?;
    test.assert_true(
        warped_grew,
        "Warped fungus on warped nylium did not grow with bone meal",
    )?;
    test.succeed();
    Ok(())
}
