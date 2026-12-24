package org.patchbukkit.bootstrap;

import com.google.protobuf.ByteString;
import com.mojang.logging.LogUtils;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.VarHandle;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Supplier;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.resources.Identifier;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.tags.FluidTags;
import net.minecraft.util.ProblemReporter;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityFluidInteraction;
import net.minecraft.world.entity.EntityReference;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LightningBolt;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.ai.attributes.AttributeInstance;
import net.minecraft.world.entity.ai.attributes.AttributeModifier;
import net.minecraft.world.entity.projectile.FishingHook;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.DispenserBlockEntity;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.level.storage.TagValueOutput;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.projectiles.CraftBlockProjectileSource;
import org.bukkit.event.entity.CreatureSpawnEvent.SpawnReason;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.bridge.NativeCall;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.network.ShadowPlayers;
import org.slf4j.Logger;
import patchbukkit.entity.Attribute;
import patchbukkit.entity.ChangeEntityRequest;
import patchbukkit.entity.ChangePassengerRequest;
import patchbukkit.entity.EntityCalls;
import patchbukkit.entity.EntityData;
import patchbukkit.entity.EntityIds;
import patchbukkit.entity.EntityQuery;
import patchbukkit.entity.EntityState;
import patchbukkit.entity.LivingState;
import patchbukkit.entity.SpawnEntityRequest;
import patchbukkit.entity.SpawnedEntity;

/**
 * Paper's objects for the entities of the server. They do not tick and hold nothing of their own:
 * before a plugin reads one it is brought up to date, and what a plugin changed goes to the server
 * as one message.
 */
public final class ShadowEntities {

    private static final Logger LOGGER = LogUtils.getLogger();

    /** Saved values that travel in {@link EntityState} or as attributes, and those that only Paper needs. */
    private static final Set<String> NOT_IN_NBT = Set.of(
        "AbsorptionAmount", "Bukkit.updateLevel", "Health", "Motion", "Passengers", "Pos", "Rotation",
        "Spigot.ticksLived", "UUID", "WorldUUIDLeast", "WorldUUIDMost", "active_effects", "attributes", "id",
        "invulnerable_time", "last_hurt_by_player_memory_time", "ticks_since_last_hurt_by_mob"
    );

    /** What a player shares with all other entities. The rest of a player has calls of its own. */
    private static final Set<String> OF_PLAYERS = Set.of(
        "Air", "CustomName", "CustomNameVisible", "FallFlying", "Fire", "Glowing", "HasVisualFire", "Invulnerable",
        "NoGravity", "PortalCooldown", "Silent", "Tags", "TicksFrozen", "fall_distance"
    );

    private static final int CLEANUP_INTERVAL = 20;

    private static final VarHandle PASSENGER_VEHICLE = field(Entity.class, "vehicle", Entity.class);
    private static final VarHandle REMOVAL_REASON = field(Entity.class, "removalReason", Entity.RemovalReason.class);
    private static final VarHandle FIRE_TICKS = field(Entity.class, "remainingFireTicks", int.class);
    private static final VarHandle INVULNERABLE = field(Entity.class, "permanentlyInvulnerable", boolean.class);
    private static final VarHandle PORTAL_COOLDOWN = field(Entity.class, "portalCooldown", int.class);
    private static final VarHandle TAGS = field(Entity.class, "tags", Set.class);
    private static final VarHandle FLUIDS = field(Entity.class, "fluidInteraction", EntityFluidInteraction.class);
    private static final VarHandle POSE = staticField(Entity.class, "DATA_POSE", EntityDataAccessor.class);
    private static final VarHandle AIR = staticField(Entity.class, "DATA_AIR_SUPPLY_ID", EntityDataAccessor.class);
    private static final VarHandle STINGERS = staticField(LivingEntity.class, "DATA_STINGER_COUNT_ID", EntityDataAccessor.class);
    private static final VarHandle ABSORPTION = field(LivingEntity.class, "absorptionAmount", float.class);
    private static final VarHandle EFFECTS = field(LivingEntity.class, "activeEffects", Map.class);
    private static final VarHandle NO_ACTION_TIME = field(LivingEntity.class, "noActionTime", int.class);
    private static final VarHandle TARGET = field(Mob.class, "target", LivingEntity.class);
    private static final FluidTrackers TRACKERS = new FluidTrackers();

    private static final Map<UUID, Shadow> SHADOWS = new ConcurrentHashMap<>();
    /** While an object gets its values, its own methods must not ask the server or tell it anything. */
    private static final ThreadLocal<Integer> LOADING = ThreadLocal.withInitial(() -> 0);
    /** What the thread is changing. The innermost is the first. */
    private static final ThreadLocal<Deque<Change>> CHANGES = ThreadLocal.withInitial(ArrayDeque::new);

