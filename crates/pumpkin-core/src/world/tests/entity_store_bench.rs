//! Timings of the entity store with 10 000 entities.
//!
//! Run it with optimisations, it is ignored by default:
//! `cargo test --release -p pumpkin-core entity_store_bench -- --ignored --nocapture`

use std::{hint::black_box, sync::Arc, time::Instant};

use pumpkin_data::entity::EntityType;
use pumpkin_util::math::{boundingbox::BoundingBox, vector3::Vector3};
use rand::{RngExt, SeedableRng, rngs::StdRng};

use crate::{
    entity::{Entity, EntityBase, interaction::InteractionEntity},
    world::{EntityStore, World},
};

const ENTITIES: usize = 10_000;
const CHANGES: usize = 1_000;
const QUERIES: usize = 100_000;
const THREADS: usize = 4;
/// Half-width of the area the entities are spread over, in blocks.
const SPREAD: f64 = 1024.0;

fn position(random: &mut StdRng) -> Vector3<f64> {
    Vector3::new(
        random.random_range(-SPREAD..SPREAD),
        random.random_range(60.0..70.0),
        random.random_range(-SPREAD..SPREAD),
    )
}

fn entity(world: &Arc<World>, pos: Vector3<f64>) -> Arc<dyn EntityBase> {
    InteractionEntity::new(Entity::new(world.clone(), pos, &EntityType::INTERACTION))
}

fn around(pos: Vector3<f64>, radius: f64) -> BoundingBox {
    BoundingBox::new(pos, pos).expand(radius, radius.min(8.0), radius)
}

#[expect(clippy::print_stderr, reason = "the benchmark reports its timings")]
fn time(name: &str, operations: usize, run: impl FnOnce()) {
    let start = Instant::now();
    run();
    let elapsed = start.elapsed();
    eprintln!(
        "[entity-store] {name}: {:.0} ns each",
        elapsed.as_nanos() as f64 / operations as f64
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "benchmark, run with --release --ignored --nocapture"]
async fn entity_store_bench() -> Result<(), Box<dyn std::error::Error>> {
    let folder = tempfile::tempdir()?;
    let world = crate::entity::ai::test_support::world(&folder);
    let mut random = StdRng::seed_from_u64(1);
    let entities: Vec<_> = (0..ENTITIES)
        .map(|_| entity(&world, position(&mut random)))
        .collect();
    let spawned: Vec<_> = (0..CHANGES)
        .map(|_| entity(&world, position(&mut random)))
        .collect();
    let store: &EntityStore = &world.entities;

    time("fill", ENTITIES, || {
        for entity in &entities {
            store.insert(entity.clone());
        }
    });
    time("spawn + query", CHANGES, || {
        for entity in &spawned {
            store.insert(entity.clone());
            black_box(
                store
                    .query(around(entity.get_entity().pos.load(), 1.0))
                    .count(),
            );
        }
    });
    time("remove + query", CHANGES, || {
        for entity in &spawned {
            store.remove(entity.get_entity().entity_id);
            black_box(
                store
                    .query(around(entity.get_entity().pos.load(), 1.0))
                    .count(),
            );
        }
    });
    time("spawn + load, remove + load", CHANGES, || {
        for entity in &spawned {
            store.insert(entity.clone());
            black_box(store.load().len());
            store.remove(entity.get_entity().entity_id);
            black_box(store.load().len());
        }
    });
    for radius in [1.0, 16.0, 64.0] {
        let areas: Vec<_> = (0..QUERIES)
            .map(|_| around(position(&mut random), radius))
            .collect();
        time(&format!("box query, radius {radius}"), QUERIES, || {
            for area in &areas {
                black_box(store.query(*area).count());
            }
        });
    }
    let steps: Vec<_> = (0..QUERIES)
        .map(|_| Vector3::new(random.random_range(-1.0..1.0), 0.0, 0.0))
        .collect();
    time("move", QUERIES, || {
        for (entity, step) in entities.iter().cycle().zip(&steps) {
            let bounds = &entity.get_entity().bounding_box;
            bounds.store(bounds.load().shift(*step));
        }
    });
    let sections: Vec<_> = (-4..4).flat_map(|x| (-4..0).map(move |z| (x, z))).collect();
    time("in_sections, half of the entities", 1_000, || {
        for _ in 0..1_000 {
            black_box(store.in_sections(&sections).len());
        }
    });
    // Each thread keeps to its own quarter.
    time(
        "spawn + move + query + remove, 4 threads",
        THREADS * CHANGES,
        || {
            std::thread::scope(|scope| {
                for spawned in spawned.chunks(CHANGES / THREADS) {
                    scope.spawn(move || {
                        for _ in 0..THREADS {
                            for entity in spawned {
                                let base = entity.get_entity();
                                store.insert(entity.clone());
                                let bounds = base.bounding_box.load();
                                base.bounding_box
                                    .store(bounds.shift(Vector3::new(1.0, 0.0, 0.0)));
                                black_box(store.query(around(base.pos.load(), 1.0)).count());
                                store.remove(base.entity_id);
                            }
                        }
                    });
                }
            });
        },
    );
    world.level.shutdown().await;
    Ok(())
}
