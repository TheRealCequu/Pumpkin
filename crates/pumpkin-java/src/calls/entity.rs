//! Entities. Everything that is saved with one goes through its NBT, so a kind of entity needs
//! no calls of its own.

use std::sync::{Arc, Mutex, atomic::Ordering::Relaxed};

use pumpkin_core::{
    entity::{
        Entity, EntityBase,
        attributes::{
            AttributeInstance, Modifier, ModifierOperation, send_attribute_updates_for_living,
        },
        item::ItemEntity,
        lightning::LightningBoltEntity,
        living::LivingEntity,
        mob::Mob,
        passive::tamable::TamableAnimal,
        player::Player,
        tnt::TNTEntity,
        r#type::{from_type, init_loaded_data_tracker},
    },
    plugin::{
        entity::{
            creature_spawn::CreatureSpawnReason, entity_potion_effect::EffectCause,
            entity_regain_health::HealReason,
        },
        player::player_teleport::TeleportCause,
    },
    world::World,
};
use pumpkin_data::item_stack::keep_unread_aside;
use pumpkin_data::{
    attributes::Attributes,
    damage::DamageType,
    effect::StatusEffect,
    entity::{EntityPose, EntityType},
    item_stack::MAX_NBT_COUNT,
    potion::Effect,
};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::java::client::play::{CEntityStatus, CHurtAnimation};
use pumpkin_util::{
    Hand,
    math::{boundingbox::BoundingBox, position::BlockPos, vector2::Vector2, vector3::Vector3},
    text::TextComponent,
};

use tracing::debug;
use uuid::Uuid;

use super::{id, nbt};
use crate::{
    host::{
        access::{
            Access, Claim, claim_chunk, claim_entity, claim_world, find_spawning,
            find_spawning_by_id,
        },
        ffi::CallResult,
        lock, players,
    },
    proto::patchbukkit::{
        common,
        entity::{
            self, AttributeModifier, EntityData, EntityState, EntityStates, LivingState, Success,
            animate_entity_request::What as Animation, entity_query::What,
        },
    },
};

/// Where an entity is belongs to its region. Saved data must not bring an old place back.
const PLACEMENT: [&str; 4] = ["Pos", "Motion", "Rotation", "Passengers"];

/// What a player shares with all other living entities.
const PLAYER_KEYS: [&str; 24] = [
    "AbsorptionAmount",
    "Air",
    "CustomName",
    "CustomNameVisible",
    "FallFlying",
    "Fire",
    "Glowing",
    "HasVisualFire",
    "Health",
    "Invulnerable",
    "Motion",
    "NoGravity",
    "OnGround",
    "PortalCooldown",
    "Pos",
    "Rotation",
    "Silent",
    "Tags",
    "TicksFrozen",
    "UUID",
    "active_effects",
    "data",
    "fall_distance",
    "last_hurt_by_mob",
];

/// In the order of Minecraft's `Pose`.
const POSES: [EntityPose; 18] = [
    EntityPose::Standing,
    EntityPose::FallFlying,
    EntityPose::Sleeping,
    EntityPose::Swimming,
    EntityPose::SpinAttack,
    EntityPose::Crouching,
    EntityPose::LongJumping,
    EntityPose::Dying,
    EntityPose::Croaking,
    EntityPose::UsingTongue,
    EntityPose::Sitting,
    EntityPose::Roaring,
    EntityPose::Sniffing,
    EntityPose::Emerging,
    EntityPose::Digging,
    EntityPose::Sliding,
    EntityPose::Shooting,
    EntityPose::Inhaling,
];

/// The entities that Java adds right now. Paper has fired their events already.
static JAVA_SPAWNS: Mutex<Vec<Uuid>> = Mutex::new(Vec::new());

pub fn spawns_for_java(entity: Uuid) -> bool {
    lock(&JAVA_SPAWNS).contains(&entity)
}

