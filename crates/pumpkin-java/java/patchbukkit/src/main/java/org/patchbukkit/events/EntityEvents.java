package org.patchbukkit.events;

import com.google.common.base.Function;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.EnumMap;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.tags.DamageTypeTags;
import net.minecraft.world.damagesource.CombatRules;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.damagesource.DamageType;
import net.minecraft.world.damagesource.DamageTypes;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.entity.projectile.Projectile;
import net.minecraft.world.phys.Vec3;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.attribute.Attribute;
import org.bukkit.block.CreatureSpawner;
import org.bukkit.craftbukkit.damage.CraftDamageSource;
import org.bukkit.craftbukkit.event.CraftEventFactory;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.entity.AbstractCubeMob;
import org.bukkit.entity.AreaEffectCloud;
import org.bukkit.entity.Creeper;
import org.bukkit.entity.Item;
import org.bukkit.entity.LightningStrike;
import org.bukkit.entity.ThrownPotion;
import org.bukkit.entity.Vehicle;
import org.bukkit.event.entity.AreaEffectCloudApplyEvent;
import org.bukkit.event.entity.CreatureSpawnEvent;
import org.bukkit.event.entity.CreatureSpawnEvent.SpawnReason;
import org.bukkit.event.entity.CreeperPowerEvent;
import org.bukkit.event.entity.CreeperPowerEvent.PowerCause;
import org.bukkit.event.entity.EntityCombustByBlockEvent;
import org.bukkit.event.entity.EntityCombustByEntityEvent;
import org.bukkit.event.entity.EntityCombustEvent;
import org.bukkit.event.entity.EntityDamageByBlockEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityDamageEvent.DamageCause;
import org.bukkit.event.entity.EntityDamageEvent.DamageModifier;
import org.bukkit.event.entity.EntityDeathEvent;
import org.bukkit.event.entity.EntityDismountEvent;
import org.bukkit.event.entity.EntityMountEvent;
import org.bukkit.event.entity.EntityPotionEffectEvent;
import org.bukkit.event.entity.EntityRegainHealthEvent;
import org.bukkit.event.entity.EntityRegainHealthEvent.RegainReason;
import org.bukkit.event.entity.EntitySpawnEvent;
import org.bukkit.event.entity.EntityTameEvent;
import org.bukkit.event.entity.EntityTargetEvent.TargetReason;
import org.bukkit.event.entity.EntityTargetLivingEntityEvent;
import org.bukkit.event.entity.EntityUnleashEvent;
import org.bukkit.event.entity.EntityUnleashEvent.UnleashReason;
import org.bukkit.event.entity.ItemDespawnEvent;
import org.bukkit.event.entity.ItemMergeEvent;
import org.bukkit.event.entity.ItemSpawnEvent;
import org.bukkit.event.entity.LingeringPotionSplashEvent;
import org.bukkit.event.entity.PlayerLeashEntityEvent;
import org.bukkit.event.entity.PotionSplashEvent;
import org.bukkit.event.entity.ProjectileLaunchEvent;
import org.bukkit.event.entity.SlimeSplitEvent;
import org.bukkit.event.entity.SpawnerSpawnEvent;
import org.bukkit.event.player.PlayerUnleashEntityEvent;
import org.bukkit.event.vehicle.VehicleCreateEvent;
import org.bukkit.event.vehicle.VehicleDamageEvent;
import org.bukkit.event.vehicle.VehicleDestroyEvent;
import org.bukkit.event.vehicle.VehicleEnterEvent;
import org.bukkit.event.vehicle.VehicleExitEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.DamageDefense;
import patchbukkit.events.DamageReduction;
import patchbukkit.events.Event;

/** Events of entities. src/events/entity.rs is the other half. */
final class EntityEvents {

    /** Differences below it come from rounding. */
    private static final double ROUNDING = 1.0E-4;

    private static final Method POPULATE_DEATH;

