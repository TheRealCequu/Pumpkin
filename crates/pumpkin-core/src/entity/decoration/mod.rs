pub mod armor_stand;
pub mod cushion;
pub mod display;
pub mod end_crystal;
pub mod item_frame;
pub mod leash_knot;
pub mod mannequin;
pub mod painting;

fn attachment_ignores_explosion(
    explosion: &crate::world::Explosion<'_>,
    world: &crate::world::World,
) -> bool {
    explosion
        .source()
        .is_some_and(|source| source.get_entity().is_in_water())
        || !explosion.should_affect_blocklike_entities(world)
}

use super::{Entity, EntityBase, EntityBehavior, player::Player};
use crate::block::blocks::redstone::is_diode;
use crate::plugin::api::events::hanging::HangingBreakCause;
use crate::world::{World, game_event::GameEventContext};
use crossbeam::atomic::AtomicCell;
use pumpkin_data::damage::DamageType;
use pumpkin_data::game_event::GameEvent;
use pumpkin_data::tag::{self, Taggable};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, OnceLock};

pub(crate) struct LastDamage {
    pub(crate) cause: Option<Arc<dyn EntityBase>>,
    pub(crate) time: i64,
}

/// What breaks as soon as the block that it is attached to is gone.
trait BlockAttached: EntityBase {
    /// Vanilla `BlockAttachedEntity.CHECK_INTERVAL`.
    const CHECK_INTERVAL: i32 = 100;

    fn last_damage(&self) -> &OnceLock<LastDamage>;
    fn ticks_since_last_check(&self) -> &AtomicI32;
    fn survives(&self, world: &World) -> bool;
    /// Vanilla `BlockAttachedEntity.dropItem`, after it broke.
    fn drop_broken(&self, caused_by: Option<&dyn EntityBase>);

    fn check_survival(&self)
    where
        Self: Sized,
    {
        let ticks = self.ticks_since_last_check();
        if ticks.fetch_add(1, Ordering::Relaxed) < Self::CHECK_INTERVAL {
            return;
        }
        ticks.store(0, Ordering::Relaxed);
        let entity = self.get_entity();
        let world = entity.world.load_full();
        if entity.is_removed() || self.survives(&world) {
            return;
        }
        let cause = if world.get_block_state(&entity.block_pos.load()).is_air() {
            HangingBreakCause::Physics
        } else {
            HangingBreakCause::Obstruction
        };
        if world.may_break_hanging(self, cause, None, None, None) && world.discard_entity(self) {
            self.drop_broken(None);
        }
    }

    /// Vanilla `BlockAttachedEntity.move`: it breaks instead.
    fn break_by_move(&self)
    where
        Self: Sized,
    {
        let world = self.get_entity().world.load_full();
        if self.get_entity().is_removed()
            || !world.may_break_hanging(self, HangingBreakCause::Physics, None, None, None)
        {
            return;
        }
        if world.discard_entity(self) {
            self.emit_death();
            self.drop_broken(None);
        }
    }

    fn emit_death(&self)
    where
        Self: Sized,
    {
        let entity = self.get_entity();
        entity.world.load().emit_game_event_with_context(
            GameEvent::EntityDie.name(),
            entity.pos.load(),
            &GameEventContext::new(Some(self), None),
        );
    }

    fn hurt_attached(
        &self,
        damage_type: DamageType,
        source: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
    ) -> bool
    where
        Self: Sized,
    {
        let entity = self.get_entity();
        if entity.is_invulnerable_to(&damage_type, cause) || mob_damage_blocked(entity, cause) {
            return false;
        }
        if entity.is_removed() {
            return true;
        }
        if entity.world.load_full().may_break_hanging(
            self,
            break_cause(&damage_type, source),
            Some(damage_type),
            source,
            cause,
        ) && kill_with_damage(self, self.last_damage(), cause)
        {
            self.drop_broken(cause);
        }
        true
    }

    /// Vanilla `BlockAttachedEntity.skipAttackInteraction`. `position` is the block it hangs in.
    fn skip_attack(&self, player: &Player, position: &BlockPos) -> bool
    where
        Self: Sized,
    {
        player.world().is_in_spawn_protection(player, position)
            || self.damage_with_context(
                self,
                0.0,
                DamageType::PLAYER_ATTACK,
                None,
                Some(player),
                Some(player),
            )
    }
}