pub fn spawn_entity(request: entity::SpawnEntityRequest) -> CallResult<entity::SpawnedEntity> {
    let data = request.data.ok_or("the entity has no data")?;
    let uuid = id(data.uuid.as_ref())?;
    let position = finite(request.position)?;
    let world = claim_place(request.world.as_ref(), position)?;
    let name = &request.r#type;
    let entity_type = EntityType::from_name(name.strip_prefix("minecraft:").unwrap_or(name))
        .ok_or_else(|| format!("there is no entity {name}"))?;
    let reason = CreatureSpawnReason::from_name(&request.reason.to_ascii_lowercase())
        .unwrap_or(CreatureSpawnReason::Default);
    let entity = from_type(entity_type, position, &world, uuid);
    change(&entity, data, true)?;
    if let Some(bolt) = entity.cast_any().downcast_ref::<LightningBoltEntity>() {
        bolt.set_visual_only(request.visual_only);
    }

    lock(&JAVA_SPAWNS).push(uuid);
    let spawned = world.spawn_entity_as_is(Arc::clone(&entity), reason);
    lock(&JAVA_SPAWNS).retain(|other| *other != uuid);
    Ok(entity::SpawnedEntity {
        entity: spawned.then(|| state(entity.as_ref())),
    })
}

/// Also far above and below the blocks of the world.
fn claim_place(world: Option<&common::Uuid>, position: Vector3<f64>) -> CallResult<Claim<World>> {
    let chunk = BlockPos::floored_v(position).chunk_position();
    claim_chunk(id(world)?, chunk, Access::Write)
}

fn write(entity: Option<&common::Uuid>) -> CallResult<Claim<dyn EntityBase>> {
    claim_entity(id(entity)?, Access::Write)
}

fn living(entity: &Arc<dyn EntityBase>) -> CallResult<&LivingEntity> {
    entity.get_living_entity().ok_or_else(|| {
        let kind = entity.get_entity().entity_type.resource_name;
        format!("an entity of the type {kind} does not live").into()
    })
}

pub const fn vector(vector: Vector3<f64>) -> common::Vec3 {
    common::Vec3 {
        x: vector.x,
        y: vector.y,
        z: vector.z,
    }
}

/// A place or a speed. One that is no number would spread through the whole world.
fn finite(vector: Option<common::Vec3>) -> CallResult<Vector3<f64>> {
    let vector = vector.ok_or("a vector is missing")?;
    let vector = Vector3::new(vector.x, vector.y, vector.z);
    if vector.is_finite() {
        Ok(vector)
    } else {
        Err("a vector is not finite".into())
    }
}

pub fn state(entity: &dyn EntityBase) -> EntityState {
    let base = entity.get_entity();
    let bounds = base.bounding_box.load();
    let passengers = lock(&base.passengers)
        .iter()
        .map(|passenger| passenger.get_entity().entity_uuid.into())
        .collect();
    EntityState {
        uuid: Some(base.entity_uuid.into()),
        id: base.entity_id,
        r#type: format!("minecraft:{}", base.entity_type.resource_name),
        world: Some(base.world.load().uuid.into()),
        position: Some(vector(base.pos.load())),
        velocity: Some(vector(base.velocity.load())),
        yaw: base.yaw.load(),
        pitch: base.pitch.load(),
        head_yaw: base.head_yaw.load(),
        r#box: Some(entity::Box {
            min: Some(vector(bounds.min)),
            max: Some(vector(bounds.max)),
        }),
        on_ground: base.on_ground.load(Relaxed),
        in_water: base.touching_water.load(Relaxed),
        in_lava: base.touching_lava.load(Relaxed),
        pose: base.pose.load() as i32,
        sneaking: base.is_sneaking(),
        swimming: base.is_swimming(),
        invisible: base.invisible.load(Relaxed),
        gliding: base.is_fall_flying(),
        passengers,
        vehicle: base
            .get_vehicle()
            .map(|vehicle| vehicle.get_entity().entity_uuid.into()),
        ticks_lived: base.tick_count.load(Relaxed),
        living: entity
            .get_living_entity()
            .map(|living| living_state(entity, living)),
        target: entity
            .get_mob()
            .and_then(|mob| mob.get_mob_entity().get_target())
            .map(|target| target.get_entity().entity_uuid.into()),
        origin: base.origin.get().map(|(_, position)| vector(*position)),
        origin_world: base.origin.get().map(|(world, _)| (*world).into()),
        projectile_owner: entity
            .get_projectile_owner()
            .and_then(|owner| owner.uuid())
            .map(Into::into),
        shot_by_block: base
            .shot_by_block
            .load()
            .map(|block| vector(block.to_f64())),
        fire_ticks: base.fire_ticks.load(Relaxed),
        air: base.air_supply.load(Relaxed),
        fuse: tnt(entity).map_or(0, |tnt| tnt.fuse().cast_signed()),
        tame: entity
            .get_mob()
            .and_then(Mob::as_tamable)
            .is_some_and(TamableAnimal::is_tame),
    }
}

