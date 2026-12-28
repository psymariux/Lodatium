use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::{Block, BlockDirection};
use lodatium_gametest::{GameTestContext, GameTestResult};
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::{GameMode, Hand};

pub(super) async fn test_rigid_block_support(test: GameTestContext) -> GameTestResult<()> {
    test.set_dimensions(7, 4, 5).await?;
    test.build_floor(7, 5, &Block::STONE).await?;

    let hopper_rail = BlockPos::new(1, 1, 2);
    let hopper_repeater = BlockPos::new(3, 1, 2);
    let hopper_plate = BlockPos::new(5, 1, 2);
    let fence = BlockPos::new(3, 1, 4);

    for pos in [hopper_rail, hopper_repeater, hopper_plate] {
        test.set_block_default(&pos, &Block::HOPPER).await?;
    }
    test.set_block_default(&fence, &Block::OAK_FENCE).await?;

    let player = test
        .spawn_simulated_player(
            "SupportTest",
            Vector3::new(3.5, 1.0, 0.5),
            GameMode::Survival,
        )
        .await?;
    let world = crate::server::server_test_manager::server_world(&test)?;
    let player_arc = world
        .get_player_by_id(player.entity_id())
        .ok_or_else(|| test.fail("SupportTest missing"))?;
    crate::entity::EntityBase::get_entity(player_arc.as_ref()).set_sneaking(true);

    player.set_held_item(Hand::Right, ItemStack::new(1, &Item::RAIL))?;
    player.use_block_face(
        &test.absolute_pos(&hopper_rail),
        BlockDirection::Up,
        Hand::Right,
    )?;
    test.assert_block_present(&hopper_rail.up(), &Block::RAIL)
        .await?;

    player.set_held_item(Hand::Right, ItemStack::new(1, &Item::REPEATER))?;
    player.use_block_face(
        &test.absolute_pos(&hopper_repeater),
        BlockDirection::Up,
        Hand::Right,
    )?;
    test.assert_block_present(&hopper_repeater.up(), &Block::REPEATER)
        .await?;

    player.set_held_item(Hand::Right, ItemStack::new(1, &Item::STONE_PRESSURE_PLATE))?;
    player.use_block_face(
        &test.absolute_pos(&hopper_plate),
        BlockDirection::Up,
        Hand::Right,
    )?;
    test.assert_block_present(&hopper_plate.up(), &Block::STONE_PRESSURE_PLATE)
        .await?;

    player.set_held_item(Hand::Right, ItemStack::new(1, &Item::RAIL))?;
    test.assert_true(
        player
            .use_block_face(&test.absolute_pos(&fence), BlockDirection::Up, Hand::Right)
            .is_err(),
        "Rail must not place on a fence",
    )?;
    test.assert_block_present(&fence.up(), &Block::AIR).await?;

    test.succeed();
    Ok(())
}
