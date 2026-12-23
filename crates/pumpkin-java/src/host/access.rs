//! Every call that reads or changes a world, an entity or a player gets it here.
//!
//! Other regions tick while a plugin runs. This is the place that decides whether a job may
//! touch something directly or has to stop them first.

use std::{
    ops::Deref,
    sync::{Arc, Mutex},
};

use pumpkin_core::{
    entity::{EntityBase, player::Player},
    world::World,
};
use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use uuid::Uuid;

use super::{ffi::CallResult, lock};

/// What a call does with the thing it asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    /// It looks at something that plugins only look at: a block, a position, a name, the time.
    Read,
    /// It changes something, or it reads something that plugins usually write back: an
    /// inventory, a container, the data of a block entity, health, food, experience, effects.
    Write,
}

/// Something a call may use for as long as it keeps this.
#[must_use]
pub struct Claim<T: ?Sized>(Arc<T>);

impl<T: ?Sized> Deref for Claim<T> {
    type Target = Arc<T>;

    fn deref(&self) -> &Arc<T> {
        &self.0
    }
}

/// The settings of a world: time, weather, game rules, border.
pub fn claim_world(id: Uuid, _access: Access) -> CallResult<Claim<World>> {
    let worlds = crate::server()?.worlds.load();
    worlds
        .iter()
        .find(|world| world.uuid == id)
        .map(|world| Claim(Arc::clone(world)))
        .ok_or_else(|| format!("there is no world {id}").into())
}

/// The world, for everything that is in this chunk. Loads the chunk if it is not there.
pub fn claim_chunk(world: Uuid, chunk: Vector2<i32>, access: Access) -> CallResult<Claim<World>> {
    let world = claim_world(world, access)?;
    // Without a chunk a block reads as air, and one that is set is lost.
    crate::wait(world.level.try_get_or_fetch_chunk(chunk, |_| ()))?
        .ok_or_else(|| format!("chunk {}, {} could not be loaded", chunk.x, chunk.y))?;
    Ok(world)
}

/// Like [`claim_chunk`], for the chunk of a block. Outside of the height of the world nothing
/// is loaded.
pub fn claim_block(world: Uuid, block: &BlockPos, access: Access) -> CallResult<Claim<World>> {
    let claimed = claim_world(world, access)?;
    if claimed.is_in_build_limit(*block) {
        claim_chunk(world, block.chunk_position(), access)
    } else {
        Ok(claimed)
    }
}

/// The entities that a spawn event is about: plugins already use them, but no world has them yet.
static SPAWNING: Mutex<Vec<Arc<dyn EntityBase>>> = Mutex::new(Vec::new());

pub fn start_spawning(entity: Arc<dyn EntityBase>) {
    lock(&SPAWNING).push(entity);
}

pub fn finish_spawning(entity: &dyn EntityBase) {
    let id = entity.get_entity().entity_uuid;
    lock(&SPAWNING).retain(|other| other.get_entity().entity_uuid != id);
}

pub fn find_spawning(id: Uuid) -> Option<Arc<dyn EntityBase>> {
    lock(&SPAWNING)
        .iter()
        .find(|entity| entity.get_entity().entity_uuid == id)
        .cloned()
}

/// An entity or a player.
pub fn claim_entity(id: Uuid, _access: Access) -> CallResult<Claim<dyn EntityBase>> {
    let worlds = crate::server()?.worlds.load();
    worlds
        .iter()
        .find_map(|world| world.get_entity_by_uuid(id))
        .or_else(|| find_spawning(id))
        .map(Claim)
        .ok_or_else(|| format!("there is no entity {id}").into())
}

pub fn claim_player(id: Uuid, _access: Access) -> CallResult<Claim<Player>> {
    crate::server()?
        .get_player_by_uuid(id)
        .map(Claim)
        .ok_or_else(|| format!("player {id} is not online").into())
}