fn tnt(entity: &dyn EntityBase) -> Option<&TNTEntity> {
    entity.cast_any().downcast_ref()
}

fn living_state(entity: &dyn EntityBase, living: &LivingEntity) -> LivingState {
    let hand = *lock(&living.active_hand);
    let using_hand = match hand {
        Some(Hand::Right) => 1,
        Some(Hand::Left) => 2,
        None => 0,
    };
    LivingState {
        using_hand,
        using_ticks: living.item_use_time.load(Relaxed),
        body_yaw: entity.get_entity().body_yaw.load(),
        health: living.health.load(),
        absorption: living.get_absorption(),
        last_damage: living.last_damage_taken.load(),
        no_damage_ticks: living.hurt_cooldown.load(Relaxed),
        killer: living
            .get_last_hurt_by_player()
            .map(|player| player.gameprofile.id.into()),
        no_action_ticks: living.no_action_time.load(Relaxed),
        arrows: living.get_arrow_count(),
        stingers: living.get_stinger_count(),
        dead: living.dead.load(Relaxed),
        max_no_damage_ticks: living.hurt_cooldown_duration.load(Relaxed),
    }
}

type Search = Box<dyn Fn(&World) -> Vec<Arc<dyn EntityBase>>>;

/// An unknown entity is no error here: plugins ask in order to find out.
pub fn find_entities(query: entity::EntityQuery) -> CallResult<EntityStates> {
    let worlds = match &query.world {
        Some(world) => vec![Arc::clone(&*claim_world(id(Some(world))?, Access::Read)?)],
        None => crate::server()?.worlds.load().to_vec(),
    };
    // Plugins get events for them, but the worlds don't list them.
    let outside = match &query.what {
        Some(What::Uuid(uuid)) => players::find(id(Some(uuid))?),
        Some(What::Id(id)) => players::find_entity(*id),
        _ => None,
    };
    let find: Search = match query.what {
        Some(What::Uuid(uuid)) => {
            let uuid = id(Some(&uuid))?;
            if let Some(entity) = find_spawning(uuid) {
                return Ok(EntityStates {
                    entities: vec![state(entity.as_ref())],
                });
            }
            Box::new(move |world| world.get_entity_by_uuid(uuid).into_iter().collect())
        }
        Some(What::Id(id)) => {
            if let Some(entity) = find_spawning_by_id(id) {
                return Ok(EntityStates {
                    entities: vec![state(entity.as_ref())],
                });
            }
            Box::new(move |world| world.get_entity_by_id(id).into_iter().collect())
        }
        Some(What::Box(bounds)) => {
            let bounds = BoundingBox::new(finite(bounds.min)?, finite(bounds.max)?);
            Box::new(move |world| world.get_all_at_box(&bounds))
        }
        Some(What::Chunk(chunk)) => {
            let chunk = Vector2::new(chunk.x, chunk.z);
            Box::new(move |world| {
                let mut entities = all(world);
                entities.retain(|entity| entity.get_entity().chunk_pos.load() == chunk);
                entities
            })
        }
        None => Box::new(all),
    };
    let mut entities: Vec<_> = worlds
        .iter()
        .flat_map(|world| find(world))
        .filter(|entity| !entity.get_entity().is_removed())
        .map(|entity| state(entity.as_ref()))
        .collect();
    if let Some(player) = outside
        && entities.is_empty()
        && worlds
            .iter()
            .any(|world| Arc::ptr_eq(world, &player.world()))
    {
        entities.push(state(player.as_ref()));
    }
    Ok(EntityStates { entities })
}

fn all(world: &World) -> Vec<Arc<dyn EntityBase>> {
    let entities = world.entities.load();
    let players = world.players.load();
    entities
        .iter()
        .cloned()
        .chain(
            players
                .iter()
                .map(|player| Arc::clone(player) as Arc<dyn EntityBase>),
        )
        .collect()
}

fn exists(id: Uuid) -> CallResult<bool> {
    let worlds = crate::server()?.worlds.load();
    Ok(worlds
        .iter()
        .any(|world| world.get_entity_by_uuid(id).is_some())
        || find_spawning(id).is_some())
}

