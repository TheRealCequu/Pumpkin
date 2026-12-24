use crate::entity::projectile::owner::ProjectileOwner;
use crate::entity::projectile::{ProjectileHit, compute_margin};
use crate::plugin::api::events::entity::potion_splash::{PotionSplashEvent, SplashHit};
use pumpkin_data::entity::EntityType;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

use crate::{
    entity::{Entity, EntityBase, projectile::ThrownItemEntity},
    server::Server,
    world::World,
};
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::world::WorldEvent;
use pumpkin_data::{Block, BlockId};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_protocol::java::client::play::CWorldEvent;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::math::{boundingbox::BoundingBox, vector2::Vector2};
use pumpkin_util::math::{position::BlockPos, vector2::to_chunk_pos};
use pumpkin_world::world::BlockFlags;

const GRAVITY: f64 = 0.05;

pub struct SplashPotionEntity {
    pub thrown: ThrownItemEntity,
    pub item_stack: RwLock<ItemStack>,
}

impl SplashPotionEntity {
    /// Vanilla `ThrownSplashPotion.onHitAsPotion`: who the potion works on and how strong, `None`
    /// if the plugins are against it.
    fn affected(
        &self,
        world: &Arc<World>,
        hit: &ProjectileHit,
        stack: &ItemStack,
    ) -> Option<Vec<(Arc<dyn EntityBase>, f64)>> {
        let hit_pos = hit.hit_pos();
        let potion = self.get_entity();
        let potion_box = potion
            .bounding_box
            .load()
            .shift(hit_pos.sub(&potion.pos.load()));
        let margin = compute_margin(potion);
        let mut affected: Vec<(Arc<dyn EntityBase>, f64)> = Vec::new();
        for candidate in world.get_all_at_box(&potion_box.expand(4.0, 2.0, 4.0)) {
            let base = candidate.get_entity();
            if candidate.get_living_entity().is_none()
                || candidate.is_spectator()
                || base.entity_type == &EntityType::ARMOR_STAND
            {
                continue;
            }
            let distance =
                potion_box.squared_distance(&base.bounding_box.load().expand_all(margin));
            if distance < 16.0 {
                affected.push((candidate, 1.0 - distance.sqrt() / 4.0));
            }
        }

        let event = world.plugin_event(|| {
            PotionSplashEvent::new(
                potion.entity_id,
                BlockPos::floored_v(hit_pos),
                stack.item.registry_key.to_string(),
                affected
                    .iter()
                    .map(|(entity, _)| entity.get_entity().entity_id)
                    .collect(),
                affected.iter().map(|(_, intensity)| *intensity).collect(),
                Some(SplashHit::from(hit)),
            )
        });
        let Some(event) = event else {
            return Some(affected);
        };
        (!event.cancelled).then(|| {
            event
                .affected_entities
                .iter()
                .zip(event.intensities)
                .filter_map(|(id, intensity)| Some((world.get_entity_by_id(*id)?, intensity)))
                .collect()
        })
    }

    pub fn new(entity: Entity) -> Self {
        entity.set_velocity(Vector3::new(0.0, 0.1, 0.0));
        let thrown = ThrownItemEntity {
            entity,
            owner: ProjectileOwner::none(),
            gravity: GRAVITY,
        };

        Self {
            thrown,
            item_stack: RwLock::new(ItemStack::new(1, &pumpkin_data::item::Item::SPLASH_POTION)),
        }
    }

    pub fn new_shot(entity: Entity, shooter: &Entity) -> Self {
        let thrown = ThrownItemEntity::new(entity, shooter, GRAVITY);
        thrown.entity.set_velocity(Vector3::new(0.0, 0.1, 0.0));
        Self {
            thrown,
            item_stack: RwLock::new(ItemStack::new(1, &pumpkin_data::item::Item::SPLASH_POTION)),
        }
    }

    pub fn set_item_stack(&self, item_stack: ItemStack) {
        let mut write = self
            .item_stack
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *write = item_stack;
    }
}

/// Vanilla `ThrowableItemProjectile.addAdditionalSaveData`
pub(crate) fn write_item(item: &RwLock<ItemStack>, nbt: &mut NbtCompound) {
    let item = item
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(item) = item.to_nbt() {
        nbt.put_compound("Item", item);
    }
}

pub(crate) fn read_item(nbt: &NbtCompound) -> Option<ItemStack> {
    nbt.get_compound("Item")
        .and_then(ItemStack::read_item_stack)
}

const SPLASH_RANGE_SQ: f64 = 16.0;

/// The break sound is its own world event, separate from the particles, and a silent potion skips it.
pub(crate) fn play_break_sound(
    entity: &Entity,
    world: &World,
    has_instant: bool,
    block_pos: BlockPos,
) {
    if entity.silent.load(Ordering::Relaxed) {
        return;
    }
    let sound = if has_instant {
        WorldEvent::SoundInstantPotionSplash
    } else {
        WorldEvent::SoundSpellPotionSplash
    };
    world.sync_world_event(sound, block_pos, 0);
}

