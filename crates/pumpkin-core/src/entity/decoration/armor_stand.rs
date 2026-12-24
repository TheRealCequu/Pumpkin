use crate::containment::IgnorePoison;
use pumpkin_data::block_state::PistonBehavior;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU8, Ordering};

use crate::entity::{
    Entity, EntityBase, event_entity,
    living::{LivingEntity, prevents_equipment_drop},
    mob::equipment::get_equipment_slot_for_item,
    player::Player,
};
use crate::plugin::api::events::{
    entity::entity_death::EntityDeathEvent,
    player::player_armor_stand_manipulate::PlayerArmorStandManipulateEvent,
};
use crate::world::entities::entity_limits::{Exemption, ExemptionScope};
use crate::world::entity_consent::Hit;
use crossbeam::atomic::AtomicCell;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::{
    Block,
    attributes::Attributes,
    damage::DamageType,
    data_component_impl::{CustomNameImpl, EquipmentSlot, EquipmentType},
    entity::{EntityStatus, EntityType},
    item::Item,
    sound::{Sound, SoundCategory},
    tag::{self, Taggable},
};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::bedrock::server::actor_event::ActorEventID;
use pumpkin_util::Hand;
use pumpkin_util::math::{
    boundingbox::EntityDimensions, euler_angle::EulerAngle, vector3::Vector3,
};

const SLOTS: [EquipmentSlot; 6] = [
    EquipmentSlot::MAIN_HAND,
    EquipmentSlot::OFF_HAND,
    EquipmentSlot::FEET,
    EquipmentSlot::LEGS,
    EquipmentSlot::CHEST,
    EquipmentSlot::HEAD,
];

#[derive(Debug, Clone, Copy)]
pub struct PackedRotation {
    pub head: EulerAngle,
    pub body: EulerAngle,
    pub left_arm: EulerAngle,
    pub right_arm: EulerAngle,
    pub left_leg: EulerAngle,
    pub right_leg: EulerAngle,
}

impl Default for PackedRotation {
    fn default() -> Self {
        Self {
            head: EulerAngle::new(0.0, 0.0, 0.0),
            body: EulerAngle::new(0.0, 0.0, 0.0),
            left_arm: EulerAngle::new(-10.0, 0.0, -10.0),
            right_arm: EulerAngle::new(-15.0, 0.0, 10.0),
            left_leg: EulerAngle::new(-1.0, 0.0, -1.0),
            right_leg: EulerAngle::new(1.0, 0.0, 1.0),
        }
    }
}

impl From<PackedRotation> for NbtTag {
    fn from(val: PackedRotation) -> Self {
        let mut compound = NbtCompound::new();
        compound.put("Head", val.head);
        compound.put("Body", val.body);
        compound.put("LeftArm", val.left_arm);
        compound.put("RightArm", val.right_arm);
        compound.put("LeftLeg", val.left_leg);
        compound.put("RightLeg", val.right_leg);
        Self::Compound(compound)
    }
}

impl From<NbtTag> for PackedRotation {
    #[expect(clippy::unnecessary_fallible_conversions)]
    fn from(tag: NbtTag) -> Self {
        if let NbtTag::Compound(compound) = tag {
            fn get_rotation(
                compound: &NbtCompound,
                key: &'static str,
                default: EulerAngle,
            ) -> EulerAngle {
                compound
                    .get(key)
                    .and_then(|tag| tag.clone().try_into().ok())
                    .unwrap_or(default)
            }

            let default = Self::default();

            Self {
                head: get_rotation(&compound, "Head", default.head),
                body: get_rotation(&compound, "Body", default.body),
                left_arm: get_rotation(&compound, "LeftArm", default.left_arm),
                right_arm: get_rotation(&compound, "RightArm", default.right_arm),
                left_leg: get_rotation(&compound, "LeftLeg", default.left_leg),
                right_leg: get_rotation(&compound, "RightLeg", default.right_leg),
            }
        } else {
            Self::default()
        }
    }
}

pub struct ArmorStandEntity {
    pub(crate) last_damage: std::sync::OnceLock<super::LastDamage>,
    living_entity: LivingEntity,

    armor_stand_flags: AtomicU8,
    last_hit_time: AtomicI64,
    disabled_slots: AtomicI32,

    rotation: AtomicCell<PackedRotation>,
}