    static {
        try {
            POPULATE_DEATH =
                CraftEventFactory.class.getDeclaredMethod("populateFields", LivingEntity.class, EntityDeathEvent.class);
            POPULATE_DEATH.setAccessible(true);
        } catch (NoSuchMethodException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private EntityEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case ENTITY_DAMAGE -> damage(event.getEntityDamage());
            case ENTITY_DEATH -> death(event.getEntityDeath());
            case ENTITY_SPAWN -> spawn(event.getEntitySpawn());
            case ENTITY_REGAIN_HEALTH -> heal(event.getEntityRegainHealth());
            case ENTITY_POTION_EFFECT -> effect(event.getEntityPotionEffect());
            case ENTITY_TARGET -> target(event.getEntityTarget());
            case ENTITY_COMBUST -> combust(event.getEntityCombust());
            case CREEPER_POWER -> power(event.getCreeperPower());
            case POTION_SPLASH -> splash(event.getPotionSplash());
            case LINGERING_POTION_SPLASH -> linger(event.getLingeringPotionSplash());
            case AREA_EFFECT_CLOUD_APPLY -> cloud(event.getAreaEffectCloudApply());
            case SPAWNER_SPAWN -> spawner(event.getSpawnerSpawn());
            case ENTITY_UNLEASH -> unleash(event.getEntityUnleash());
            case PLAYER_LEASH_ENTITY -> leash(event.getPlayerLeashEntity());
            case ENTITY_MOUNT -> mount(event.getEntityMount());
            case ENTITY_TAME -> tame(event.getEntityTame());
            case ITEM_DESPAWN -> despawn(event.getItemDespawn());
            case ITEM_MERGE -> merge(event.getItemMerge());
            case SLIME_SPLIT -> split(event.getSlimeSplit());
            case ENTITY_DISMOUNT -> dismount(event.getEntityDismount());
            case VEHICLE_ENTER -> enter(event.getVehicleEnter());
            case VEHICLE_EXIT -> exit(event.getVehicleExit());
            case VEHICLE_DAMAGE -> damageVehicle(event.getVehicleDamage());
            case VEHICLE_DESTROY -> destroyVehicle(event.getVehicleDestroy());
            default -> null;
        };
    }

    private static Entity optional(boolean given, patchbukkit.entity.EntityState state) {
        return given ? ShadowEntities.of(state) : null;
    }

    static DamageSource source(Entity victim, patchbukkit.events.DamageSource data) {
        ResourceKey<DamageType> type = ResourceKey.create(Registries.DAMAGE_TYPE, Identifier.parse(data.getType()));
        Vec3 position = data.hasPosition()
            ? new Vec3(data.getPosition().getX(), data.getPosition().getY(), data.getPosition().getZ()) : null;
        DamageSource source = new DamageSource(
            victim.registryAccess().lookupOrThrow(Registries.DAMAGE_TYPE).getOrThrow(type),
            optional(data.hasDirectEntity(), data.getDirectEntity()),
            optional(data.hasCausingEntity(), data.getCausingEntity()),
            position
        );
        if (!data.hasBlock()) return source;
        var block = data.getBlock().getPosition();
        return source.eventBlockDamager(victim.level(), BlockPos.containing(block.getX(), block.getY(), block.getZ()));
    }

    // ---- Damage ----

    private static Fired damage(patchbukkit.events.EntityDamageEvent data) {
        Entity victim = ShadowEntities.of(data.getEntity());
        DamageSource source = source(victim, data.getSource());
        Map<DamageModifier, Function<? super Double, Double>> parts = data.hasDefense()
            ? defense((LivingEntity) victim, source, data.getDefense())
            : new EnumMap<>(Map.of(DamageModifier.BASE, base -> -0.0));
        EntityDamageEvent event = damageEvent(victim, source, modifiers(parts, data.getDamage()), parts);
        return new Fired(event, answer -> {
            if (event.isCancelled()) {
                victim.lastDamageCancelled = true;
            } else {
                victim.getBukkitEntity().setLastDamageCause(event);
            }
            double expected = modifiers(parts, event.getDamage()).values().stream().mapToDouble(Double::doubleValue).sum();
            double adjustment = event.getFinalDamage() - Math.max(expected, 0.0);
            answer.setEntityDamage(data.toBuilder()
                .setDamage((float) event.getDamage())
                .setAdjustment(Math.abs(adjustment) < ROUNDING ? 0.0F : (float) adjustment));
        });
    }