    private static int untilCleanup = CLEANUP_INTERVAL;

    private ShadowEntities() {}

    private static final class Shadow {
        final Entity entity;
        /** Which state of the server the object has. See {@link NativeCall#version()}. */
        volatile long state = -1;
        volatile long data = -1;
        EntityData loaded;

        Shadow(Entity entity) {
            this.entity = entity;
        }
    }

    /** A plugin's call that changes an entity. */
    static final class Change {
        final Shadow shadow;
        Snapshot before;
        boolean suspended;

        Change(Shadow shadow) {
            this.shadow = shadow;
        }
    }

    private record Snapshot(ChangeEntityRequest state, CompoundTag nbt, Map<String, Attribute> attributes, List<?> synced) {}

    // ---- Finding ----

    /** The object of an entity the server told us about. */
    public static Entity of(EntityState state) {
        Shadow shadow = shadow(state);
        apply(shadow, state);
        return shadow.entity;
    }

    static List<Entity> find(EntityQuery query) {
        List<Entity> found = new ArrayList<>();
        for (EntityState state : EntityCalls.findEntities(query).getEntitiesList()) {
            // A player that has not joined yet is not there for plugins.
            boolean isUnknown = state.getType().equals("minecraft:player")
                && ShadowPlayers.find(BridgeUtils.convertUuid(state.getUuid())) == null;
            if (!isUnknown) found.add(of(state));
        }
        return found;
    }

    /** The entity that an event names, or {@code null} if it is gone. */
    public static org.bukkit.entity.Entity named(UUID id) {
        return named(EntityQuery.newBuilder().setUuid(BridgeUtils.convertUuid(id)));
    }

    public static org.bukkit.entity.Entity named(int id) {
        return named(EntityQuery.newBuilder().setId(id));
    }

    private static org.bukkit.entity.Entity named(EntityQuery.Builder query) {
        List<Entity> found = find(query.build());
        return found.isEmpty() ? null : found.getFirst().getBukkitEntity();
    }

    /** An entity another one refers to. A known one need not be up to date yet. */
    private static Entity reference(patchbukkit.common.UUID id) {
        Shadow known = SHADOWS.get(BridgeUtils.convertUuid(id));
        if (known != null) return known.entity;
        List<Entity> found = find(EntityQuery.newBuilder().setUuid(id).build());
        return found.isEmpty() ? null : found.getFirst();
    }

    private static Shadow shadow(EntityState state) {
        UUID uuid = BridgeUtils.convertUuid(state.getUuid());
        Shadow known = SHADOWS.get(uuid);
        if (state.getType().equals("minecraft:player")) {
            Entity player = ShadowPlayers.find(uuid);
            if (player == null) throw new IllegalStateException("Java has no player " + uuid);
            return known != null && known.entity == player ? known : put(uuid, player);
        }
        if (known != null && known.entity.getRemovalReason() == null) return known;
        return create(uuid, state);
    }

    private static Shadow put(UUID uuid, Entity entity) {
        Shadow shadow = new Shadow(entity);
        SHADOWS.put(uuid, shadow);
        // That of a player belongs to ShadowPlayers.
        if (!(entity instanceof ServerPlayer)) loading(() -> PersistentData.install(entity.getBukkitEntity()));
        return shadow;
    }

    private static synchronized Shadow create(UUID uuid, EntityState state) {
        Shadow known = SHADOWS.get(uuid);
        if (known != null && known.entity.getRemovalReason() == null) return known;
        if (known != null) retire(known.entity);
        Entity entity = loading(() -> {
            EntityType<?> type = BuiltInRegistries.ENTITY_TYPE.getOptional(Identifier.parse(state.getType()))
                .orElseThrow(() -> new IllegalArgumentException("Paper has no entity " + state.getType()));
            Entity created = type.create(level(state), EntitySpawnReason.LOAD);
            if (created == null) throw new IllegalArgumentException("Paper can't make a " + state.getType());
            created.setId(state.getId());
            created.setUUID(uuid);
            return created;
        });
        Mirrors.attach(entity);
        entity.registerScheduler();
        return put(uuid, entity);
    }

    private static ServerLevel level(EntityState state) {
        return ((CraftWorld) Convert.world(state.getWorld())).getHandle();
    }

