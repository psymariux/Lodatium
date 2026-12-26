use lodatium_macros::{Event, cancellable};
use lodatium_util::math::vector3::Vector3;

/// An event that occurs when a living entity other than a player moves.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityMoveEvent {
    pub entity_id: i32,
    pub from: Vector3<f64>,
    pub to: Vector3<f64>,
}

impl EntityMoveEvent {
    #[must_use]
    pub const fn new(entity_id: i32, from: Vector3<f64>, to: Vector3<f64>) -> Self {
        Self {
            entity_id,
            from,
            to,
            cancelled: false,
        }
    }
}