pub fn find_gone_entities(request: entity::EntityIds) -> CallResult<entity::EntityIds> {
    let mut gone = Vec::new();
    for uuid in request.ids {
        if !exists(id(Some(&uuid))?)? {
            gone.push(uuid);
        }
    }
    Ok(entity::EntityIds { ids: gone })
}

pub fn get_entity_data(request: common::Uuid) -> CallResult<EntityData> {
    let uuid = id(Some(&request))?;
    // Nothing ticks a player who has left the worlds.
    let has_left =
        players::find(uuid).is_some() && crate::server()?.get_player_by_uuid(uuid).is_none();
    if !has_left && !exists(uuid)? {
        return Ok(EntityData::default());
    }
    let access = if has_left {
        Access::Read
    } else {
        Access::Write
    };
    let entity = claim_entity(uuid, access)?;
    let mut data = NbtCompound::new();
    if entity.get_player().is_some() {
        entity.get_entity().write_nbt(&mut data);
        living(&entity)?.write_living_nbt(&mut data);
        data.child_tags
            .retain(|key, _| PLAYER_KEYS.contains(&key.as_ref()) || Entity::is_bukkit_key(key));
    } else {
        keep_unread_aside(|| entity.write_nbt(&mut data));
        // The last is the pause after a hit here, which is in the state.
        for key in ["Passengers", "attributes", "invulnerable_time"] {
            data.child_tags.remove(key);
        }
        if let Some(item) = entity.cast_any().downcast_ref::<ItemEntity>() {
            let stack = lock(item.get_item_stack());
            // What is saved has no more, but a plugin has to see it.
            if stack.item_count > MAX_NBT_COUNT
                && let Some(mut saved) = stack.copy_with_count(MAX_NBT_COUNT).to_nbt()
            {
                saved.put_int("count", stack.item_count.into());
                data.put_compound("Item", saved);
            }
        }
    }
    if entity.get_entity().fire_ticks.load(Relaxed) > 0 {
        // It burns, it does not only look like it.
        data.child_tags.remove("HasVisualFire");
    }
    Ok(EntityData {
        state: Some(state(entity.as_ref())),
        nbt: nbt::to_java(data),
        attributes: entity
            .get_living_entity()
            .map(attributes)
            .unwrap_or_default(),
    })
}

fn attributes(living: &LivingEntity) -> Vec<entity::Attribute> {
    let instances = living
        .attributes
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Attributes::ALL
        .iter()
        .filter_map(|attribute| Some((attribute, instances.get(&attribute.id)?)))
        .map(|(attribute, instance)| entity::Attribute {
            name: attribute.name.to_owned(),
            base: instance.base_value,
            modifiers: instance
                .modifiers
                .iter()
                .map(|modifier| AttributeModifier {
                    id: modifier.id.clone(),
                    amount: modifier.amount,
                    operation: modifier.operation as i32,
                    permanent: instance.permanent_modifiers.contains(&modifier.id),
                })
                .collect(),
        })
        .collect()
}

fn change_attributes(living: &LivingEntity, changed: Vec<entity::Attribute>) -> CallResult<()> {
    let mut updated = Vec::new();
    for new in changed {
        let attribute = Attributes::ALL
            .iter()
            .find(|attribute| attribute.name == new.name)
            .ok_or_else(|| format!("there is no attribute {}", new.name))?;
        let mut instance = AttributeInstance::new(new.base);
        for modifier in new.modifiers {
            let permanent = modifier.permanent;
            let modifier = Modifier {
                id: modifier.id,
                amount: modifier.amount,
                operation: match modifier.operation {
                    0 => ModifierOperation::Add,
                    1 => ModifierOperation::MultiplyBase,
                    2 => ModifierOperation::MultiplyTotal,
                    other => return Err(format!("there is no operation {other}").into()),
                },
            };
            if permanent {
                instance.add_or_replace_permanent_modifier(modifier);
            } else {
                instance.add_or_replace_modifier(modifier);
            }
        }
        living.update_attribute(attribute, |old| *old = instance);
        updated.push(attribute.clone());
    }
    if !updated.is_empty() {
        send_attribute_updates_for_living(living, updated);
    }
    Ok(())
}

pub fn change_entity(request: entity::ChangeEntityRequest) -> CallResult<()> {
    let target = write(request.uuid.as_ref())?;
    change(&target, request, false)
}