impl ArmorStandEntity {
    pub fn new(entity: Entity) -> Self {
        let living_entity = LivingEntity::new(entity);
        let packed_rotation = PackedRotation::default();

        Self {
            last_damage: std::sync::OnceLock::new(),
            living_entity,
            armor_stand_flags: AtomicU8::new(0),
            last_hit_time: AtomicI64::new(0),
            disabled_slots: AtomicI32::new(0),
            rotation: AtomicCell::new(packed_rotation),
        }
    }

    pub fn set_small(&self, small: bool) {
        self.set_bit_field(ArmorStandFlags::Small, small);
    }

    pub fn is_small(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::Small as u8) != 0
    }

    pub fn set_show_arms(&self, show_arms: bool) {
        self.set_bit_field(ArmorStandFlags::ShowArms, show_arms);
    }

    pub fn should_show_arms(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::ShowArms as u8) != 0
    }

    pub fn set_hide_base_plate(&self, hide_base_plate: bool) {
        self.set_bit_field(ArmorStandFlags::HideBasePlate, hide_base_plate);
    }

    pub fn should_show_base_plate(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::HideBasePlate as u8) == 0
    }

    pub fn set_marker(&self, marker: bool) {
        self.set_bit_field(ArmorStandFlags::Marker, marker);
    }

    pub fn is_marker(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::Marker as u8) != 0
    }

    fn set_bit_field(&self, bit_field: ArmorStandFlags, set: bool) {
        let current = self.armor_stand_flags.load(Ordering::Relaxed);
        let new_value = if set {
            current | bit_field as u8
        } else {
            current & !(bit_field as u8)
        };
        self.armor_stand_flags.store(new_value, Ordering::Relaxed);
        self.update_dimensions();
    }

    /// Vanilla `ArmorStand.getDefaultDimensions`: a marker has no size, a small stand half.
    fn update_dimensions(&self) {
        let dimensions = if self.is_marker() {
            EntityDimensions::new(0.0, 0.0, 0.0)
        } else if self.is_small() {
            let size = Entity::type_dimensions(&EntityType::ARMOR_STAND).scale(0.5);
            EntityDimensions::new(size.width, size.height, 0.9875)
        } else {
            Entity::type_dimensions(&EntityType::ARMOR_STAND)
        };
        self.living_entity.entity.set_default_dimensions(dimensions);
    }

    pub fn can_use_slot(&self, slot: &EquipmentSlot) -> bool {
        !matches!(slot, EquipmentSlot::Body(_) | EquipmentSlot::Saddle(_))
            && !self.is_slot_disabled(slot)
    }

    pub fn is_slot_disabled(&self, slot: &EquipmentSlot) -> bool {
        let disabled_slots = self.disabled_slots.load(Ordering::Relaxed);
        let slot_bit = 1 << slot.get_slot_index();

        (disabled_slots & slot_bit) != 0
            || (slot.slot_type() == EquipmentType::Hand && !self.should_show_arms())
    }

    pub fn set_slot_disabled(&self, slot: &EquipmentSlot, disabled: bool) {
        let slot_bit = 1 << slot.get_slot_index();
        let current = self.disabled_slots.load(Ordering::Relaxed);

        let new_val = if disabled {
            current | slot_bit
        } else {
            current & !slot_bit
        };

        self.disabled_slots.store(new_val, Ordering::Relaxed);
    }

    pub fn is_invisible(&self) -> bool {
        self.get_entity().invisible.load(Ordering::Relaxed)
    }

    pub fn pack_rotation(&self) -> PackedRotation {
        self.rotation.load()
    }

    pub fn unpack_rotation(&self, packed: &PackedRotation) {
        self.rotation.store(packed.to_owned());
    }

    /// Vanilla `brokenByPlayer` and `brokenByAnything`. Whether the stand is gone.
    fn break_and_drop(&self, hit: &Hit<'_>, by_player: bool) -> bool {
        let entity = self.get_entity();
        let mut drops = Vec::new();
        if by_player {
            let mut stack = ItemStack::new(1, &Item::ARMOR_STAND);
            if let Some(name) = entity.custom_name.load().as_ref() {
                stack.set_data_component(CustomNameImpl { name: name.clone() });
            }
            drops.push(stack);
        }
        drops.extend(
            SLOTS
                .iter()
                .map(|slot| self.equipped(slot))
                .filter(|stack| !stack.is_empty() && !prevents_equipment_drop(stack)),
        );
        let Some(drops) = self.die(hit, drops) else {
            return false;
        };
        let world = entity.world.load();
        world.play_sound(
            Sound::EntityArmorStandBreak,
            SoundCategory::Neutral,
            &entity.pos.load(),
        );
        let position = entity.block_pos.load();
        let _exempt = ExemptionScope::enter(Exemption::Items);
        for stack in drops {
            let at = if stack.item == &Item::ARMOR_STAND {
                position
            } else {
                position.up()
            };
            world.drop_stack(&at, stack);
        }
        true
    }

    /// Removes the stand unless a plugin keeps it alive. What it drops then.
    fn die(&self, hit: &Hit<'_>, drops: Vec<ItemStack>) -> Option<Vec<ItemStack>> {
        let entity = self.get_entity();
        let event = entity.world.load().plugin_event(|| {
            let mut event = EntityDeathEvent::new(entity.entity_id, 0);
            event.drops.clone_from(&drops);
            event.damage_type = Some(hit.damage_type);
            event.direct_entity = event_entity(hit.source);
            event.causing_entity = event_entity(hit.cause);
            event.revive_health = self.living_entity.get_max_health();
            event
        });
        if event.as_ref().is_some_and(|event| event.cancelled)
            || !super::kill_with_damage(self, &self.last_damage, hit.cause)
        {
            return None;
        }
        Some(event.map_or(drops, |event| event.drops))
    }

    fn equipped(&self, slot: &EquipmentSlot) -> ItemStack {
        self.living_entity
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(slot)
    }

    /// Vanilla `getClickedSlot`. `height` is where the player clicked above the feet.
    fn clicked_slot(&self, height: f64) -> EquipmentSlot {
        let small = self.is_small();
        let scale = self.living_entity.get_attribute_value(&Attributes::SCALE)
            * if small { 0.5 } else { 1.0 };
        let y = height / scale;
        let pick = |standing: f64, baby: f64| if small { baby } else { standing };
        let worn = |slot: &EquipmentSlot| !self.equipped(slot).is_empty();
        if (0.1..0.1 + pick(0.45, 0.8)).contains(&y) && worn(&EquipmentSlot::FEET) {
            EquipmentSlot::FEET
        } else if (0.9 + pick(0.0, 0.3)..0.9 + pick(0.7, 1.0)).contains(&y)
            && worn(&EquipmentSlot::CHEST)
        {
            EquipmentSlot::CHEST
        } else if (0.4..0.4 + pick(0.8, 1.0)).contains(&y) && worn(&EquipmentSlot::LEGS) {
            EquipmentSlot::LEGS
        } else if y >= 1.6 && worn(&EquipmentSlot::HEAD) {
            EquipmentSlot::HEAD
        } else if !worn(&EquipmentSlot::MAIN_HAND) && worn(&EquipmentSlot::OFF_HAND) {
            EquipmentSlot::OFF_HAND
        } else {
            EquipmentSlot::MAIN_HAND
        }
    }

    /// Vanilla `swapItem`. Changes `held`, `false` if nothing can be swapped.
    fn swap_item(
        &self,
        player: &Player,
        slot: &EquipmentSlot,
        held: &mut ItemStack,
        hand: Hand,
    ) -> bool {
        let worn = self.equipped(slot);
        let locked = slot.get_slot_index() + if worn.is_empty() { 16 } else { 8 };
        if self.disabled_slots.load(Ordering::Relaxed) & (1 << locked) != 0 {
            return false;
        }
        let entity = self.get_entity();
        let world = entity.world.load();
        if let Some(player) = world.get_player_by_uuid(player.gameprofile.id)
            && let Some(event) = world.plugin_event(|| PlayerArmorStandManipulateEvent {
                player,
                armor_stand_id: entity.entity_id,
                slot: slot.get_slot_index() as u8,
                equipment_slot: slot.clone(),
                hand,
                player_item: held.clone(),
                armor_stand_item: worn.clone(),
                cancelled: false,
            })
            && (event.cancelled || entity.is_removed() || !self.equipped(slot).are_equal(&worn))
        {
            return true;
        }

        let equip = |stack: ItemStack| {
            self.living_entity
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .put(slot, stack.clone());
            self.living_entity
                .send_equipment_changes(&[(slot.clone(), stack)]);
        };
        if player.is_creative() && worn.is_empty() && !held.is_empty() {
            equip(held.copy_with_count(1));
        } else if held.item_count <= 1 {
            equip(std::mem::replace(held, worn));
        } else if worn.is_empty() {
            equip(held.split(1));
        } else {
            return false;
        }
        true
    }

    /// Spawns break particles at the armor stand's position.
    fn spawn_break_particles(entity: &Entity) {
        let world = entity.world.load();
        let pos = entity.pos.load();
        let width = entity.width();
        let height = entity.height();

        // ArmorStand.showBreakingParticles
        world.spawn_block_particle(
            Vector3::new(pos.x, pos.y + f64::from(height) / 1.5, pos.z),
            Vector3::new(width / 4.0, height / 4.0, width / 4.0),
            0.05,
            10,
            Block::OAK_PLANKS.default_state.id.as_u16(),
        );
    }
}