    /** The one of an entity that is on the server, or {@code null}. */
    private static Shadow existing(Entity entity) {
        Shadow shadow = SHADOWS.get(entity.getUUID());
        if (shadow != null && shadow.entity == entity) return shadow;
        if (entity instanceof ServerPlayer player && ShadowPlayers.find(player.getUUID()) == player) {
            return put(player.getUUID(), player);
        }
        return null;
    }

    static boolean isShadow(Entity entity) {
        return existing(entity) != null;
    }

    // ---- Spawning ----

    /** Instead of giving the entity to Paper's lists. Its events have been called. */
    public static boolean spawn(Entity entity) {
        UUID uuid = entity.getUUID();
        Shadow known = SHADOWS.get(uuid);
        if (known != null && known.entity.getRemovalReason() == null) return false;
        if (known != null) retire(known.entity);
        Entity vehicle = entity.getVehicle();
        List<Entity> passengers = entity.getPassengers();
        Snapshot snapshot = snapshot(entity);
        CompoundTag nbt = snapshot.nbt();
        if (entity instanceof LivingEntity living && !living.getActiveEffects().isEmpty()) {
            nbt.store("active_effects", net.minecraft.world.effect.MobEffectInstance.CODEC.listOf(),
                List.copyOf(living.getActiveEffects()));
        }
        SpawnedEntity spawned = EntityCalls.spawnEntity(SpawnEntityRequest.newBuilder()
            .setType(EntityType.getKey(entity.getType()).toString())
            .setWorld(BridgeUtils.convertUuid(entity.level().getWorld().getUID()))
            .setPosition(vector(entity.position()))
            .setReason(entity.spawnReason == null ? "DEFAULT" : entity.spawnReason.name())
            .setData(snapshot.state().toBuilder().setNbt(bytes(nbt)).addAllAttributes(snapshot.attributes().values()))
            .setVisualOnly(entity instanceof LightningBolt bolt && bolt.isEffect)
            .build());
        if (!spawned.hasEntity()) {
            entity.discard(null);
            return false;
        }
        Shadow shadow = put(uuid, entity);
        // The server has the items now.
        Mirrors.attach(entity);
        entity.registerScheduler();
        apply(shadow, spawned.getEntity());
        if (vehicle != null && isShadow(vehicle)) ride(vehicle, entity);
        for (Entity passenger : passengers) {
            ((ServerLevel) entity.level()).addFreshEntity(passenger, entity.spawnReason);
        }
        return true;
    }

    private static void ride(Entity vehicle, Entity passenger) {
        EntityCalls.changePassenger(ChangePassengerRequest.newBuilder()
            .setVehicle(BridgeUtils.convertUuid(vehicle.getUUID()))
            .setPassenger(BridgeUtils.convertUuid(passenger.getUUID()))
            .setAdd(true)
            .build());
    }

    /** Saved with the entity, like on Paper. */
    public static void setSpawnReason(Entity entity, SpawnReason reason) {
        entity.spawnReason = reason;
        CompoundTag tag = new CompoundTag();
        tag.putString("Paper.SpawnReason", reason.name());
        EntityCalls.changeEntity(request(entity).setNbt(bytes(tag)).build());
    }

    // ---- Reading ----

    /** Brings the object up to date before a plugin reads it. */
    static void refresh(Entity entity, boolean data) {
        if (LOADING.get() > 0) return;
        Shadow shadow = existing(entity);
        if (shadow == null || entity.getRemovalReason() != null || isChanging(shadow)) return;
        refresh(shadow, data);
    }

    private static void refresh(Shadow shadow, boolean data) {
        // Other threads do not see when something changes, so they always ask.
        boolean known = Bukkit.isPrimaryThread();
        long version = NativeCall.version();
        if (known && (data ? shadow.data : shadow.state) == version) return;
        patchbukkit.common.UUID id = BridgeUtils.convertUuid(shadow.entity.getUUID());
        List<EntityState> found = EntityCalls.findEntities(EntityQuery.newBuilder().setUuid(id).build()).getEntitiesList();
        if (found.isEmpty()) {
            gone(shadow);
            return;
        }
        apply(shadow, found.getFirst());
        if (!data) return;
        // It resets what is in the state, which comes from there again.
        if (load(shadow, EntityCalls.getEntityData(id))) apply(shadow, found.getFirst());
        shadow.data = version;
    }

    private static boolean isChanging(Shadow shadow) {
        for (Change change : CHANGES.get()) {
            if (change.shadow == shadow && !change.suspended) return true;
        }
        return false;
    }

    private static void gone(Shadow shadow) {
        Entity entity = shadow.entity;
        if (entity instanceof ServerPlayer) return;
        entity.valid = false;
        entity.inWorld = false;
        if (entity.getRemovalReason() == null) {
            boolean died = entity instanceof LivingEntity living && living.getHealth() <= 0.0F;
            REMOVAL_REASON.set(entity, died ? Entity.RemovalReason.KILLED : Entity.RemovalReason.DISCARDED);
        }
    }

