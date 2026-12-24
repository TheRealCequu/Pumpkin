//! What a protection plugin forbids must not leave anything behind.

use std::sync::{Arc, Mutex};

use pumpkin_data::{Block, BlockStateId, dimension::Dimension};
use pumpkin_util::math::{position::BlockPos, vector2::Vector2};
use pumpkin_world::{chunk::ChunkData, world::BlockFlags};
use tempfile::TempDir;

use crate::{
    block::blocks::plant::mushroom_plant::MushroomPlantBlock,
    entity::ai::test_support,
    plugin::{
        BoxFuture, EventPriority, EventRwHandler, Payload,
        api::events::world::{
            portal_create::PortalCreateEvent, structure_grow::StructureGrowEvent,
        },
    },
    server::Server,
    world::World,
};

pub(super) type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Listener<F>(F);

impl<E: Payload, F: Fn(&mut E) + Send + Sync> EventRwHandler<E> for Listener<F> {
    fn handle<'a>(&'a self, _server: &'a Arc<Server>, event: &'a mut E) -> BoxFuture<'a, ()> {
        Box::pin(async move { (self.0)(event) })
    }
}

pub(super) fn listen<E: Payload + 'static>(
    server: &Server,
    listener: impl Fn(&mut E) + Send + Sync + 'static,
) {
    server.plugin_manager.register_blocking(
        Arc::new(Listener(listener)),
        EventPriority::Normal,
        None,
    );
}

/// The overworld with empty chunks around the origin.
pub(super) async fn test_world(
    folder: &TempDir,
) -> Result<(Arc<Server>, Arc<World>), std::io::Error> {
    let server = test_support::server(folder)
        .await
        .map_err(std::io::Error::other)?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    for x in -1..=1 {
        for z in -1..=1 {
            world
                .level
                .loaded_chunks
                .insert(Vector2::new(x, z), ChunkData::empty_sync(x, z));
        }
    }
    Ok((server, world))
}

pub(super) fn put(world: &Arc<World>, position: BlockPos, block: &Block) {
    world.set_block_state(&position, block.default_state.id, BlockFlags::empty());
}

/// Everything within ten blocks that is not air.
pub(super) fn blocks_around(world: &World, center: BlockPos) -> Vec<(BlockPos, BlockStateId)> {
    BlockPos::iterate(center.add(-10, -3, -10), center.add(10, 16, 10))
        .map(|position| (position, world.get_block_state_id(&position)))
        .filter(|(_, state)| *state != BlockStateId::AIR)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_huge_mushroom_grows_only_where_the_plugins_allow_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    let mushroom = BlockPos::new(8, 65, 8);
    put(&world, mushroom.down(), &Block::MYCELIUM);
    put(&world, mushroom, &Block::RED_MUSHROOM);
    let before = blocks_around(&world, mushroom);

    // First nothing is allowed, then what is east of the stem.
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    listen::<StructureGrowEvent>(&server, move |event| {
        let mut seen = seen.lock().unwrap();
        event.cancelled = seen.is_empty();
        let now = event
            .world
            .as_ref()
            .map(|world| blocks_around(world, mushroom));
        seen.push((event.blocks.clone(), now));
        event.blocks.retain(|(position, _)| position.0.x > 8);
    });

    let grow = || MushroomPlantBlock::grow_mushroom(&world, &mushroom, &Block::RED_MUSHROOM, None);
    assert!(!grow());
    assert_eq!(blocks_around(&world, mushroom), before);
    assert!(grow());

    let asked = asked.lock().unwrap();
    for (blocks, now) in asked.iter() {
        assert!(blocks.len() > 20, "{blocks:?}");
        assert_eq!(now.as_ref(), Some(&before));
    }
    let mut expected = before;
    expected.extend(asked[1].0.iter().filter(|(position, _)| position.0.x > 8));
    let mut grown = blocks_around(&world, mushroom);
    expected.sort_by_key(|(position, _)| (position.0.x, position.0.y, position.0.z));
    grown.sort_by_key(|(position, _)| (position.0.x, position.0.y, position.0.z));
    assert_eq!(grown, expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_portal_leaves_the_frame_and_its_fire() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (server, world) = test_world(&folder).await?;
    for y in 64..=68 {
        for x in 0..=3 {
            if x == 0 || x == 3 || y == 64 || y == 68 {
                put(&world, BlockPos::new(x, y, 8), &Block::OBSIDIAN);
            }
        }
    }
    let inside = BlockPos::new(1, 65, 8);
    let allowed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answer = allowed.clone();
    listen::<PortalCreateEvent>(&server, move |event| {
        // The ten blocks of the frame that touch the inside, and the six inside.
        assert_eq!(event.blocks.len(), 16);
        event.cancelled = !answer.load(std::sync::atomic::Ordering::Relaxed);
    });

    let light = || {
        world.set_block_state(&inside, BlockStateId::AIR, BlockFlags::empty());
        world.set_block_state(
            &inside,
            Block::FIRE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
    };
    light();
    assert_eq!(world.get_block(&inside), &Block::FIRE);
    assert!(world.get_block_state(&inside.up()).is_air());
    allowed.store(true, std::sync::atomic::Ordering::Relaxed);
    light();
    assert_eq!(world.get_block(&inside), &Block::NETHER_PORTAL);
    assert_eq!(world.get_block(&inside.up()), &Block::NETHER_PORTAL);
    Ok(())
}
