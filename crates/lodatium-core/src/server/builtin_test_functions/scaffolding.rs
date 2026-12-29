use lodatium_data::{Block, block_properties::ScaffoldingLikeProperties};
use lodatium_gametest::{GameTestContext, GameTestResult};
use lodatium_util::math::position::BlockPos;

pub(super) async fn test_scaffolding_distance_and_collapse(
    test: GameTestContext,
) -> GameTestResult<()> {
    test.set_dimensions(5, 5, 5).await?;
    test.build_floor(5, 5, &Block::STONE).await?;

    let column_base = BlockPos::new(1, 1, 2);
    let column_top = BlockPos::new(1, 2, 2);
    let overhang_1 = BlockPos::new(2, 2, 2);

    let mut base_props = ScaffoldingLikeProperties::default(&Block::SCAFFOLDING);
    base_props.distance = 0;
    base_props.bottom = false;
    test.set_block(&column_base, base_props.to_state_id(&Block::SCAFFOLDING))
        .await?;
    test.set_block(&column_top, base_props.to_state_id(&Block::SCAFFOLDING))
        .await?;

    let mut overhang_props = ScaffoldingLikeProperties::default(&Block::SCAFFOLDING);
    overhang_props.distance = 1;
    overhang_props.bottom = true;
    test.set_block(&overhang_1, overhang_props.to_state_id(&Block::SCAFFOLDING))
        .await?;

    // Removing the supporting top block causes the overhang's neighbor update to schedule a collapse to AIR (distance == 7)
    test.set_block_default(&column_top, &Block::AIR).await?;

    test.succeed_when(move |test| async move {
        test.assert_block_present(&overhang_1, &Block::AIR).await
    })
}

pub(super) async fn test_scaffolding_extend(test: GameTestContext) -> GameTestResult<()> {
    use crate::entity::EntityBase;
    use lodatium_data::BlockDirection;
    use lodatium_data::item::Item;
    use lodatium_data::item_stack::ItemStack;
    use lodatium_util::math::vector3::Vector3;
    use lodatium_util::{GameMode, Hand};

    test.set_dimensions(7, 6, 7).await?;
    test.build_floor(7, 7, &Block::STONE).await?;

    let base = BlockPos::new(3, 1, 3);
    let mut base_props = ScaffoldingLikeProperties::default(&Block::SCAFFOLDING);
    base_props.distance = 0;
    base_props.bottom = false;
    test.set_block(&base, base_props.to_state_id(&Block::SCAFFOLDING))
        .await?;

    let player = test
        .spawn_simulated_player(
            "ScaffoldTester",
            Vector3::new(3.5, 1.0, 1.5),
            GameMode::Survival,
        )
        .await?;
    let world = crate::server::server_test_manager::server_world(&test)?;
    let player_arc = world
        .players
        .load()
        .iter()
        .find(|p| p.entity_id() == player.entity_id())
        .cloned()
        .ok_or_else(|| test.fail("ScaffoldTester missing"))?;
    let entity = player_arc.get_entity();
    let scaffolding_item = ItemStack::new(16, &Item::SCAFFOLDING);
    let rotation = test.placement().rotation().as_block_rotation();
    let base_abs = test.absolute_pos(&base);
    let south_yaw = match rotation {
        lodatium_data::block_rotation::Rotation::None => 0.0,
        lodatium_data::block_rotation::Rotation::Clockwise90 => 90.0,
        lodatium_data::block_rotation::Rotation::Rotate180 => 180.0,
        lodatium_data::block_rotation::Rotation::CounterClockwise90 => 270.0,
    };

    // Clicking the side face while standing extends the tower upward.
    player.set_held_item(Hand::Right, scaffolding_item.clone())?;
    player.use_block_face(
        &base_abs,
        rotation.rotate(BlockDirection::North),
        Hand::Right,
    )?;
    test.assert_block_present(&base.up(), &Block::SCAFFOLDING)
        .await?;

    // Clicking the top face while looking south extends horizontally south.
    entity.set_rotation(south_yaw, 0.0);
    player.set_held_item(Hand::Right, scaffolding_item.clone())?;
    player.use_block_face(&base_abs, BlockDirection::Up, Hand::Right)?;
    test.assert_block_present(&base.add(0, 0, 1), &Block::SCAFFOLDING)
        .await?;

    // Sneaking + clicking a side face places directly adjacent to that face.
    entity.set_sneaking(true);
    player.set_held_item(Hand::Right, scaffolding_item)?;
    player.use_block_face(
        &base_abs,
        rotation.rotate(BlockDirection::West),
        Hand::Right,
    )?;
    test.assert_block_present(&base.add(-1, 0, 0), &Block::SCAFFOLDING)
        .await?;

    test.succeed();
    Ok(())
}