    /** A plugin sees at once that the entity it removed is dead. */
    static void removed(Entity entity) {
        Shadow shadow = existing(entity);
        if (shadow != null) gone(shadow);
    }

    private static void retire(Entity entity) {
        if (!entity.getBukkitEntity().taskScheduler.isRetired()) entity.retireScheduler();
    }

    /** Lets go of entities that are no longer there, and tells the tasks of plugins about it. */
    static void tick() {
        boolean all = --untilCleanup <= 0;
        if (all) untilCleanup = CLEANUP_INTERVAL;
        EntityIds.Builder ids = EntityIds.newBuilder();
        if (all) {
            SHADOWS.keySet().forEach(uuid -> ids.addIds(BridgeUtils.convertUuid(uuid)));
        } else {
            for (var scheduler : HeadlessPaperServer.get().entitySchedulerTickList.getAllSchedulers()) {
                ids.addIds(BridgeUtils.convertUuid(scheduler.entity.getUniqueId()));
            }
        }
        if (ids.getIdsCount() == 0) return;
        for (patchbukkit.common.UUID id : EntityCalls.findGoneEntities(ids.build()).getIdsList()) {
            Shadow shadow = SHADOWS.remove(BridgeUtils.convertUuid(id));
            if (shadow == null || shadow.entity instanceof ServerPlayer) continue;
            gone(shadow);
            retire(shadow.entity);
        }
    }

    private static void loading(Runnable work) {
        loading(() -> {
            work.run();
            return null;
        });
    }

    /** Does something to an object that must neither ask the server nor tell it anything. */
    public static <T> T loading(Supplier<T> work) {
        LOADING.set(LOADING.get() + 1);
        try {
            return work.get();
        } finally {
            LOADING.set(LOADING.get() - 1);
        }
    }

    /** Whether this thread is filling or changing the object, so nobody else may bring it up to date. */
    public static boolean isInUse(Entity entity) {
        if (LOADING.get() > 0) return true;
        for (Change change : CHANGES.get()) {
            if (change.shadow.entity == entity && !change.suspended) return true;
        }
        return false;
    }

    static boolean isLoading() {
        return LOADING.get() > 0;
    }

    private static void apply(Shadow shadow, EntityState state) {
        if (isChanging(shadow)) return;
        Entity entity = shadow.entity;
        long version = NativeCall.version();
        ServerLevel level = level(state);
        loading(() -> {
            entity.setId(state.getId());
            if (entity.level() != level) {
                entity.setLevel(level);
            }
            entity.setPosRaw(state.getPosition().getX(), state.getPosition().getY(), state.getPosition().getZ());
            entity.setBoundingBox(new AABB(vector(state.getBox().getMin()), vector(state.getBox().getMax())));
            entity.setYRot(state.getYaw());
            entity.setXRot(state.getPitch());
            entity.setYHeadRot(state.getHeadYaw());
            entity.setDeltaMovement(vector(state.getVelocity()));
            entity.setOnGround(state.getOnGround());
            set(entity, POSE, Pose.values()[state.getPose()]);
            entity.setSharedFlag(1, state.getSneaking());
            entity.setSharedFlag(4, state.getSwimming());
            entity.setSharedFlag(5, state.getInvisible());
            entity.totalEntityAge = state.getTicksLived();
            TRACKERS.set((EntityFluidInteraction) FLUIDS.get(entity), state.getInWater(), state.getInLava());
            applyRiders(entity, state);
            if (entity instanceof LivingEntity living && state.hasLiving()) applyLiving(living, state.getLiving());
            if (entity instanceof Mob mob) {
                LivingEntity target = (LivingEntity) TARGET.get(mob);
                if (!state.hasTarget()) {
                    TARGET.set(mob, null);
                } else if (target == null || !target.getUUID().equals(BridgeUtils.convertUuid(state.getTarget()))) {
                    TARGET.set(mob, reference(state.getTarget()) instanceof LivingEntity found ? found : null);
                }
            }
            if (entity.origin == null && state.hasOrigin()) {
                entity.origin = vector(state.getOrigin());
                entity.originWorld = BridgeUtils.convertUuid(state.getOriginWorld());
            }
            if (entity instanceof FishingHook && entity.projectileSource == null && state.hasProjectileOwner()
                && reference(state.getProjectileOwner()) instanceof ServerPlayer owner) {
                entity.projectileSource = owner.getBukkitEntity();
            }
            if (state.hasShotByBlock() && entity.projectileSource == null) {
                Vec3 block = vector(state.getShotByBlock());
                DispenserBlockEntity dispenser =
                    new DispenserBlockEntity(BlockPos.containing(block), Blocks.DISPENSER.defaultBlockState());
                dispenser.setLevel(level);
                entity.projectileSource = new CraftBlockProjectileSource(dispenser);
            }
            if (!(entity instanceof ServerPlayer)) {
                entity.valid = true;
                entity.inWorld = true;
            }
        });
        shadow.state = version;
    }