    /** The parts in the order in which LivingEntity.handleEntityDamage works them out, each from what the ones before leave. */
    private static final List<DamageModifier> ORDER = List.of(
        DamageModifier.INVULNERABILITY_REDUCTION, DamageModifier.FREEZING, DamageModifier.HARD_HAT, DamageModifier.BLOCKING,
        DamageModifier.ARMOR, DamageModifier.RESISTANCE, DamageModifier.MAGIC, DamageModifier.ABSORPTION
    );

    private static Map<DamageModifier, Double> modifiers(
        Map<DamageModifier, Function<? super Double, Double>> parts, double damage
    ) {
        Map<DamageModifier, Double> modifiers = new EnumMap<>(DamageModifier.class);
        modifiers.put(DamageModifier.BASE, damage);
        float left = (float) damage;
        for (DamageModifier part : ORDER) {
            if (!parts.containsKey(part)) continue;
            double change = parts.get(part).apply((double) left);
            modifiers.put(part, change);
            left += (float) change;
        }
        return modifiers;
    }

    private static Map<DamageModifier, Function<? super Double, Double>> defense(
        LivingEntity victim, DamageSource source, DamageDefense defense
    ) {
        float last = defense.getLastDamage();
        Map<DamageModifier, Function<? super Double, Double>> parts = new EnumMap<>(DamageModifier.class);
        parts.put(DamageModifier.BASE, damage -> -0.0);
        parts.put(DamageModifier.INVULNERABILITY_REDUCTION,
            damage -> last == 0.0F || damage.floatValue() < last ? 0.0 : (double) -last);
        if (source.is(DamageTypeTags.IS_FREEZING)) {
            parts.put(DamageModifier.FREEZING, damage -> damage * (defense.getFreezingFactor() - 1.0));
        }
        if (source.is(DamageTypeTags.DAMAGES_HELMET)) {
            parts.put(DamageModifier.HARD_HAT, damage -> damage * (defense.getHelmetFactor() - 1.0));
        }
        if (victim instanceof Player) {
            parts.put(DamageModifier.BLOCKING, damage -> (double) -blocked(defense, damage.floatValue()));
        }
        ItemStackWeapon weapon = new ItemStackWeapon(defense, source);
        parts.put(DamageModifier.ARMOR, damage -> -(damage - weapon.afterArmor(victim, damage.floatValue())));
        parts.put(DamageModifier.RESISTANCE, damage -> defense.getResistanceLevel() == 0
            ? -0.0 : -(damage - Math.max(damage.floatValue() * (25 - defense.getResistanceLevel() * 5) / 25.0F, 0.0F)));
        parts.put(DamageModifier.MAGIC, damage -> {
            if (damage <= 0.0 || defense.getProtection() <= 0.0F) return -0.0;
            return -(damage - CombatRules.getDamageAfterMagicAbsorb(damage.floatValue(), defense.getProtection()));
        });
        parts.put(DamageModifier.ABSORPTION,
            damage -> -Math.max(damage - Math.max(damage - defense.getAbsorption(), 0.0), 0.0));
        return parts;
    }

    private static float blocked(DamageDefense defense, float damage) {
        float blocked = 0.0F;
        for (DamageReduction reduction : defense.getBlockingList()) {
            blocked += Math.clamp(reduction.getBase() + reduction.getFactor() * damage, 0.0F, damage);
        }
        return Math.clamp(blocked, 0.0F, damage);
    }