fn is_water_potion(stack: &ItemStack) -> bool {
    stack
        .get_data_component::<pumpkin_data::data_component_impl::PotionContentsImpl>()
        .and_then(|pc| pc.potion_id)
        == Some(pumpkin_data::potion::Potion::WATER.id as i32)
}

fn potion_has_tag(stack: &ItemStack, tag: pumpkin_data::tag::Tag) -> bool {
    let (names, ids) = tag;
    stack
        .get_data_component::<pumpkin_data::data_component_impl::PotionContentsImpl>()
        .and_then(|contents| contents.potion_id)
        .and_then(|id| u8::try_from(id).ok())
        .and_then(pumpkin_data::potion::Potion::from_id)
        .is_some_and(|potion| names.contains(&potion.name) || ids.contains(&u16::from(potion.id)))
}

pub(crate) fn hurts_water_sensitive_entities(stack: &ItemStack) -> bool {
    potion_has_tag(
        stack,
        pumpkin_data::tag::Potion::MINECRAFT_HURTS_WATER_SENSITIVE_ENTITIES,
    )
}

fn rehydrates_axolotls(stack: &ItemStack) -> bool {
    potion_has_tag(
        stack,
        pumpkin_data::tag::Potion::MINECRAFT_REHYDRATES_AXOLOTLS,
    )
}

pub(crate) fn rehydrate_axolotls_around(
    world: &Arc<crate::world::World>,
    stack: &ItemStack,
    search_box: &BoundingBox,
) {
    if !rehydrates_axolotls(stack) {
        return;
    }
    for entity in world.get_all_at_box(search_box) {
        if let Some(axolotl) = entity
            .cast_any()
            .downcast_ref::<crate::entity::passive::axolotl::AxolotlEntity>()
        {
            axolotl.rehydrate();
        }
    }
}

/// Extinguishes fire (including soul fire) at the hit position and its four horizontal neighbors.
fn extinguish_fire(potion: &Entity, world: &Arc<crate::world::World>, hit_pos: Vector3<f64>) {
    let air_state_id = Block::AIR.default_state.id;

    let neighbors = [
        hit_pos,
        Vector3::new(hit_pos.x + 1.0, hit_pos.y, hit_pos.z),
        Vector3::new(hit_pos.x - 1.0, hit_pos.y, hit_pos.z),
        Vector3::new(hit_pos.x, hit_pos.y, hit_pos.z + 1.0),
        Vector3::new(hit_pos.x, hit_pos.y, hit_pos.z - 1.0),
    ];

    for p in neighbors {
        let pos = BlockPos(Vector3::new(
            p.x.floor() as i32,
            p.y.floor() as i32,
            p.z.floor() as i32,
        ));
        let state_id = world.get_block_state_id(&pos);
        let raw_block_id = state_id.to_block_id();
        if (raw_block_id == BlockId::FIRE || raw_block_id == BlockId::SOUL_FIRE)
            && world.entity_may_change_block(potion, &pos, air_state_id)
        {
            world.set_block_state(&pos, air_state_id, BlockFlags::NOTIFY_ALL);
        }
    }
}

/// Hurts water sensitive entities and puts out burning ones within splash range.
pub(crate) fn affect_entities_around(
    potion: &dyn EntityBase,
    world: &Arc<crate::world::World>,
    stack: &ItemStack,
    owner: Option<&dyn EntityBase>,
) {
    let hurts_water_sensitive = hurts_water_sensitive_entities(stack);
    let extinguishes = potion_has_tag(
        stack,
        pumpkin_data::tag::Potion::MINECRAFT_EXTINGUISHES_ENTITIES,
    );
    if !hurts_water_sensitive && !extinguishes {
        return;
    }
    let potion_entity = potion.get_entity();
    let potion_pos = potion_entity.pos.load();
    let search_box = potion_entity.bounding_box.load().expand(4.0, 2.0, 4.0);
    for entity in world.get_all_at_box(&search_box) {
        if entity.get_living_entity().is_none()
            || !(entity.is_sensitive_to_water() || entity.is_on_fire())
            || entity
                .get_entity()
                .pos
                .load()
                .squared_distance_to_vec(&potion_pos)
                >= SPLASH_RANGE_SQ
        {
            continue;
        }
        if hurts_water_sensitive && entity.is_sensitive_to_water() {
            entity.damage_with_context(
                entity.as_ref(),
                1.0,
                pumpkin_data::damage::DamageType::INDIRECT_MAGIC,
                None,
                Some(potion),
                owner,
            );
        }
        // Health counts, so a target the water just killed isn't put out.
        if extinguishes
            && entity.is_on_fire()
            && entity
                .get_living_entity()
                .is_some_and(crate::entity::living::LivingEntity::is_alive)
        {
            entity.extinguish_fire();
        }
    }
}