    private static void applyRiders(Entity entity, EntityState state) {
        List<Entity> passengers = new ArrayList<>(state.getPassengersCount());
        for (patchbukkit.common.UUID id : state.getPassengersList()) {
            Entity passenger = reference(id);
            if (passenger == null) continue;
            PASSENGER_VEHICLE.set(passenger, entity);
            passengers.add(passenger);
        }
        if (!entity.passengers.equals(passengers)) {
            entity.passengers = com.google.common.collect.ImmutableList.copyOf(passengers);
        }
        PASSENGER_VEHICLE.set(entity, state.hasVehicle() ? reference(state.getVehicle()) : null);
    }

    private static void applyLiving(LivingEntity living, LivingState state) {
        if (living instanceof ServerPlayer player) {
            // The client may be shown another number of hearts.
            CraftPlayer bukkit = player.getBukkitEntity();
            bukkit.setRealHealth(state.getHealth());
            living.getEntityData().set(LivingEntity.DATA_HEALTH_ID, bukkit.getScaledHealth());
        } else {
            living.getEntityData().set(LivingEntity.DATA_HEALTH_ID, state.getHealth());
        }
        ABSORPTION.set(living, state.getAbsorption());
        living.lastHurt = state.getLastDamage();
        living.damageCooldownTime = state.getNoDamageTicks();
        NO_ACTION_TIME.set(living, state.getNoActionTicks());
        living.getEntityData().set(LivingEntity.DATA_ARROW_COUNT_ID, state.getArrows());
        set(living, STINGERS, state.getStingers());
        if (state.hasKiller()) {
            living.lastHurtByPlayer = EntityReference.of(BridgeUtils.convertUuid(state.getKiller()));
            living.lastHurtByPlayerMemoryTime = 1;
        } else {
            living.lastHurtByPlayer = null;
            living.lastHurtByPlayerMemoryTime = 0;
        }
    }

    private static boolean load(Shadow shadow, EntityData data) {
        if (data.equals(shadow.loaded)) return false;
        Entity entity = shadow.entity;
        loading(() -> {
            // ShadowPlayers brings that of a player.
            if (!(entity instanceof ServerPlayer)) entity.getBukkitEntity().getPersistentDataContainer().getRaw().clear();
            CompoundTag tag = tag(data.getNbt());
            // What hangs on a block compares both.
            tag.store("Pos", Vec3.CODEC, entity.position());
            // Paper fires events for some setters, but not while a world is generated.
            boolean generation = entity.generation;
            boolean valid = entity.valid;
            entity.valid = false;
            entity.generation = true;
            ProblemReporter.Collector problems = new ProblemReporter.Collector();
            try {
                TagValueInput input = (TagValueInput) TagValueInput.create(problems, entity.registryAccess(), tag);
                if (entity instanceof ServerPlayer player) {
                    loadPlayer(player, input, tag);
                } else {
                    Mirrors.withoutItems(entity, () -> entity.load(input));
                }
                if (entity instanceof LivingEntity living) loadAttributes(living, data.getAttributesList());
            } finally {
                entity.generation = generation;
                entity.valid = valid;
            }
            if (problems.hasAnyProblems()) {
                LOGGER.debug("Paper does not read all of {}: {}", entity.getType(), problems.getReport());
            }
        });
        shadow.loaded = data;
        return true;
    }

