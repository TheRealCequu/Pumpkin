use crate::entity::{EntityBase, player::Player};
use pumpkin_data::BlockDirection;
use pumpkin_macros::{Event, cancellable};
use pumpkin_util::{Hand, math::position::BlockPos};
use std::sync::Arc;

/// An event that occurs before a player places an entity: a boat, a minecart, an armor stand, an
/// end crystal or a cushion.
#[cancellable]
#[derive(Event, Clone)]
pub struct EntityPlaceEvent {
    /// The ID of the entity.
    pub entity_id: i32,
    /// The block that the player clicked.
    pub block_pos: BlockPos,
    /// The name of that block.
    pub block_name: String,
    /// The entity, which is not in the world yet.
    pub entity: Option<Arc<dyn EntityBase>>,
    pub player: Option<Arc<Player>>,
    pub block_face: BlockDirection,
    pub hand: Hand,
}