    /** Some enchantments of a weapon get through armor. The one that hit may no longer be in the hand. */
    private record ItemStackWeapon(DamageDefense defense, DamageSource source) {
        float afterArmor(LivingEntity victim, float damage) {
            if (source.is(DamageTypeTags.BYPASSES_ARMOR)) return damage;
            net.minecraft.world.item.ItemStack weapon =
                defense.hasWeapon() ? Convert.item(defense.getWeapon()) : net.minecraft.world.item.ItemStack.EMPTY;
            DamageSource armed = new DamageSource(source.typeHolder(), source.getDirectEntity(), source.getEntity()) {
                @Override
                public net.minecraft.world.item.ItemStack getWeaponItem() {
                    return weapon.isEmpty() ? null : weapon;
                }
            };
            return CombatRules.getDamageAfterAbsorb(victim, damage, armed, defense.getArmor(), defense.getArmorToughness());
        }
    }

    /** The class of the event and the cause as in CraftEventFactory.handleEntityDamageEvent, which would fire it itself. */
    private static EntityDamageEvent damageEvent(
        Entity victim,
        DamageSource source,
        Map<DamageModifier, Double> modifiers,
        Map<DamageModifier, Function<? super Double, Double>> parts
    ) {
        org.bukkit.entity.Entity entity = victim.getBukkitEntity();
        CraftDamageSource bukkit = new CraftDamageSource(source);
        Entity damager = source.getDirectEntity();
        if (damager != null) {
            return new EntityDamageByEntityEvent(
                damager.getBukkitEntity(), entity, causeByEntity(source, damager), bukkit, modifiers, parts, source.isCritical());
        }
        boolean hurtByPlace = source.is(DamageTypes.FELL_OUT_OF_WORLD) || source.is(DamageTypes.LAVA)
            || source.is(DamageTypes.BAD_RESPAWN_POINT);
        if (hurtByPlace || source.eventBlockDamager() != null) {
            return new EntityDamageByBlockEvent(
                source.eventBlockDamager(), source.causingBlockSnapshot(), entity, causeByBlock(source), bukkit, modifiers, parts);
        }
        return new EntityDamageEvent(entity, cause(source), bukkit, modifiers, parts);
    }

    private static DamageCause causeByEntity(DamageSource source, Entity damager) {
        if (source.is(DamageTypes.FIREWORKS) || source.is(DamageTypes.EXPLOSION) || source.is(DamageTypes.PLAYER_EXPLOSION)) {
            return damager instanceof PrimedTnt ? DamageCause.BLOCK_EXPLOSION : DamageCause.ENTITY_EXPLOSION;
        }
        if (damager instanceof Projectile) {
            return damager.getBukkitEntity() instanceof ThrownPotion ? DamageCause.MAGIC : DamageCause.PROJECTILE;
        }
        if (source.is(DamageTypes.THORNS)) return DamageCause.THORNS;
        if (source.is(DamageTypes.SONIC_BOOM)) return DamageCause.SONIC_BOOM;
        if (source.is(DamageTypes.FALLING_STALACTITE) || source.is(DamageTypes.FALLING_BLOCK) || source.is(DamageTypes.FALLING_ANVIL)) {
            return DamageCause.FALLING_BLOCK;
        }
        if (source.is(DamageTypes.LIGHTNING_BOLT)) return DamageCause.LIGHTNING;
        if (source.is(DamageTypes.DRAGON_BREATH)) return DamageCause.DRAGON_BREATH;
        if (source.is(DamageTypes.MAGIC)) return DamageCause.MAGIC;
        return DamageCause.ENTITY_ATTACK;
    }

    private static DamageCause causeByBlock(DamageSource source) {
        if (source.is(DamageTypes.FELL_OUT_OF_WORLD)) return DamageCause.VOID;
        if (source.is(DamageTypes.LAVA)) return DamageCause.LAVA;
        if (source.is(DamageTypes.IN_FIRE)) return DamageCause.FIRE;
        if (source.is(DamageTypes.MAGIC)) return DamageCause.MAGIC;
        if (source.is(DamageTypes.BAD_RESPAWN_POINT)) return DamageCause.BLOCK_EXPLOSION;
        for (var touch : List.of(DamageTypes.CACTUS, DamageTypes.SWEET_BERRY_BUSH, DamageTypes.STALAGMITE,
            DamageTypes.HOT_FLOOR, DamageTypes.CAMPFIRE)) {
            if (source.is(touch)) return DamageCause.CONTACT;
        }
        return DamageCause.CUSTOM;
    }