    /** The part of Entity.load that is not about items, abilities and the game mode. */
    private static void loadPlayer(ServerPlayer player, TagValueInput input, CompoundTag tag) {
        player.fallDistance = input.getDoubleOr("fall_distance", 0.0);
        FIRE_TICKS.set(player, input.getShortOr("Fire", (short) 0));
        player.maxAirTicks = input.getIntOr("Bukkit.MaxAirSupply", player.maxAirTicks);
        set(player, AIR, input.getIntOr("Air", player.getMaxAirSupply()));
        INVULNERABLE.set(player, input.getBooleanOr("Invulnerable", false));
        PORTAL_COOLDOWN.set(player, input.getIntOr("PortalCooldown", 0));
        player.setCustomName(
            input.read("CustomName", net.minecraft.network.chat.ComponentSerialization.CODEC).orElse(null));
        player.setCustomNameVisible(input.getBooleanOr("CustomNameVisible", false));
        player.setSilent(input.getBooleanOr("Silent", false));
        player.setNoGravity(input.getBooleanOr("NoGravity", false));
        player.setGlowingTag(input.getBooleanOr("Glowing", false));
        player.setTicksFrozen(input.getIntOr("TicksFrozen", 0));
        player.setSharedFlag(7, input.getBooleanOr("FallFlying", false));
        @SuppressWarnings("unchecked")
        Set<String> tags = (Set<String>) TAGS.get(player);
        tags.clear();
        tag.getListOrEmpty("Tags").forEach(entry -> entry.asString().ifPresent(tags::add));
        @SuppressWarnings("unchecked")
        Map<Holder<net.minecraft.world.effect.MobEffect>, net.minecraft.world.effect.MobEffectInstance> effects =
            (Map<Holder<net.minecraft.world.effect.MobEffect>, net.minecraft.world.effect.MobEffectInstance>) EFFECTS.get(player);
        effects.clear();
        input.read("active_effects", net.minecraft.world.effect.MobEffectInstance.CODEC.listOf())
            .ifPresent(list -> list.forEach(effect -> effects.put(effect.getEffect(), effect)));
    }

    private static void loadAttributes(LivingEntity living, List<Attribute> attributes) {
        for (Attribute attribute : attributes) {
            AttributeInstance instance = BuiltInRegistries.ATTRIBUTE.get(Identifier.parse(attribute.getName()))
                .map(living.getAttributes()::getInstance).orElse(null);
            if (instance == null || attribute(instance, attribute.getName()).equals(sorted(attribute))) continue;
            instance.removeModifiers();
            instance.setBaseValue(attribute.getBase());
            for (patchbukkit.entity.AttributeModifier modifier : attribute.getModifiersList()) {
                AttributeModifier added = new AttributeModifier(
                    Identifier.parse(modifier.getId()),
                    modifier.getAmount(),
                    AttributeModifier.Operation.values()[modifier.getOperation()]
                );
                if (modifier.getPermanent()) {
                    instance.addPermanentModifier(added);
                } else {
                    instance.addTransientModifier(added);
                }
            }
        }
    }

    private static Attribute sorted(Attribute attribute) {
        List<patchbukkit.entity.AttributeModifier> modifiers = new ArrayList<>(attribute.getModifiersList());
        modifiers.sort(java.util.Comparator.comparing(patchbukkit.entity.AttributeModifier::getId));
        return attribute.toBuilder().clearModifiers().addAllModifiers(modifiers).build();
    }

    private static Attribute attribute(AttributeInstance instance, String name) {
        Attribute.Builder attribute = Attribute.newBuilder().setName(name).setBase(instance.getBaseValue());
        Set<AttributeModifier> permanent = instance.getPermanentModifiers();
        for (AttributeModifier modifier : instance.getModifiers()) {
            attribute.addModifiers(patchbukkit.entity.AttributeModifier.newBuilder()
                .setId(modifier.id().toString())
                .setAmount(modifier.amount())
                .setOperation(modifier.operation().ordinal())
                .setPermanent(permanent.contains(modifier)));
        }
        return sorted(attribute.build());
    }

    // ---- Changing ----

    /** @return what {@link #end} needs, or {@code null} if there is nothing to tell the server */
    static Change begin(Entity entity) {
        if (LOADING.get() > 0) return null;
        Shadow shadow = existing(entity);
        if (shadow == null || isChanging(shadow)) return null;
        refresh(shadow, true);
        if (entity.getRemovalReason() != null) return null;
        Change change = new Change(shadow);
        change.before = snapshot(entity);
        CHANGES.get().push(change);
        return change;
    }

    static void end(Change change) {
        CHANGES.get().remove(change);
        try {
            push(change);
        } catch (RuntimeException e) {
            discard(change);
            throw e;
        }
    }

    /** For a method that failed: what it did half must not stay in the object. */
    static void discard(Change change) {
        CHANGES.get().remove(change);
        change.shadow.state = -1;
        change.shadow.data = -1;
        change.shadow.loaded = null;
    }