/// Does nothing to an entity that is no dropped item.
fn change_item_count(target: &dyn EntityBase, count: i32) -> CallResult<()> {
    let count = u8::try_from(count).map_err(|_| format!("{count} items are too many"))?;
    if let Some(item) = target.cast_any().downcast_ref::<ItemEntity>() {
        lock(item.get_item_stack()).item_count = count;
        init_loaded_data_tracker(target);
    }
    Ok(())
}

fn change(
    target: &Arc<dyn EntityBase>,
    request: entity::ChangeEntityRequest,
    new: bool,
) -> CallResult<()> {
    let changed = nbt::from_java(&request.nbt)?;
    // Saved data without an owner makes a pet wild.
    let tamable = target.get_mob().and_then(Mob::as_tamable);
    let tame = request.tame.or_else(|| tamable.map(TamableAnimal::is_tame));
    if !changed.is_empty() || !request.removed_nbt.is_empty() {
        change_nbt(target, changed, request.removed_nbt, new)?;
    }
    if let Some(count) = request.item_count {
        change_item_count(target.as_ref(), count)?;
    }
    let base = target.get_entity();
    if let Some(yaw) = request.yaw {
        base.set_rotation(yaw, request.pitch.unwrap_or_else(|| base.pitch.load()));
    } else if let Some(pitch) = request.pitch {
        base.set_pitch(pitch);
    }
    if let Some(pose) = request.pose {
        let pose = usize::try_from(pose).ok().and_then(|pose| POSES.get(pose));
        base.set_pose(*pose.ok_or("there is no such pose")?);
    }
    if let Some(sneaking) = request.sneaking {
        base.set_sneaking(sneaking);
    }
    if let Some(swimming) = request.swimming {
        base.set_swimming(swimming);
    }
    if let Some(invisible) = request.invisible {
        base.set_invisible(invisible);
    }
    if !request.attributes.is_empty() {
        change_attributes(living(target)?, request.attributes)?;
    }
    if let Some(absorption) = request.absorption {
        living(target)?.set_absorption(absorption);
    }
    if let Some(health) = request.health {
        living(target)?.set_health(health);
        if let Some(player) = target.get_player() {
            player.send_health();
        }
    }
    if let Some(damage) = request.last_damage {
        living(target)?.last_damage_taken.store(damage);
    }
    if let Some(ticks) = request.no_damage_ticks {
        living(target)?.hurt_cooldown.store(ticks, Relaxed);
    }
    if let Some(ticks) = request.max_no_damage_ticks {
        living(target)?.hurt_cooldown_duration.store(ticks, Relaxed);
    }
    if let Some(ticks) = request.no_action_ticks {
        living(target)?.no_action_time.store(ticks, Relaxed);
    }
    if let Some(arrows) = request.arrows {
        living(target)?.set_arrow_count(arrows);
    }
    if let Some(stingers) = request.stingers {
        living(target)?.set_stinger_count(stingers);
    }
    if let Some(ticks) = request.fire_ticks {
        base.fire_ticks.store(ticks, Relaxed);
    }
    if let Some(ticks) = request.air {
        base.set_air_supply(ticks);
    }
    if let Some(ticks) = request.fuse {
        tnt(target.as_ref())
            .ok_or("only primed TNT has a fuse")?
            .set_fuse(ticks.max(0).cast_unsigned());
    }
    if let (Some(tamable), Some(tame)) = (tamable, tame)
        && tamable.is_tame() != tame
    {
        tamable.set_tame_flag(tame);
    }
    if let Some(ticks) = request.ticks_lived {
        base.tick_count.store(ticks, Relaxed);
    }
    if request.using_hand == Some(0) {
        living(target)?.clear_active_hand();
    }
    if !request.persistent_data.is_empty() || !request.removed_persistent_data.is_empty() {
        change_persistent_data(
            base,
            nbt::from_java(&request.persistent_data)?,
            &request.removed_persistent_data,
        );
    }
    if let Some(velocity) = request.velocity {
        base.set_velocity(finite(Some(velocity))?);
    }
    if let Some(prey) = request.target {
        let mob = target.get_mob().ok_or("only a mob has a target")?;
        let prey = if prey.value.is_empty() {
            None
        } else {
            Some(Arc::clone(&*claim_entity(id(Some(&prey))?, Access::Read)?))
        };
        mob.get_mob_entity().set_target(prey);
    }
    Ok(())
}