    private static final Map<ResourceKey<DamageType>, DamageCause> CAUSES = Map.ofEntries(
        Map.entry(DamageTypes.STARVE, DamageCause.STARVATION),
        Map.entry(DamageTypes.WITHER, DamageCause.WITHER),
        Map.entry(DamageTypes.IN_WALL, DamageCause.SUFFOCATION),
        Map.entry(DamageTypes.DROWN, DamageCause.DROWNING),
        Map.entry(DamageTypes.ON_FIRE, DamageCause.FIRE_TICK),
        Map.entry(DamageTypes.MAGIC, DamageCause.MAGIC),
        Map.entry(DamageTypes.FALL, DamageCause.FALL),
        Map.entry(DamageTypes.FLY_INTO_WALL, DamageCause.FLY_INTO_WALL),
        Map.entry(DamageTypes.CRAMMING, DamageCause.CRAMMING),
        Map.entry(DamageTypes.DRY_OUT, DamageCause.DRYOUT),
        Map.entry(DamageTypes.FREEZE, DamageCause.FREEZE),
        Map.entry(DamageTypes.GENERIC_KILL, DamageCause.KILL),
        Map.entry(DamageTypes.OUTSIDE_BORDER, DamageCause.WORLD_BORDER)
    );

    private static DamageCause cause(DamageSource source) {
        return source.typeHolder().unwrapKey().map(CAUSES::get).orElse(DamageCause.CUSTOM);
    }

    // ---- Death ----

    private static Fired death(patchbukkit.events.EntityDeathEvent data) {
        LivingEntity victim = (LivingEntity) ShadowEntities.of(data.getEntity());
        List<ItemStack> drops = new ArrayList<>(data.getDropsCount());
        for (patchbukkit.itemstack.ItemStack drop : data.getDropsList()) {
            drops.add(CraftItemStack.asBukkitMirror(Convert.item(drop)));
        }
        EntityDeathEvent event = new EntityDeathEvent(
            (org.bukkit.entity.LivingEntity) victim.getBukkitEntity(),
            new CraftDamageSource(source(victim, data.getSource())),
            drops,
            data.getDroppedExp()
        );
        // It reads the greatest health and the age from the object itself.
        ShadowEntities.refresh(victim, true);
        try {
            POPULATE_DEATH.invoke(null, victim, event);
        } catch (IllegalAccessException | InvocationTargetException e) {
            throw new IllegalStateException(e);
        }
        event.setReviveHealth(data.getReviveHealth());
        return new Fired(event, answer -> {
            patchbukkit.events.EntityDeathEvent.Builder changed = data.toBuilder().clearDrops();
            for (ItemStack drop : event.getDrops()) {
                if (drop != null && !drop.isEmpty()) changed.addDrops(Convert.item(CraftItemStack.asNMSCopy(drop)));
            }
            answer.setEntityDeath(changed
                .setDroppedExp(event.getDroppedExp())
                .setReviveHealth((float) event.getReviveHealth()));
        });
    }

    // ---- Health and effects ----

    private static org.bukkit.entity.Entity bukkit(patchbukkit.entity.EntityState state) {
        return ShadowEntities.of(state).getBukkitEntity();
    }

    private static org.bukkit.entity.LivingEntity living(patchbukkit.entity.EntityState state) {
        return (org.bukkit.entity.LivingEntity) bukkit(state);
    }

    private static Fired heal(patchbukkit.events.EntityRegainHealthEvent data) {
        EntityRegainHealthEvent event = new EntityRegainHealthEvent(
            bukkit(data.getEntity()), data.getAmount(), RegainReason.valueOf(data.getReason()), data.getFast());
        return new Fired(event, answer -> answer.setEntityRegainHealth(data.toBuilder().setAmount((float) event.getAmount())));
    }