    /**
     * Something only the server can do, for example damage. It gets what plugins changed so far, and
     * the methods around it go on with what it left behind.
     */
    static <T> T direct(Entity entity, Supplier<T> call) {
        List<Change> open = new ArrayList<>();
        for (Change change : CHANGES.get()) {
            if (change.suspended) continue;
            push(change);
            change.suspended = true;
            open.add(change);
        }
        try {
            return call.get();
        } finally {
            for (Change change : open) {
                refresh(change.shadow, true);
                change.before = snapshot(change.shadow.entity);
                change.suspended = false;
            }
        }
    }

    private static void push(Change change) {
        Shadow shadow = change.shadow;
        // Reading a player asks the server, which does not know of the change yet.
        Snapshot after = loading(() -> snapshot(shadow.entity));
        ChangeEntityRequest request = difference(change.before, after, shadow.entity);
        if (request == null) return;
        shadow.loaded = null;
        shadow.state = -1;
        shadow.data = -1;
        EntityCalls.changeEntity(request);
    }

    /** Sent even if it is the old one, because the client is told again. */
    static void pushVelocity(Entity entity) {
        Vec3 velocity = entity.getDeltaMovement();
        EntityCalls.changeEntity(request(entity).setVelocity(vector(velocity)).build());
    }

    static void pushAttribute(LivingEntity living, String name) {
        if (LOADING.get() > 0 || !isShadow(living)) return;
        AttributeInstance instance = living.getAttribute(BuiltInRegistries.ATTRIBUTE.get(Identifier.parse(name)).orElseThrow());
        EntityCalls.changeEntity(request(living).addAttributes(attribute(instance, name)).build());
    }

    static void pushPersistentData(CraftEntity entity) {
        Entity handle = entity.getHandleRaw();
        if (LOADING.get() > 0 || handle == null) return;
        Shadow shadow = existing(handle);
        if (shadow == null || isChanging(shadow)) return;
        CompoundTag values = entity.getPersistentDataContainer().toTagCompound();
        ChangeEntityRequest.Builder request = request(handle);
        if (values.isEmpty()) {
            request.addRemovedNbt("BukkitValues");
        } else {
            CompoundTag tag = new CompoundTag();
            tag.put("BukkitValues", values);
            request.setNbt(bytes(tag));
        }
        EntityCalls.changeEntity(request.build());
    }

    private static ChangeEntityRequest.Builder request(Entity entity) {
        return ChangeEntityRequest.newBuilder().setUuid(BridgeUtils.convertUuid(entity.getUUID()));
    }

    private static Snapshot snapshot(Entity entity) {
        ChangeEntityRequest.Builder state = request(entity)
            .setVelocity(vector(entity.getDeltaMovement()))
            .setYaw(entity.getYRot())
            .setPitch(entity.getXRot())
            .setPose(entity.getPose().ordinal())
            .setSneaking(entity.isShiftKeyDown())
            .setSwimming(entity.isSwimming())
            .setInvisible(entity.isInvisible());
        Map<String, Attribute> attributes = new HashMap<>();
        if (entity instanceof LivingEntity living) {
            state.setHealth(living.getHealth())
                .setAbsorption(living.getAbsorptionAmount())
                .setLastDamage(living.lastHurt)
                .setNoDamageTicks(living.damageCooldownTime)
                .setNoActionTicks(living.getNoActionTime())
                .setArrows(living.getArrowCount())
                .setStingers(living.getStingerCount());
            for (Holder.Reference<net.minecraft.world.entity.ai.attributes.Attribute> holder :
                BuiltInRegistries.ATTRIBUTE.listElements().toList()) {
                if (!living.getAttributes().hasAttribute(holder)) continue;
                String name = holder.key().identifier().toString();
                attributes.put(name, attribute(living.getAttribute(holder), name));
            }
        }
        if (entity instanceof Mob mob) {
            LivingEntity target = (LivingEntity) TARGET.get(mob);
            state.setTarget(target == null
                ? patchbukkit.common.UUID.getDefaultInstance() : BridgeUtils.convertUuid(target.getUUID()));
        }
        return new Snapshot(state.build(), save(entity), attributes, entity.getEntityData().packAll());
    }

    private static CompoundTag save(Entity entity) {
        TagValueOutput output = TagValueOutput.createWithContext(ProblemReporter.DISCARDING, entity.registryAccess());
        Mirrors.withoutItems(entity, () -> entity.saveWithoutId(output, true, true, true));
        CompoundTag tag = output.buildResult();
        for (String key : List.copyOf(tag.keySet())) {
            boolean ours = entity instanceof ServerPlayer
                ? OF_PLAYERS.contains(key) || key.startsWith("Bukkit.") || key.startsWith("Paper.")
                : true;
            if (!ours || NOT_IN_NBT.contains(key)) tag.remove(key);
        }
        return tag;
    }