fn mob_damage_blocked(entity: &super::Entity, cause: Option<&dyn EntityBase>) -> bool {
    cause.is_some_and(|entity| entity.get_mob().is_some())
        && !entity
            .world
            .load()
            .level_info
            .load()
            .game_rules
            .mob_griefing
}

fn break_cause(damage_type: &DamageType, source: Option<&dyn EntityBase>) -> HangingBreakCause {
    if damage_type.has_tag(&tag::DamageType::MINECRAFT_IS_EXPLOSION) {
        HangingBreakCause::Explosion
    } else if source.is_some() {
        HangingBreakCause::Entity
    } else {
        HangingBreakCause::Default
    }
}

fn kill_with_damage(
    source: &dyn EntityBase,
    damage: &OnceLock<LastDamage>,
    cause: Option<&dyn EntityBase>,
) -> bool {
    let entity = source.get_entity();
    let world = entity.world.load_full();
    let context = GameEventContext::new(Some(source), None);
    // The victim is already the event source. A strong self-reference would keep it alive.
    let cause = cause.filter(|other| !std::ptr::eq(other.get_entity(), entity));
    let cause = GameEventContext::new(cause, None).captured_source;
    if entity.is_removed()
        || damage
            .set(LastDamage {
                cause,
                time: world.get_world_age(),
            })
            .is_err()
    {
        return false;
    }
    if !world.discard_entity(source) {
        return false;
    }
    world.emit_game_event_with_context(GameEvent::EntityDie.name(), entity.pos.load(), &context);
    true
}

use pumpkin_data::{BlockDirection, block_properties::Axis, entity::EntityType};
use pumpkin_util::math::boundingbox::BoundingBox;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;

/// Vanilla `HangingEntity`: half a pixel short of the block's center, against the wall.
const SHIFT_TO_BLOCK_WALL: f64 = 0.46875;

/// The offset of a hanging entity's position from the center of the block it hangs in
/// (vanilla `calculateBoundingBox`). A painting with an even width or height is shifted
/// half a block to its left or up; an item frame is one block in size.
fn hanging_offset(facing: BlockDirection, width: u32, height: u32) -> Vector3<f64> {
    let wall = facing.to_offset().to_f64() * -SHIFT_TO_BLOCK_WALL;
    let horizontal = if width.is_multiple_of(2) { 0.5 } else { 0.0 };
    let vertical = if height.is_multiple_of(2) { 0.5 } else { 0.0 };
    let left = if horizontal == 0.0 {
        Vector3::new(0.0, 0.0, 0.0)
    } else {
        facing.rotate_counter_clockwise().to_offset().to_f64() * horizontal
    };
    wall + left + Vector3::new(0.0, vertical, 0.0)
}

/// The position of a hanging entity that hangs in `block`, facing `facing`.
#[must_use]
pub fn hanging_position(
    block: BlockPos,
    facing: BlockDirection,
    width: u32,
    height: u32,
) -> Vector3<f64> {
    block.0.to_f64() + Vector3::new(0.5, 0.5, 0.5) + hanging_offset(facing, width, height)
}

/// The box of a hanging entity around its position, flat against the wall.
fn hanging_box(
    position: Vector3<f64>,
    facing: BlockDirection,
    (width, height): (f64, f64),
) -> BoundingBox {
    const DEPTH: f64 = 0.0625;
    let axis = facing.to_axis();
    BoundingBox::of_size(
        position,
        if axis == Axis::X { DEPTH } else { width },
        if axis == Axis::Y { DEPTH } else { height },
        if axis == Axis::Z { DEPTH } else { width },
    )
}

/// The width and height that a hanging entity is hit in (vanilla `calculateBoundingBox`).
struct HangingShape(AtomicCell<(f64, f64)>);

impl HangingShape {
    fn give_to(entity: &mut Entity, extent: (f64, f64)) -> Arc<Self> {
        let shape = Arc::new(Self(AtomicCell::new(extent)));
        entity.behavior = Some(shape.clone());
        Self::update(entity);
        shape
    }

    fn resize(&self, entity: &Entity, extent: (f64, f64)) {
        self.0.store(extent);
        Self::update(entity);
    }

    /// Vanilla `recalculateBoundingBox`, after the size or the direction has changed.
    fn update(entity: &Entity) {
        let dimensions = entity.entity_dimension.load();
        entity
            .bounding_box
            .store(entity.current_bounding_box(entity.pos.load(), &dimensions));
    }
}