/// Only the given keys, because another thread may be changing others.
fn change_persistent_data(entity: &Entity, changed: NbtCompound, removed: &[String]) {
    const KEY: &str = "BukkitValues";
    let mut data = lock(&entity.bukkit_data);
    let mut values = data.get_compound(KEY).cloned().unwrap_or_default();
    values.child_tags.extend(changed.child_tags);
    for key in removed {
        values.child_tags.remove(key.as_str());
    }
    if values.is_empty() {
        data.child_tags.remove(KEY);
    } else {
        data.put_compound(KEY, values);
    }
}

/// Sets the keys that every entity has directly, because reading the whole NBT of an entity that
/// is alive also resets what is not saved.
fn change_nbt(
    entity: &Arc<dyn EntityBase>,
    changed: NbtCompound,
    removed: Vec<String>,
    new: bool,
) -> CallResult<()> {
    let base = entity.get_entity();
    let mut special = NbtCompound::new();
    for (key, value) in changed.child_tags {
        if !change_common(base, &key, Some(&value)) {
            special.put(&key, value);
        }
    }
    let mut special_removed: Vec<Box<str>> = Vec::new();
    for key in removed {
        if !change_common(base, &key, None) {
            special_removed.push(key.into());
        }
    }
    if special.is_empty() && special_removed.is_empty() {
        return Ok(());
    }
    if entity.get_player().is_some() {
        let keys: Vec<&str> = special
            .child_tags
            .keys()
            .chain(&special_removed)
            .map(AsRef::as_ref)
            .collect();
        return Err(format!("a player has no {}", keys.join(", ")).into());
    }

    let mut data = NbtCompound::new();
    entity.write_nbt(&mut data);
    // Many a default value is left out when an entity is saved.
    let wanted: Vec<Box<str>> = special
        .child_tags
        .iter()
        .filter(|(_, value)| !is_nothing(value))
        .map(|(key, _)| key.clone())
        .collect();
    for (key, value) in special.child_tags {
        data.put(&key, value);
    }
    for key in PLACEMENT {
        data.child_tags.remove(key);
    }
    for key in &special_removed {
        data.child_tags.remove(key);
    }
    entity.read_nbt_non_mut(&data);
    entity.remove_nbt(&special_removed);
    // Some kinds only tell the client about it there.
    init_loaded_data_tracker(entity.as_ref());

    let mut kept = NbtCompound::new();
    entity.write_nbt(&mut kept);
    let lost: Vec<&str> = wanted
        .iter()
        .map(AsRef::as_ref)
        .filter(|key| !kept.child_tags.contains_key(*key))
        .collect();
    if !lost.is_empty() {
        let kind = base.entity_type.resource_name;
        let message = format!("Phynix does not keep {} of a {kind}", lost.join(", "));
        if !new {
            return Err(message.into());
        }
        // Here it is everything, not what a plugin has changed.
        debug!("{message}");
    }
    Ok(())
}

fn is_nothing(value: &NbtTag) -> bool {
    match value {
        NbtTag::Byte(0) | NbtTag::Short(0) | NbtTag::Int(0) | NbtTag::Long(0) => true,
        NbtTag::Float(value) => *value == 0.0,
        NbtTag::Double(value) => *value == 0.0,
        NbtTag::String(value) => value.is_empty(),
        NbtTag::List(values) => values.is_empty(),
        NbtTag::Compound(values) => values.is_empty(),
        _ => false,
    }
}