    private static PotionEffect effect(boolean given, patchbukkit.entity.PotionEffect effect) {
        if (!given) return null;
        PotionEffectType type = Registry.MOB_EFFECT.getOrThrow(NamespacedKey.fromString(effect.getType()));
        return new PotionEffect(
            type, effect.getDuration(), effect.getAmplifier(), effect.getAmbient(), effect.getParticles(), effect.getIcon());
    }

    private static Fired effect(patchbukkit.events.EntityPotionEffectEvent data) {
        PotionEffect old = effect(data.hasOldEffect(), data.getOldEffect());
        PotionEffect added = effect(data.hasNewEffect(), data.getNewEffect());
        EntityPotionEffectEvent.Action action;
        if (added != null) {
            action = old == null ? EntityPotionEffectEvent.Action.ADDED : EntityPotionEffectEvent.Action.CHANGED;
        } else {
            action = data.getCleared() ? EntityPotionEffectEvent.Action.CLEARED : EntityPotionEffectEvent.Action.REMOVED;
        }
        EntityPotionEffectEvent event = new EntityPotionEffectEvent(
            living(data.getEntity()), old, added, data.hasSource() ? bukkit(data.getSource()) : null,
            EntityPotionEffectEvent.Cause.valueOf(data.getCause()), action, data.getOverride());
        return new Fired(event, answer ->
            answer.setEntityPotionEffect(data.toBuilder().setOverride(event.isOverride())));
    }

    private static Fired combust(patchbukkit.events.EntityCombustEvent data) {
        org.bukkit.entity.Entity entity = bukkit(data.getEntity());
        EntityCombustEvent event;
        if (data.hasByEntity()) {
            event = new EntityCombustByEntityEvent(bukkit(data.getByEntity()), entity, data.getDuration());
        } else if (data.hasByBlock()) {
            event = new EntityCombustByBlockEvent(block(entity.getWorld(), data.getByBlock()), entity, data.getDuration());
        } else {
            event = new EntityCombustEvent(entity, data.getDuration());
        }
        return new Fired(event, answer -> answer.setEntityCombust(data.toBuilder().setDuration(event.getDuration())));
    }

    private static Fired power(patchbukkit.events.CreeperPowerEvent data) {
        return new Fired(new CreeperPowerEvent(
            (Creeper) bukkit(data.getEntity()), (LightningStrike) bukkit(data.getLightning()), PowerCause.LIGHTNING));
    }

    // ---- Targets ----

    private static Fired target(patchbukkit.events.EntityTargetEvent data) {
        EntityTargetLivingEntityEvent event = new EntityTargetLivingEntityEvent(
            bukkit(data.getEntity()), data.hasTarget() ? living(data.getTarget()) : null, TargetReason.valueOf(data.getReason()));
        return new Fired(event, answer -> {
            patchbukkit.events.EntityTargetEvent.Builder changed = data.toBuilder().clearTarget();
            if (event.getTarget() != null) changed.setTarget(id(event.getTarget()));
            answer.setEntityTarget(changed);
        });
    }

    /** Enough for the server to find the entity again. */
    private static patchbukkit.entity.EntityState id(org.bukkit.entity.Entity entity) {
        return patchbukkit.entity.EntityState.newBuilder().setId(entity.getEntityId()).build();
    }

    // ---- Blocks ----

    private static Block block(org.bukkit.World world, patchbukkit.events.BlockPosition position) {
        return world.getBlockAt(position.getX(), position.getY(), position.getZ());
    }

    // ---- Potions ----

    /** What a potion hit. */
    private record Hit(org.bukkit.entity.Entity entity, Block block, BlockFace face) {
        static Hit of(org.bukkit.entity.Entity potion, patchbukkit.events.SplashHit hit) {
            return new Hit(
                hit.hasEntity() ? bukkit(hit.getEntity()) : null,
                hit.hasBlock() ? EntityEvents.block(potion.getWorld(), hit.getBlock()) : null,
                hit.hasBlock() ? BlockFace.valueOf(hit.getFace()) : null
            );
        }
    }