pub(crate) fn extinguish_fire_if_water_potion(
    potion: &Entity,
    world: &Arc<crate::world::World>,
    hit_pos: Vector3<f64>,
    stack: &ItemStack,
) {
    if is_water_potion(stack) {
        extinguish_fire(potion, world, hit_pos);
    }
}

impl EntityBase for SplashPotionEntity {
    fn hurt_knockback_direction(&self, hurt: &Entity) -> Option<(f64, f64)> {
        super::knockback_away_from(self.get_entity(), hurt)
    }

    fn get_projectile_owner(&self) -> Option<&ProjectileOwner> {
        Some(&self.thrown.owner)
    }

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        write_item(&self.item_stack, nbt);
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        if let Some(item) = read_item(nbt) {
            self.set_item_stack(item);
        }
    }

    fn init_data_tracker(&self) {
        let entity = self.get_entity();
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Sync the item stack
        entity.set_synced_data(
            pumpkin_data::tracked_data::splash_potion::ITEM_STACK,
            pumpkin_protocol::codec::item_stack_seralizer::ItemStackSerializer::from(stack.clone()),
        );
    }

    fn tick(&self, caller: &dyn EntityBase, server: &Server) {
        self.thrown.process_tick(caller, server);
    }

    fn get_entity(&self) -> &Entity {
        self.thrown.get_entity()
    }

    fn get_living_entity(&self) -> Option<&crate::entity::living::LivingEntity> {
        None
    }
    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }

    #[allow(clippy::too_many_lines)]
    fn on_hit(&self, hit: crate::entity::projectile::ProjectileHit) {
        let world = self.get_entity().world.load();
        let hit_pos = hit.hit_pos();

        // Extinguish fire if it's a water potion
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        extinguish_fire_if_water_potion(self.get_entity(), &world, hit_pos, &stack);

        let search_box = self.get_entity().bounding_box.load().expand(4.0, 2.0, 4.0);
        let Some(affected) = self.affected(&world, &hit, &stack) else {
            rehydrate_axolotls_around(&world, &stack, &search_box);
            let owner = self.thrown.owner.get(&world);
            affect_entities_around(self, &world, &stack, owner.as_deref());
            return;
        };

        // Send impact entity status (plays break particles)
        world.send_entity_status(
            self.get_entity(),
            pumpkin_data::entity::EntityStatus::Death,
            pumpkin_protocol::bedrock::server::actor_event::ActorEventID::Death,
        );

        let effects = crate::item::potion::PotionContents::read_potion_effects(&stack);

        // Calculate color: custom_color if present, else blend of effects, else default water color
        let mut color = 0x385dc6; // default water-like color
        if let Some(pc) =
            stack.get_data_component::<pumpkin_data::data_component_impl::PotionContentsImpl>()
        {
            if let Some(c) = pc.custom_color {
                color = c;
            } else if !effects.is_empty() {
                let mut r_sum = 0.0;
                let mut g_sum = 0.0;
                let mut b_sum = 0.0;
                let count = effects.len() as f32;
                for (eff, _, _, _, _, _) in &effects {
                    let c = eff.color;
                    r_sum += ((c >> 16) & 0xFF) as f32;
                    g_sum += ((c >> 8) & 0xFF) as f32;
                    b_sum += (c & 0xFF) as f32;
                }
                let r = (r_sum / count) as i32;
                let g = (g_sum / count) as i32;
                let b = (b_sum / count) as i32;
                color = (r << 16) | (g << 8) | b;
            }
        } else if !effects.is_empty() {
            let mut r_sum = 0.0;
            let mut g_sum = 0.0;
            let mut b_sum = 0.0;
            let count = effects.len() as f32;
            for (eff, _, _, _, _, _) in &effects {
                let c = eff.color;
                r_sum += ((c >> 16) & 0xFF) as f32;
                g_sum += ((c >> 8) & 0xFF) as f32;
                b_sum += (c & 0xFF) as f32;
            }
            let r = (r_sum / count) as i32;
            let g = (g_sum / count) as i32;
            let b = (b_sum / count) as i32;
            color = (r << 16) | (g << 8) | b;
        }

        // Play splash particles
        let has_instant = effects.iter().any(|(e, _, _, _, _, _)| {
            e.id == pumpkin_data::effect::StatusEffect::INSTANT_DAMAGE.id
                || e.id == pumpkin_data::effect::StatusEffect::INSTANT_HEALTH.id
        });
        let event_id = if has_instant { 2007 } else { 2002 };

        // Convert hit_pos to BlockPos
        let block_pos = BlockPos(Vector3::new(
            hit_pos.x.floor() as i32,
            hit_pos.y.floor() as i32,
            hit_pos.z.floor() as i32,
        ));
        world.broadcast_to_chunk(
            to_chunk_pos(&Vector2::new(block_pos.0.x, block_pos.0.z)),
            &CWorldEvent::new(event_id, block_pos, color, false),
        );
        play_break_sound(self.get_entity(), &world, has_instant, block_pos);

        rehydrate_axolotls_around(&world, &stack, &search_box);
        let owner = self.thrown.owner.get(&world);
        affect_entities_around(self, &world, &stack, owner.as_deref());

        // If no effects, just splash (like water bottles)
        if effects.is_empty() {
            return;
        }

        let owner = self.thrown.owner.get(&world);
        let effect_source: &dyn crate::entity::EntityBase = owner.as_deref().unwrap_or(self);
        for (cand, scale) in affected {
            if let Some(living) = cand.get_living_entity() {
                crate::item::potion::PotionContents::apply_effects_to(
                    living,
                    effects.clone(),
                    scale as f32,
                    crate::item::potion::PotionApplicationSource::Splash,
                    Some(crate::entity::living::EffectSource {
                        direct: self,
                        owner: owner.as_deref(),
                    }),
                    Some(effect_source),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use pumpkin_data::{
        data_component::DataComponent, data_component_impl::PotionContentsImpl, entity::EntityType,
        item::Item, potion::Potion,
    };

    use super::*;
    use crate::entity::{ai::test_support::world, passive::axolotl::AxolotlEntity};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn potion_stack(potion: &Potion) -> ItemStack {
        ItemStack::new_with_component(
            1,
            &Item::SPLASH_POTION,
            vec![(
                DataComponent::PotionContents,
                Some(Box::new(PotionContentsImpl {
                    potion_id: Some(i32::from(potion.id)),
                    custom_color: None,
                    custom_effects: Vec::new(),
                    custom_name: None,
                }) as Box<_>),
            )],
        )
    }

    fn axolotl_at(world: &Arc<crate::world::World>, x: f64, y: f64) -> Arc<AxolotlEntity> {
        let axolotl = AxolotlEntity::new(Entity::new(
            world.clone(),
            Vector3::new(x, y, 0.0),
            &EntityType::AXOLOTL,
        ));
        axolotl
            .get_entity()
            .air_supply
            .store(100, Ordering::Relaxed);
        world.spawn_entity(axolotl.clone());
        axolotl
    }

    #[tokio::test]
    async fn a_thrown_water_potion_rehydrates_the_axolotls_it_lands_next_to() -> TestResult {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let throw = |stack: ItemStack| {
            let potion = SplashPotionEntity::new(Entity::new(
                world.clone(),
                Vector3::new(0.0, 64.0, 0.0),
                &EntityType::SPLASH_POTION,
            ));
            *potion
                .item_stack
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = stack;
            potion.on_hit(crate::entity::projectile::ProjectileHit::Block {
                pos: BlockPos(Vector3::new(0, 63, 0)),
                face: pumpkin_data::BlockDirection::Up,
                hit_pos: Vector3::new(0.0, 64.0, 0.0),
                normal: Vector3::new(0.0, 1.0, 0.0),
                world_border: false,
            });
        };
        let air =
            |axolotl: &Arc<AxolotlEntity>| axolotl.get_entity().air_supply.load(Ordering::Relaxed);
        let near = axolotl_at(&world, 2.0, 64.0);
        let far = axolotl_at(&world, 9.0, 64.0);

        throw(potion_stack(&Potion::AWKWARD));
        let awkward = (air(&near), air(&far));
        throw(potion_stack(&Potion::WATER));
        let water = (air(&near), air(&far));
        near.get_entity().air_supply.store(100, Ordering::Relaxed);
        let lingering = super::super::lingering_potion::LingeringPotionEntity::new(Entity::new(
            world.clone(),
            Vector3::new(0.0, 64.0, 0.0),
            &EntityType::LINGERING_POTION,
        ));
        lingering.set_item_stack(potion_stack(&Potion::WATER));
        lingering.on_hit(crate::entity::projectile::ProjectileHit::Block {
            pos: BlockPos(Vector3::new(0, 63, 0)),
            face: pumpkin_data::BlockDirection::Up,
            hit_pos: Vector3::new(0.0, 64.0, 0.0),
            normal: Vector3::new(0.0, 1.0, 0.0),
            world_border: false,
        });
        let lingering_water = (air(&near), air(&far));
        world.level.shutdown().await;

        assert_eq!(awkward, (100, 100));
        assert_eq!(water, (1900, 100));
        assert_eq!(lingering_water, (1900, 100));
        Ok(())
    }
}