/// Returns whether `key` is one of the keys that all entities have. No value is the default.
fn change_common(entity: &Entity, key: &str, value: Option<&NbtTag>) -> bool {
    let flag = || value.and_then(NbtTag::extract_bool).unwrap_or(false);
    let number = || {
        value
            .and_then(|value| {
                value
                    .extract_int()
                    .or_else(|| value.extract_short().map(i32::from))
            })
            .unwrap_or(0)
    };
    match key {
        "CustomName" => match value {
            Some(name) => entity.set_custom_name(TextComponent::from_nbt(name)),
            None => entity.clear_custom_name(),
        },
        "CustomNameVisible" => entity.set_custom_name_visible(flag()),
        "Silent" => entity.set_silent(flag()),
        "NoGravity" => entity.set_has_no_gravity(flag()),
        "Glowing" => entity.set_glowing(flag()),
        "HasVisualFire" => entity.set_on_fire(flag()),
        "Invulnerable" => entity.set_invulnerable(flag()),
        "OnGround" => entity.on_ground.store(flag(), Relaxed),
        "TicksFrozen" => entity.set_frozen_ticks(number()),
        "Fire" => entity.fire_ticks.store(number(), Relaxed),
        "Air" => entity.set_air_supply(number()),
        "PortalCooldown" => entity
            .portal_cooldown
            .store(number().max(0).cast_unsigned(), Relaxed),
        "fall_distance" => entity
            .fall_distance
            .store(value.and_then(NbtTag::extract_double).unwrap_or(0.0)),
        "FallFlying" => entity.set_fall_flying(flag()),
        "Tags" => {
            let mut tags = lock(&entity.scoreboard_tags);
            tags.clear();
            tags.extend(
                value
                    .and_then(NbtTag::extract_list)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|tag| tag.extract_string().map(str::to_owned)),
            );
        }
        key if Entity::is_bukkit_key(key) => {
            let mut data = lock(&entity.bukkit_data);
            match value {
                Some(value) => data.put(key, value.clone()),
                None => {
                    data.child_tags.remove(key);
                }
            }
            drop(data);
            entity.apply_bukkit_data();
        }
        _ => return false,
    }
    true
}

pub fn remove_entity(request: common::Uuid) -> CallResult<()> {
    let entity = write(Some(&request))?;
    if entity.get_player().is_some() {
        return Err("a player can't be removed".into());
    }
    entity.get_entity().remove();
    Ok(())
}

fn cause(name: &str) -> TeleportCause {
    match name {
        "ENDER_PEARL" => TeleportCause::EnderPearl,
        "COMMAND" => TeleportCause::Command,
        "PLUGIN" => TeleportCause::Plugin,
        "NETHER_PORTAL" => TeleportCause::NetherPortal,
        "END_PORTAL" => TeleportCause::EndPortal,
        "END_GATEWAY" => TeleportCause::EndGateway,
        "SPECTATE" => TeleportCause::Spectate,
        "CONSUMABLE_EFFECT" => TeleportCause::ConsumableEffect,
        "DISMOUNT" => TeleportCause::Dismount,
        "EXIT_BED" => TeleportCause::ExitBed,
        _ => TeleportCause::Unknown,
    }
}

/// Paper fires `EntityTeleportEvent` for the ways of an entity itself, not for a plugin.
pub fn teleport_entity(request: entity::TeleportEntityRequest) -> CallResult<Success> {
    let entity = write(request.uuid.as_ref())?;
    let location = request.location.ok_or("the location is missing")?;
    let position = finite(location.position)?;
    let world = location.world.as_ref();
    let world = claim_place(world.and_then(|world| world.uuid.as_ref()), position)?;
    let base = entity.get_entity();
    if base.is_removed() {
        return Ok(Success { success: false });
    }
    if base.has_vehicle() && !base.stop_riding() {
        return Ok(Success { success: false });
    }
    let teleported = base.teleport_and_return(
        position,
        Some(location.yaw),
        Some(location.pitch),
        &world,
        cause(&request.cause),
    );
    Ok(Success {
        success: teleported.is_some(),
    })
}

pub fn heal_entity(request: entity::HealEntityRequest) -> CallResult<()> {
    let entity = write(request.uuid.as_ref())?;
    living(&entity)?.heal(request.amount, HealReason::Unknown);
    Ok(())
}

pub fn damage_type(name: &str) -> CallResult<DamageType> {
    DamageType::from_name(name.strip_prefix("minecraft:").unwrap_or(name))
        .ok_or_else(|| format!("there is no kind of damage {name}").into())
}

pub fn damage_entity(request: entity::DamageEntityRequest) -> CallResult<Success> {
    let find = |entity: Option<&common::Uuid>| entity.map(|entity| write(Some(entity))).transpose();
    let direct = find(request.direct_entity.as_ref())?;
    let causing = find(request.causing_entity.as_ref())?;
    // The last one, because what happens next belongs to its region.
    let entity = write(request.uuid.as_ref())?;
    let direct = direct.as_ref().map(|entity| entity.as_ref());
    let causing = causing.as_ref().map(|entity| entity.as_ref());
    let damage_type = damage_type(&request.damage_type)?;
    if request.kill {
        if find_spawning(entity.get_entity().entity_uuid).is_some() {
            // It dies before it is there, so it never gets there.
            entity.get_entity().remove();
            return Ok(Success { success: true });
        }
        let living = living(&entity)?;
        living.set_health(0.0);
        living.on_death(damage_type, direct, causing);
        return Ok(Success { success: true });
    }
    let position = request
        .position
        .map(|position| finite(Some(position)))
        .transpose()?;
    Ok(Success {
        success: Player::hit_by_plugin(|| {
            entity.damage_with_context(
                entity.as_ref(),
                request.amount,
                damage_type,
                position,
                direct,
                causing,
            )
        }),
    })
}

