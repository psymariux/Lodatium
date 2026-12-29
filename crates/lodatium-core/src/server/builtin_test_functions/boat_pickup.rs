use std::sync::Arc;

use lodatium_data::Block;
use lodatium_gametest::{GameTestContext, GameTestError, GameTestResult};
use lodatium_util::math::vector3::Vector3;

use crate::{entity::EntityBase, server::server_test_manager::server_world, world::World};

async fn spawn_still(
    test: &GameTestContext,
    world: &World,
    name: &str,
    position: Vector3<f64>,
) -> GameTestResult<Arc<dyn EntityBase>> {
    let entity = test.spawn_entity(name, position).await?;
    // Boats have no AI to turn off.
    if !name.ends_with("boat") {
        entity.set_no_ai(true)?;
    }
    world
        .get_entity_by_id(entity.entity_id())
        .ok_or_else(|| GameTestError::World(format!("{name} was not spawned")))
}

fn passengers(vehicle: &Arc<dyn EntityBase>) -> Vec<i32> {
    vehicle
        .get_entity()
        .passengers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|passenger| passenger.get_entity().entity_id)
        .collect()
}

/// Each boat stands alone, with its mobs just overlapping its east side.
pub(super) async fn test_boat_picks_up_mobs(test: GameTestContext) -> GameTestResult<()> {
    test.set_dimensions(9, 4, 13).await?;
    test.build_floor(9, 13, &Block::STONE).await?;
    let world = server_world(&test)?;

    let boat = spawn_still(
        &test,
        &world,
        "minecraft:oak_boat",
        Vector3::new(3.5, 1.0, 2.5),
    )
    .await?;
    let cow = spawn_still(&test, &world, "minecraft:cow", Vector3::new(4.6, 1.0, 2.5)).await?;

    let chest = Vector3::new(3.5, 1.0, 6.5);
    let chest_boat = spawn_still(&test, &world, "minecraft:oak_chest_boat", chest).await?;
    for z in [6.2, 6.8] {
        spawn_still(&test, &world, "minecraft:pig", Vector3::new(4.5, 1.0, z)).await?;
    }

    // Too wide for a boat, and tagged as never boarding one.
    let shunned = Vector3::new(3.5, 1.0, 10.5);
    let empty_boat = spawn_still(&test, &world, "minecraft:oak_boat", shunned).await?;
    spawn_still(
        &test,
        &world,
        "minecraft:spider",
        Vector3::new(4.7, 1.0, 10.5),
    )
    .await?;
    spawn_still(&test, &world, "minecraft:cod", Vector3::new(2.6, 1.0, 10.5)).await?;

    test.start_sequence()
        .then_idle(10)
        .then_execute(move |test| {
            let cow_boarded = passengers(&boat) == [cow.get_entity().entity_id];
            let one_pig = passengers(&chest_boat).len() == 1;
            let none = passengers(&empty_boat).is_empty();
            async move {
                test.assert_true(cow_boarded, "The cow did not board the boat")?;
                test.assert_true(one_pig, "A chest boat carries exactly one mob")?;
                test.assert_true(none, "A spider or a cod boarded a boat")
            }
        })
        .then_succeed();
    Ok(())
}
