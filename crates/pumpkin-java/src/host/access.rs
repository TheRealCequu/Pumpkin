//! Every call that reads or changes a world, an entity or a player gets it here.
//!
//! Other regions tick while a plugin runs. This is the place that decides whether a job may
//! touch something directly or has to stop them first.
//!
//! The Java main thread may change what belongs to the tick that waits for its job. Before it
//! changes anything else, it stops all other ticks until the job ends. Other Java threads are not
//! held back by anything: plugins may not change the world there.

use std::{
    cell::RefCell,
    marker::PhantomData,
    ops::Deref,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
};

use pumpkin_core::{
    entity::{Entity, EntityBase, player::Player},
    world::{RegionScope, World},
};
use pumpkin_region::Stopped;
use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use pumpkin_world::level::ChunkHold;
use uuid::Uuid;

use super::{ffi::CallResult, lock, players, server_thread};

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
///
/// Whoever writes works for the region of what was claimed last, so claim it right before the
/// change.
#[must_use]
pub struct Claim<T: ?Sized> {
    found: Arc<T>,
    _scope: Option<Scope>,
    _chunk: Option<ChunkHold>,
}

impl<T: ?Sized> Deref for Claim<T> {
    type Target = Arc<T>;

    fn deref(&self) -> &Arc<T> {
        &self.found
    }
}