    private static Fired splash(patchbukkit.events.PotionSplashEvent data) {
        ThrownPotion potion = (ThrownPotion) bukkit(data.getPotion());
        Hit hit = Hit.of(potion, data.getHit());
        Map<org.bukkit.entity.LivingEntity, Double> affected = new HashMap<>();
        for (patchbukkit.events.Splashed splashed : data.getAffectedList()) {
            affected.put(living(splashed.getEntity()), splashed.getIntensity());
        }
        PotionSplashEvent event = new PotionSplashEvent(potion, hit.entity(), hit.block(), hit.face(), affected);
        return new Fired(event, answer -> {
            patchbukkit.events.PotionSplashEvent.Builder changed = data.toBuilder().clearAffected();
            for (org.bukkit.entity.LivingEntity entity : event.getAffectedEntities()) {
                changed.addAffected(patchbukkit.events.Splashed.newBuilder()
                    .setEntity(id(entity)).setIntensity(event.getIntensity(entity)));
            }
            answer.setPotionSplash(changed);
        });
    }

    private static Fired linger(patchbukkit.events.LingeringPotionSplashEvent data) {
        ThrownPotion potion = (ThrownPotion) bukkit(data.getPotion());
        Hit hit = Hit.of(potion, data.getHit());
        return new Fired(new LingeringPotionSplashEvent(
            potion, hit.entity(), hit.block(), hit.face(), (AreaEffectCloud) bukkit(data.getCloud())));
    }

    private static Fired cloud(patchbukkit.events.AreaEffectCloudApplyEvent data) {
        List<org.bukkit.entity.LivingEntity> affected = new ArrayList<>(data.getAffectedCount());
        for (patchbukkit.entity.EntityState entity : data.getAffectedList()) affected.add(living(entity));
        AreaEffectCloudApplyEvent event = new AreaEffectCloudApplyEvent((AreaEffectCloud) bukkit(data.getEntity()), affected);
        return new Fired(event, answer -> {
            patchbukkit.events.AreaEffectCloudApplyEvent.Builder changed = data.toBuilder().clearAffected();
            for (org.bukkit.entity.LivingEntity entity : event.getAffectedEntities()) changed.addAffected(id(entity));
            answer.setAreaEffectCloudApply(changed);
        });
    }

    // ---- Leashes ----

    private static Fired unleash(patchbukkit.events.EntityUnleashEvent data) {
        org.bukkit.entity.Entity entity = bukkit(data.getEntity());
        EntityUnleashEvent event = data.hasPlayer()
            ? new PlayerUnleashEntityEvent(entity, Convert.player(data.getPlayer()), BlockEvents.hand(data.getOffHand()), data.getDropLeash())
            : new EntityUnleashEvent(
                entity, UnleashReason.valueOf(data.getReason().toUpperCase(Locale.ROOT)), data.getDropLeash());
        return new Fired(event, answer -> answer.setEntityUnleash(data.toBuilder().setDropLeash(event.isDropLeash())));
    }

    private static Fired leash(patchbukkit.events.PlayerLeashEntityEvent data) {
        return new Fired(new PlayerLeashEntityEvent(
            bukkit(data.getEntity()), bukkit(data.getHolder()), Convert.player(data.getPlayerUuid()), BlockEvents.hand(data.getOffHand())));
    }

    // ---- Riding and vehicles ----

    private static Fired tame(patchbukkit.events.EntityTameEvent data) {
        return new Fired(new EntityTameEvent(
            (org.bukkit.entity.LivingEntity) bukkit(data.getEntity()), Convert.player(data.getOwnerUuid())));
    }

    private static Fired despawn(patchbukkit.events.ItemDespawnEvent data) {
        Item item = (Item) bukkit(data.getItem());
        return new Fired(new ItemDespawnEvent(item, item.getLocation()));
    }

    private static Fired merge(patchbukkit.events.ItemMergeEvent data) {
        return new Fired(new ItemMergeEvent((Item) bukkit(data.getItem()), (Item) bukkit(data.getTarget())));
    }