impl EntityBase for ArmorStandEntity {
    fn on_lightning_strike(
        &self,
        _caller: &dyn EntityBase,
        _lightning: &crate::entity::lightning::LightningBoltEntity,
    ) {
    }

    fn ignore_explosion(
        &self,
        explosion: &crate::world::Explosion<'_>,
        world: &crate::world::World,
    ) -> bool {
        self.is_invisible() || !explosion.should_affect_blocklike_entities(world)
    }

    fn piston_push_reaction(&self) -> PistonBehavior {
        if self.is_marker() {
            PistonBehavior::Ignore
        } else {
            PistonBehavior::Normal
        }
    }

    fn can_hit(&self) -> bool {
        !self.get_entity().is_removed() && !self.is_marker()
    }

    fn can_be_seen_by_anyone(&self) -> bool {
        !self.is_invisible() && !self.is_marker()
    }

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        let disabled_slots = self.disabled_slots.load(Ordering::Relaxed);
        // ...

        nbt.put_bool("Invisible", self.is_invisible());
        nbt.put_bool("Small", self.is_small());
        nbt.put_bool("ShowArms", self.should_show_arms());
        nbt.put_int("DisabledSlots", disabled_slots);
        nbt.put_bool("NoBasePlate", !self.should_show_base_plate());
        if self.is_marker() {
            nbt.put_bool("Marker", true);
        }