/// How a job holds the other ticks.
enum Hold {
    Stopped(#[expect(dead_code, reason = "lets the others go on when it is dropped")] Stopped),
    /// The job does not wait a second time.
    Failed(String),
}

thread_local! {
    /// `None` as long as the job of this thread only touched what is its own.
    static HOLD: RefCell<Option<Hold>> = const { RefCell::new(None) };
    /// The regions that claims of this thread work for, and whether the claim is still there.
    static SCOPES: RefCell<Vec<(bool, RegionScope)>> = const { RefCell::new(Vec::new()) };
}

/// Works for another region. Claims may end in any order.
struct Scope {
    index: usize,
    /// It belongs to its thread.
    not_send: PhantomData<*const ()>,
}

impl Scope {
    fn enter(world: &World, chunk: Option<Vector2<i32>>) -> Self {
        let region = world.enter_region_at(chunk);
        SCOPES.with_borrow_mut(|scopes| {
            scopes.push((true, region));
            Self {
                index: scopes.len() - 1,
                not_send: PhantomData,
            }
        })
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        SCOPES.with_borrow_mut(|scopes| {
            scopes[self.index].0 = false;
            while scopes.pop_if(|(claimed, _)| !*claimed).is_some() {}
        });
    }
}

/// Lets the ticks go on that this job stopped.
pub(super) fn end_job() {
    drop(HOLD.take());
}

/// How often a job stopped the others. Java reads it: what it knew before may be out of date.
pub static STOPS: AtomicI64 = AtomicI64::new(0);

/// Stops all other ticks until the job ends.
fn stop_others() -> CallResult<()> {
    HOLD.with_borrow_mut(|hold| {
        if hold.is_none() {
            *hold = Some(match crate::server()?.stop_others() {
                Ok(stopped) => {
                    STOPS.fetch_add(1, Ordering::Relaxed);
                    Hold::Stopped(stopped)
                }
                Err(reason) => Hold::Failed(format!("the other regions did not stop, {reason}")),
            });
        }
        match hold {
            Some(Hold::Failed(reason)) => Err(reason.clone().into()),
            _ => Ok(()),
        }
    })
}

/// Whether a claim has to stop the others and work for the region of its place.
fn is_foreign(access: Access, world: &World, chunk: Option<Vector2<i32>>) -> bool {
    access == Access::Write
        && server_thread::is_current()
        // Once they stand still, this thread may work for another region than its job.
        && (HOLD.with_borrow(|hold| matches!(hold, Some(Hold::Stopped(_)))) || !world.is_ticked_here(chunk))
}

/// Whether nothing but the job of this thread changes the player before the job ends.
#[must_use]
pub fn is_held(player: &Player) -> bool {
    let (world, chunk) = place(player);
    server_thread::is_current()
        && (HOLD.with_borrow(|hold| matches!(hold, Some(Hold::Stopped(_))))
            || world.is_ticked_here(chunk))
}

fn find_world(id: Uuid) -> CallResult<Arc<World>> {
    let worlds = crate::server()?.worlds.load();
    let world = worlds.iter().find(|world| world.uuid == id);
    world
        .cloned()
        .ok_or_else(|| format!("there is no world {id}").into())
}

fn load(world: &World, chunk: Vector2<i32>) -> CallResult<ChunkHold> {
    // Without a chunk a block reads as air, and one that is set is lost.
    crate::wait(world.level.hold_chunk(chunk))?
        .ok_or_else(|| format!("chunk {}, {} could not be loaded", chunk.x, chunk.y).into())
}

/// Finds something in a world and claims it. It may have moved until the others stand still, so
/// `find` looks again then.
fn claim<T: ?Sized>(
    access: Access,
    find: impl Fn() -> CallResult<(Arc<T>, Arc<World>, Option<Vector2<i32>>)>,
) -> CallResult<Claim<T>> {
    let (found, world, chunk) = find()?;
    if !is_foreign(access, &world, chunk) {
        return Ok(Claim {
            found,
            _scope: None,
            _chunk: None,
        });
    }
    stop_others()?;
    let (found, world, chunk) = find()?;
    Ok(Claim {
        found,
        _scope: Some(Scope::enter(&world, chunk)),
        _chunk: None,
    })
}

/// The settings of a world: time, weather, game rules, border.
pub fn claim_world(id: Uuid, access: Access) -> CallResult<Claim<World>> {
    claim(access, || {
        let world = find_world(id)?;
        Ok((Arc::clone(&world), world, None))
    })
}

/// The world, for everything that is in this chunk. The chunk stays loaded as long as the claim.
pub fn claim_chunk(world: Uuid, chunk: Vector2<i32>, access: Access) -> CallResult<Claim<World>> {
    let held = load(&*find_world(world)?, chunk)?;
    let claimed = claim(access, || {
        let world = find_world(world)?;
        Ok((Arc::clone(&world), world, Some(chunk)))
    })?;
    Ok(Claim {
        _chunk: Some(held),
        ..claimed
    })
}

/// Like [`claim_chunk`], for the chunk of a block. Outside of the height of the world nothing
/// is loaded.
pub fn claim_block(world: Uuid, block: &BlockPos, access: Access) -> CallResult<Claim<World>> {
    let found = find_world(world)?;
    if found.is_in_build_limit(*block) {
        claim_chunk(world, block.chunk_position(), access)
    } else {
        Ok(Claim {
            found,
            _scope: None,
            _chunk: None,
        })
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

#[must_use]
pub fn find_spawning(id: Uuid) -> Option<Arc<dyn EntityBase>> {
    spawning(|entity| entity.entity_uuid == id)
}

#[must_use]
pub fn find_spawning_by_id(id: i32) -> Option<Arc<dyn EntityBase>> {
    spawning(|entity| entity.entity_id == id)
}

fn spawning(is_wanted: impl Fn(&Entity) -> bool) -> Option<Arc<dyn EntityBase>> {
    lock(&SPAWNING)
        .iter()
        .find(|entity| is_wanted(entity.get_entity()))
        .cloned()
}

/// An entity or a player.
pub fn claim_entity(id: Uuid, access: Access) -> CallResult<Claim<dyn EntityBase>> {
    claim(access, || {
        let worlds = crate::server()?.worlds.load();
        let entity = worlds
            .iter()
            .find_map(|world| world.get_entity_by_uuid(id))
            .or_else(|| players::find(id).map(|player| player as Arc<dyn EntityBase>))
            .or_else(|| find_spawning(id))
            .ok_or_else(|| format!("there is no entity {id}"))?;
        let (world, chunk) = place(entity.as_ref());
        Ok((entity, world, chunk))
    })
}

pub fn claim_player(id: Uuid, access: Access) -> CallResult<Claim<Player>> {
    claim(access, || {
        let player = crate::server()?
            .get_player_by_uuid(id)
            .or_else(|| players::find(id));
        let player = player.ok_or_else(|| format!("player {id} is not online"))?;
        let (world, chunk) = place(player.as_ref());
        Ok((player, world, chunk))
    })
}

fn place(entity: &dyn EntityBase) -> (Arc<World>, Option<Vector2<i32>>) {
    let entity = entity.get_entity();
    (entity.world.load_full(), Some(entity.chunk_pos.load()))
}