fn effect_type(name: &str) -> CallResult<&'static StatusEffect> {
    StatusEffect::from_name(name.strip_prefix("minecraft:").unwrap_or(name))
        .ok_or_else(|| format!("there is no effect {name}").into())
}

pub fn potion_effect(effect: &Effect) -> entity::PotionEffect {
    entity::PotionEffect {
        r#type: effect.effect_type.minecraft_name.to_owned(),
        duration: effect.duration,
        amplifier: effect.amplifier.into(),
        ambient: effect.ambient,
        particles: effect.show_particles,
        icon: effect.show_icon,
    }
}

pub fn add_potion_effect(request: entity::AddPotionEffectRequest) -> CallResult<Success> {
    let entity = write(request.uuid.as_ref())?;
    let effect = request.effect.ok_or("the effect is missing")?;
    let effect = Effect {
        effect_type: effect_type(&effect.r#type)?,
        duration: effect.duration,
        amplifier: effect.amplifier.clamp(0, u8::MAX.into()) as u8,
        ambient: effect.ambient,
        show_particles: effect.particles,
        show_icon: effect.icon,
        blend: false,
    };
    Ok(Success {
        success: living(&entity)?.add_effect(effect, EffectCause::Plugin),
    })
}

pub fn remove_potion_effect(request: entity::RemovePotionEffectRequest) -> CallResult<Success> {
    let entity = write(request.uuid.as_ref())?;
    let living = living(&entity)?;
    Ok(Success {
        success: match &request.r#type {
            Some(name) => living.remove_effect(effect_type(name)?, EffectCause::Plugin),
            None => living.remove_all_effects(EffectCause::Plugin),
        },
    })
}

pub fn change_passenger(request: entity::ChangePassengerRequest) -> CallResult<Success> {
    let passenger = write(request.passenger.as_ref())?;
    let vehicle = write(request.vehicle.as_ref())?;
    let base = vehicle.get_entity();
    Ok(Success {
        success: if request.add {
            base.add_passenger_forced(Arc::clone(&vehicle), Arc::clone(&passenger))
        } else {
            base.remove_passenger(passenger.get_entity().entity_id)
        },
    })
}

pub fn swing_hand(request: entity::SwingHandRequest) -> CallResult<()> {
    let entity = write(request.uuid.as_ref())?;
    let living = living(&entity)?;
    if request.off_hand {
        living.swing_off_hand();
    } else {
        living.swing_hand();
    }
    Ok(())
}

/// The attack of a mob or player with everything that belongs to it.
pub fn attack_entity(request: entity::AttackEntityRequest) -> CallResult<Success> {
    let entity::AttackEntityRequest { uuid, target } = request;
    let target = write(target.as_ref())?;
    let attacker = write(uuid.as_ref())?;
    if let Some(player) = attacker.get_player() {
        player.attack(&target);
        return Ok(Success { success: true });
    }
    Ok(Success {
        success: attacker
            .get_mob()
            .is_some_and(|mob| mob.do_hurt_target(target.as_ref())),
    })
}

/// Something that only the clients see.
pub fn animate_entity(request: entity::AnimateEntityRequest) -> CallResult<()> {
    let entity::AnimateEntityRequest { uuid, what } = request;
    let entity = write(uuid.as_ref())?;
    let base = entity.get_entity();
    let world = base.world.load();
    match what {
        Some(Animation::Status(status)) => {
            let status = i8::try_from(status).map_err(|_| "there is no such effect")?;
            let packet = CEntityStatus::new(base.entity_id, status);
            world.send_to_tracking_players_and_self(base, &packet);
        }
        Some(Animation::HurtYaw(yaw)) => {
            let packet = CHurtAnimation::new(base.entity_id.into(), yaw);
            world.send_to_tracking_players_and_self(base, &packet);
        }
        None => return Err("the animation is missing".into()),
    }
    Ok(())
}