        nbt.put("Pose", self.pack_rotation());
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        let mut flags = 0u8;
        // ...

        self.get_entity()
            .set_invisible(nbt.get_bool("Invisible").unwrap_or(false));

        if let Some(small) = nbt.get_bool("Small")
            && small
        {
            flags |= ArmorStandFlags::Small as u8;
        }

        if let Some(show_arms) = nbt.get_bool("ShowArms")
            && show_arms
        {
            flags |= ArmorStandFlags::ShowArms as u8;
        }

        self.disabled_slots
            .store(nbt.get_int("DisabledSlots").unwrap_or(0), Ordering::Relaxed);

        if nbt.get_bool("NoBasePlate").unwrap_or(false) {
            flags |= ArmorStandFlags::HideBasePlate as u8;
        }

        if let Some(marker) = nbt.get_bool("Marker")
            && marker
        {
            flags |= ArmorStandFlags::Marker as u8;
        }

        self.armor_stand_flags.store(flags, Ordering::Relaxed);
        self.update_dimensions();

        if let Some(pose_tag) = nbt.get("Pose") {
            let packed: PackedRotation = pose_tag.clone().into();
            self.unpack_rotation(&packed);
        }
    }

    fn get_entity(&self) -> &Entity {
        &self.living_entity.entity
    }

    fn get_living_entity(&self) -> Option<&LivingEntity> {
        Some(&self.living_entity)
    }

    fn interact_at(
        &self,
        player: &Arc<Player>,
        item_stack: &mut ItemStack,
        hand: Hand,
        location: Vector3<f64>,
    ) -> Option<bool> {
        if self.is_marker() || item_stack.item == &Item::NAME_TAG {
            return self.interact_with_hand(player, item_stack, hand);
        }
        let held_slot = get_equipment_slot_for_item(item_stack);
        if item_stack.is_empty() {
            let clicked = self.clicked_slot(location.y);
            let slot = if self.is_slot_disabled(&clicked) {
                held_slot
            } else {
                clicked
            };
            if !self.equipped(&slot).is_empty() && self.swap_item(player, &slot, item_stack, hand) {
                return Some(true);
            }
        } else if self.is_slot_disabled(&held_slot) {
            return Some(false);
        } else if self.swap_item(player, &held_slot, item_stack, hand) {
            return Some(true);
        }
        self.interact_with_hand(player, item_stack, hand)
    }

    fn kill(&self, _caller: &dyn EntityBase) {
        let entity = self.get_entity();
        let world = entity.world.load_full();
        let context = crate::world::game_event::GameEventContext::new(Some(self), None);
        if world.discard_entity(self) {
            world.emit_game_event_with_context(
                pumpkin_data::game_event::GameEvent::EntityDie.name(),
                entity.pos.load(),
                &context,
            );
        }
    }

    fn damage_with_context(
        &self,
        _caller: &dyn EntityBase,
        amount: f32,
        damage_type: DamageType,
        position: Option<Vector3<f64>>,
        source: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
    ) -> bool {
        let entity = self.get_entity();
        if entity.is_removed() {
            return false;
        }

        let hit = Hit {
            amount,
            damage_type,
            position,
            source,
            cause,
        };

        let world = entity.world.load();

        let mob_griefing_gamerule = {
            let game_rules = &world.level_info.load().game_rules;
            game_rules.mob_griefing
        };

        // Vanilla: only mob attackers are stopped by `mobGriefing`.
        if !mob_griefing_gamerule && cause.is_some_and(|cause| cause.get_mob().is_some()) {
            return false;
        }

        if damage_type.has_tag(&tag::DamageType::MINECRAFT_BYPASSES_INVULNERABILITY) {
            if hit.counts_on(entity, false) {
                self.die(&hit, Vec::new());
            }
            return false;
        }

        if entity.is_invulnerable_to(&damage_type, cause) || self.is_marker() {
            return false;
        }

        // An invisible stand is only hurt if a plugin wants it.
        if !hit.counts_on(entity, self.is_invisible()) {
            return false;
        }

        if damage_type.has_tag(&tag::DamageType::MINECRAFT_IS_EXPLOSION) {
            if self.break_and_drop(&hit, false) && world.has_vanilla_fix(|fixes| fixes.mc132878) {
                Self::spawn_break_particles(entity);
            }
            return false;
        }

        // TODO: IGNITES_ARMOR_STANDS (in_fire, campfire) - set on fire
        // TODO: BURNS_ARMOR_STANDS (on_fire) - reduce health

        let can_break = damage_type.has_tag(&tag::DamageType::MINECRAFT_CAN_BREAK_ARMOR_STAND);
        let always_kills =
            damage_type.has_tag(&tag::DamageType::MINECRAFT_ALWAYS_KILLS_ARMOR_STANDS);

        if !can_break && !always_kills {
            return false;
        }

        let attacker = cause.or(source);
        if let Some(attacker) = attacker
            && let Some(player) = attacker.get_player()
        {
            if !player
                .abilities
                .try_lock()
                .ignore_poison()
                .is_ok_and(|a| a.allow_modify_world)
            {
                return false;
            } else if player.is_creative() {
                if self.die(&hit, Vec::new()).is_some() {
                    Self::spawn_break_particles(entity);
                }
                return true;
            }
        }

        let time = world
            .level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .query_gametime();

        if time - self.last_hit_time.load(Ordering::Relaxed) > 5 && !always_kills {
            world.send_entity_status(entity, EntityStatus::ArmorstandWobble, ActorEventID::None);
            world.play_sound(
                Sound::EntityArmorStandHit,
                SoundCategory::Neutral,
                &entity.block_pos.load().to_f64(),
            );
            world.emit_game_event_with_context(
                pumpkin_data::game_event::GameEvent::EntityDamage.name(),
                entity.pos.load(),
                &crate::world::game_event::GameEventContext::new(cause, None),
            );
            self.last_hit_time.store(time, Ordering::Relaxed);
        } else if self.break_and_drop(&hit, true) {
            Self::spawn_break_particles(entity);
        }

        true
    }

    fn get_gravity(&self) -> f64 {
        0.08
    }

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub enum ArmorStandFlags {
    /// Small armor stand Flag
    Small = 1,
    /// Show arms Flag
    ShowArms = 4,
    /// Hide base plate fLag
    HideBasePlate = 8,
    /// Marker Flag
    Marker = 16,
}