impl EntityBehavior for HangingShape {
    fn bounding_box(&self, entity: &Entity, position: Vector3<f64>) -> Option<BoundingBox> {
        let facing = BlockDirection::from_index(entity.data.load(Ordering::Relaxed) as u8)?;
        Some(hanging_box(position, facing, self.0.load()))
    }
}

/// The space of an item frame or painting.
#[derive(Clone, Copy)]
struct Hanging {
    block: BlockPos,
    facing: BlockDirection,
    /// In blocks.
    size: (u32, u32),
    /// The width and height without the edge, vanilla `getPopBox`.
    extent: (f64, f64),
}

impl Hanging {
    const FRAME_EXTENT: (f64, f64) = (0.75, 0.75);

    fn of(entity: &dyn EntityBase) -> Option<Self> {
        let entity = entity.cast_any();
        if let Some(frame) = entity.downcast_ref::<item_frame::ItemFrameEntity>() {
            return Some(Self::frame(
                hanging_block(frame.get_entity().pos.load(), frame.get_facing(), 1, 1),
                frame.get_facing(),
            ));
        }
        let painting = entity.downcast_ref::<painting::PaintingEntity>()?;
        let variant = painting.variant();
        Some(Self::painting(
            painting.hanging_block(painting.entity.pos.load()),
            painting.facing(),
            variant.width(),
            variant.height(),
        ))
    }

    const fn frame(block: BlockPos, facing: BlockDirection) -> Self {
        Self {
            block,
            facing,
            size: (1, 1),
            extent: Self::FRAME_EXTENT,
        }
    }

    fn painting(block: BlockPos, facing: BlockDirection, width: u32, height: u32) -> Self {
        Self {
            block,
            facing,
            size: (width, height),
            extent: (f64::from(width), f64::from(height)),
        }
    }

    fn pop_box(&self) -> BoundingBox {
        let position = hanging_position(self.block, self.facing, self.size.0, self.size.1);
        hanging_box(position, self.facing, self.extent)
    }

    /// Vanilla `HangingEntity.survives`. `own` is left out where it looks for others.
    fn survives(&self, world: &World, own: Option<&Entity>) -> bool {
        /// Half of the largest painting.
        const MAX_OVERHANG: f64 = 2.0;
        let pop_box = self.pop_box();
        let behind = pop_box
            .shift(self.facing.to_offset().to_f64() * -0.5)
            .contract_all(1.0e-7);
        let (min, max) = (behind.min_block_pos(), behind.max_block_pos());
        // Blocks in chunks that are not loaded would count as air.
        if !world.has_chunks_at(min.0.x, min.0.z, max.0.x, max.0.z) {
            return true;
        }
        if !world.no_block_collision(pop_box) {
            return false;
        }
        let diodes_support = self.facing.is_horizontal();
        let supported = BlockPos::iterate(min, max).all(|position| {
            let (block, state) = world.get_block_and_state(&position);
            state.is_solid() || diodes_support && is_diode(block)
        });
        let is_painting = |kind: &'static EntityType| kind == &EntityType::PAINTING;
        let is_hanging = |kind: &'static EntityType| {
            is_painting(kind)
                || kind == &EntityType::ITEM_FRAME
                || kind == &EntityType::GLOW_ITEM_FRAME
        };
        let this_is_painting = self.extent.0 >= 1.0;
        supported
            && world
                .get_entities_of_type_at_box(&pop_box.expand_all(MAX_OVERHANG), is_hanging)
                .iter()
                .filter(|other| own.is_none_or(|own| own.entity_id != other.get_entity().entity_id))
                .filter_map(|other| Some((other, Self::of(other.as_ref())?)))
                .all(|(other, place)| {
                    let same_kind = this_is_painting && is_painting(other.get_entity().entity_type);
                    !(same_kind || place.facing == self.facing)
                        || !place.pop_box().intersects(&pop_box)
                })
    }
}

/// The block a hanging entity at `position` hangs in (vanilla `HangingEntity.pos`), the
/// inverse of [`hanging_position`].
#[must_use]
pub fn hanging_block(
    position: Vector3<f64>,
    facing: BlockDirection,
    width: u32,
    height: u32,
) -> BlockPos {
    BlockPos::floored_v(position - hanging_offset(facing, width, height))
}

/// Vanilla `BlockAttachedEntity.addAdditionalSaveData`.
fn write_block_pos(nbt: &mut NbtCompound, pos: BlockPos) {
    nbt.put(
        "block_pos",
        NbtTag::IntArray(vec![pos.0.x, pos.0.y, pos.0.z]),
    );
}