    private static Fired split(patchbukkit.events.SlimeSplitEvent data) {
        SlimeSplitEvent event = new SlimeSplitEvent((AbstractCubeMob) bukkit(data.getEntity()), data.getCount());
        return new Fired(event, answer -> answer.setSlimeSplit(data.toBuilder().setCount(event.getCount())));
    }

    private static Fired mount(patchbukkit.events.EntityMountEvent data) {
        return new Fired(new EntityMountEvent(bukkit(data.getEntity()), bukkit(data.getMount())));
    }

    private static Fired dismount(patchbukkit.events.EntityDismountEvent data) {
        return new Fired(new EntityDismountEvent(bukkit(data.getEntity()), bukkit(data.getDismounted())));
    }

    private static Fired enter(patchbukkit.events.VehicleEnterEvent data) {
        return bukkit(data.getVehicle()) instanceof Vehicle vehicle
            && bukkit(data.getEntered()) instanceof org.bukkit.entity.LivingEntity entered
            ? new Fired(new VehicleEnterEvent(vehicle, entered)) : Fired.NOT_FOR_PLUGINS;
    }

    private static Fired exit(patchbukkit.events.VehicleExitEvent data) {
        return bukkit(data.getVehicle()) instanceof Vehicle vehicle
            && bukkit(data.getExited()) instanceof org.bukkit.entity.LivingEntity exited
            ? new Fired(new VehicleExitEvent(vehicle, exited)) : Fired.NOT_FOR_PLUGINS;
    }

    private static Fired damageVehicle(patchbukkit.events.VehicleDamageEvent data) {
        Entity vehicle = ShadowEntities.of(data.getVehicle());
        CraftDamageSource source = new CraftDamageSource(source(vehicle, data.getSource()));
        VehicleDamageEvent event = new VehicleDamageEvent(
            (Vehicle) vehicle.getBukkitEntity(), source, source.getCausingEntity(), data.getDamage());
        return new Fired(event, answer -> answer.setVehicleDamage(data.toBuilder().setDamage(event.getDamage())));
    }

    private static Fired destroyVehicle(patchbukkit.events.VehicleDestroyEvent data) {
        Entity vehicle = ShadowEntities.of(data.getVehicle());
        CraftDamageSource source = new CraftDamageSource(source(vehicle, data.getSource()));
        return new Fired(new VehicleDestroyEvent((Vehicle) vehicle.getBukkitEntity(), source, source.getCausingEntity()));
    }

    // ---- Spawning ----

    private static Fired spawner(patchbukkit.events.SpawnerSpawnEvent data) {
        Entity entity = ShadowEntities.of(data.getEntity());
        ShadowEntities.setSpawnReason(entity, SpawnReason.SPAWNER);
        org.bukkit.entity.Entity spawned = entity.getBukkitEntity();
        return new Fired(new SpawnerSpawnEvent(
            spawned, block(spawned.getWorld(), data.getSpawner()).getState() instanceof CreatureSpawner state ? state : null));
    }

    private static Fired spawn(patchbukkit.events.EntitySpawnEvent data) {
        Entity entity = ShadowEntities.of(data.getEntity());
        SpawnReason reason = SpawnReason.valueOf(data.getReason().toUpperCase(Locale.ROOT));
        ShadowEntities.setSpawnReason(entity, reason);
        // Like CraftEventFactory.doEntityAddEventCalling.
        org.bukkit.event.Event event = switch (entity.getBukkitEntity()) {
            case org.bukkit.entity.LivingEntity living -> new CreatureSpawnEvent(living, reason);
            case Item item -> new ItemSpawnEvent(item);
            case org.bukkit.entity.Projectile projectile -> new ProjectileLaunchEvent(projectile);
            case Vehicle vehicle -> new VehicleCreateEvent(vehicle);
            case org.bukkit.entity.Entity other -> new EntitySpawnEvent(other);
        };
        return new Fired(event, answer -> {});
    }
}