    /** @return {@code null} if nothing changed */
    private static ChangeEntityRequest difference(Snapshot before, Snapshot after, Entity entity) {
        ChangeEntityRequest.Builder request = request(entity);
        for (var field : after.state().getAllFields().entrySet()) {
            if (field.getKey().getName().equals("uuid")) continue;
            if (!field.getValue().equals(before.state().getField(field.getKey()))) {
                request.setField(field.getKey(), field.getValue());
            }
        }
        CompoundTag nbt = new CompoundTag();
        for (String key : after.nbt().keySet()) {
            if (!Objects.equals(after.nbt().get(key), before.nbt().get(key))) nbt.put(key, after.nbt().get(key));
        }
        if (!nbt.isEmpty()) request.setNbt(bytes(nbt));
        for (String key : before.nbt().keySet()) {
            if (!after.nbt().contains(key)) request.addRemovedNbt(key);
        }
        after.attributes().forEach((name, attribute) -> {
            if (!attribute.equals(before.attributes().get(name))) request.addAttributes(attribute);
        });
        if (request.build().equals(request(entity).build())) {
            // Only the client would have seen it, and the client gets nothing from here.
            if (!before.synced().equals(after.synced())) throw notSupported("This change of a " + entity.getType().toShortString());
            return null;
        }
        return request.build();
    }

    static UnsupportedOperationException notSupported(String what) {
        return new UnsupportedOperationException(what + " is not supported by Phynix yet");
    }

    // ---- Values ----

    static Vec3 vector(patchbukkit.common.Vec3 vector) {
        return new Vec3(vector.getX(), vector.getY(), vector.getZ());
    }

    static patchbukkit.common.Vec3 vector(Vec3 vector) {
        return patchbukkit.common.Vec3.newBuilder().setX(vector.x).setY(vector.y).setZ(vector.z).build();
    }

    private static CompoundTag tag(ByteString bytes) {
        try {
            return NbtIo.read(new DataInputStream(new ByteArrayInputStream(bytes.toByteArray())));
        } catch (IOException e) {
            throw new IllegalArgumentException("The data of an entity can't be read", e);
        }
    }

    private static ByteString bytes(CompoundTag tag) {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try {
            NbtIo.write(tag, new DataOutputStream(bytes));
        } catch (IOException e) {
            throw new IllegalStateException(e);
        }
        return ByteString.copyFrom(bytes.toByteArray());
    }

    @SuppressWarnings("unchecked")
    private static <T> void set(Entity entity, VarHandle accessor, T value) {
        SynchedEntityData data = entity.getEntityData();
        data.set((EntityDataAccessor<T>) (EntityDataAccessor<?>) accessor.get(), value);
    }

    private static VarHandle field(Class<?> owner, String name, Class<?> type) {
        try {
            return MethodHandles.privateLookupIn(owner, MethodHandles.lookup()).findVarHandle(owner, name, type);
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private static VarHandle staticField(Class<?> owner, String name, Class<?> type) {
        try {
            return MethodHandles.privateLookupIn(owner, MethodHandles.lookup()).findStaticVarHandle(owner, name, type);
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    /** Paper looks at the blocks for it in the tick of an entity, which there is none of here. */
    private static final class FluidTrackers {
        private final VarHandle list = field(EntityFluidInteraction.class, "fluidTrackers", List.class);
        private final java.lang.reflect.Constructor<?> constructor;
        private final java.lang.reflect.Field height;

        FluidTrackers() {
            try {
                Class<?> tracker = Class.forName(EntityFluidInteraction.class.getName() + "$Tracker");
                constructor = tracker.getDeclaredConstructor(Holder.class);
                constructor.setAccessible(true);
                height = tracker.getDeclaredField("height");
                height.setAccessible(true);
            } catch (ReflectiveOperationException e) {
                throw new ExceptionInInitializerError(e);
            }
        }

        @SuppressWarnings("unchecked")
        void set(EntityFluidInteraction fluids, boolean water, boolean lava) {
            if (fluids.isInFluid(FluidTags.WATER) == water && fluids.isInFluid(FluidTags.LAVA) == lava) return;
            List<Object> trackers = (List<Object>) list.get(fluids);
            trackers.clear();
            if (water) trackers.add(tracker(net.minecraft.world.level.material.Fluids.WATER));
            if (lava) trackers.add(tracker(net.minecraft.world.level.material.Fluids.LAVA));
        }

        private Object tracker(Fluid fluid) {
            try {
                Object tracker = constructor.newInstance(fluid.builtInRegistryHolder());
                height.setDouble(tracker, 1.0);
                return tracker;
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(e);
            }
        }
    }
}