/// Vanilla `BlockAttachedEntity.setPos` for an entity that hangs: it takes its place in the block.
pub(crate) fn hang_in_block(entity: &dyn EntityBase) {
    let Some(Hanging { facing, size, .. }) = Hanging::of(entity) else {
        return;
    };
    let entity = entity.get_entity();
    let block = BlockPos::floored_v(entity.pos.load());
    entity.set_pos(hanging_position(block, facing, size.0, size.1));
}

/// Vanilla `BlockAttachedEntity.readAdditionalSaveData`: it takes its place in the saved block, or
/// in the one that it was put into.
fn read_place(entity: &Entity, nbt: &NbtCompound, facing: BlockDirection, width: u32, height: u32) {
    const MAX_DISTANCE: f64 = 16.0;
    let position = entity.pos.load();
    let around = BlockPos::floored_v(position);
    let block = nbt
        .get_int_array("block_pos")
        .and_then(|saved| match *saved {
            [x, y, z] => Some(BlockPos::new(x, y, z)),
            _ => None,
        })
        .filter(|saved| {
            saved.0.to_f64().squared_distance_to_vec(&around.0.to_f64())
                < MAX_DISTANCE * MAX_DISTANCE
        })
        .unwrap_or(around);
    entity.set_pos(hanging_position(block, facing, width, height));
}

#[cfg(test)]
mod tests {
    use super::{hang_in_block, hanging_block, hanging_position};
    use crate::entity::{ai::test_support::world_in_dimension, r#type::load_entity};
    use pumpkin_data::{BlockDirection, dimension::Dimension, entity::EntityType};
    use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
    use pumpkin_util::math::vector3::Vector3;
    use pumpkin_util::math::{boundingbox::BoundingBox, position::BlockPos};

    #[test]
    fn hanging_block_inverts_hanging_position() {
        let block = BlockPos(Vector3::new(10, 64, -20));
        for facing in [
            BlockDirection::North,
            BlockDirection::South,
            BlockDirection::West,
            BlockDirection::East,
        ] {
            for width in 1..=4 {
                for height in 1..=4 {
                    let position = hanging_position(block, facing, width, height);
                    assert_eq!(
                        hanging_block(position, facing, width, height),
                        block,
                        "{facing:?} {width}x{height}"
                    );
                }
            }
        }
        for facing in [BlockDirection::Up, BlockDirection::Down] {
            let position = hanging_position(block, facing, 1, 1);
            assert_eq!(hanging_block(position, facing, 1, 1), block);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_loaded_frame_hangs_in_its_block() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let world = world_in_dimension(&folder, Dimension::OVERWORLD.clone());
        let near = Vector3::new(10.5, 64.0, -19.5);
        let load = |saved: Option<i32>| {
            let mut nbt = NbtCompound::new();
            nbt.put_byte("Facing", 5);
            if let Some(x) = saved {
                nbt.put("block_pos", NbtTag::IntArray(vec![x, 64, -20]));
            }
            load_entity(&EntityType::ITEM_FRAME, near, &nbt, &world)
        };
        for (saved, x) in [(None, 10.03125), (Some(11), 11.03125), (Some(99), 10.03125)] {
            let frame = load(saved);
            let place = Vector3::new(x, 64.5, -19.5);
            assert_eq!(frame.get_entity().pos.load(), place, "{saved:?}");
            let half = Vector3::new(0.03125, 0.375, 0.375);
            let hit_in = frame.get_entity().bounding_box.load();
            assert_eq!((hit_in.min, hit_in.max), (place - half, place + half));
        }
        let frame = load(None);
        frame.get_entity().set_pos(near);
        hang_in_block(frame.as_ref());
        assert_eq!(frame.get_entity().pos.load().x, 10.03125);
        Ok(())
    }

    /// Vanilla: a 2x2 painting facing north sits half a block left and up of its block.
    #[test]
    fn even_sized_painting_sits_off_its_block_center() {
        let block = BlockPos(Vector3::new(10, 64, 19));
        let position = hanging_position(block, BlockDirection::North, 2, 2);
        assert_eq!(position.x, 10.0);
        assert_eq!(position.y, 65.0);
        assert!((position.z - 19.96875).abs() < 1e-9);
        // The client's `BlockPos.containing` of that position would be a different block,
        // which is why the block itself is sent.
        assert_ne!(BlockPos::floored_v(position), block);
    }
}
