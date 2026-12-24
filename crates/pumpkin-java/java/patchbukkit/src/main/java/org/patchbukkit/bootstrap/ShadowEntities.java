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
import java.util.HashSet;
import java.util.LinkedHashMap;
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
import net.minecraft.world.entity.Leashable;
import net.minecraft.world.entity.LightningBolt;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.TamableAnimal;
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
import net.minecraft.world.entity.animal.equine.AbstractHorse;
import net.minecraft.world.entity.decoration.LeashFenceKnotEntity;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.vehicle.ContainerEntity;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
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
import patchbukkit.entity.Box;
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
        "AbsorptionAmount", "Air", "Bukkit.updateLevel", "Fire", "Health", "Motion", "Passengers", "Pos", "Rotation",
        "Spigot.ticksLived", "UUID", "WorldUUIDLeast", "WorldUUIDMost", "active_effects", "attributes", "fuse", "id",
        "invulnerable_time", "last_hurt_by_player_memory_time", "ticks_since_last_hurt_by_mob"
    );

    /** What a player shares with all other entities. The rest of a player has calls of its own. */
    private static final Set<String> OF_PLAYERS = Set.of(
        "CustomName", "CustomNameVisible", "FallFlying", "Glowing", "HasVisualFire", "Invulnerable",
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
    private static final VarHandle DEAD = field(LivingEntity.class, "dead", boolean.class);
    private static final VarHandle ABSORPTION = field(LivingEntity.class, "absorptionAmount", float.class);
    private static final VarHandle EFFECTS = field(LivingEntity.class, "activeEffects", Map.class);
    private static final VarHandle NO_ACTION_TIME = field(LivingEntity.class, "noActionTime", int.class);
    private static final VarHandle FLAGS = staticField(LivingEntity.class, "DATA_LIVING_ENTITY_FLAGS", EntityDataAccessor.class);
    private static final VarHandle USED_ITEM = field(LivingEntity.class, "useItem", ItemStack.class);
    private static final VarHandle TARGET = field(Mob.class, "target", LivingEntity.class);
    private static final FluidTrackers TRACKERS = new FluidTrackers();

    private static final Map<UUID, Shadow> SHADOWS = new ConcurrentHashMap<>();
    /** While an object gets its values, its own methods must not ask the server or tell it anything. */
    private static final ThreadLocal<Integer> LOADING = ThreadLocal.withInitial(() -> 0);
    /** What the thread is changing. The innermost is the first. */
    private static final ThreadLocal<Deque<Change>> CHANGES = ThreadLocal.withInitial(ArrayDeque::new);

    /** What plugins got from an entity in this tick and can change without calling it again. */
    private static final Map<Shadow, Lent> LENT = new LinkedHashMap<>();
    /** Where entities save them. */
    private static final List<String> INVENTORIES = List.of("Items", "Inventory");

    private static int untilCleanup = CLEANUP_INTERVAL;

    private ShadowEntities() {}

    private static final class Shadow {
        final Entity entity;
        /** Which state of the server the object has. See {@link NativeCall#version()}. */
        volatile long state = -1;
        volatile long data = -1;
        volatile EntityData loaded;
        /** The threads that are changing it, and how often. Others put no values in meanwhile. */
        final Map<Thread, Integer> changers = new HashMap<>();
        /** Goes up with every change of a plugin. What was asked for before it is old. */
        volatile int edits;
        /** The server did not find it the last time. On its way to another world it is in none. */
        boolean missed;

        Shadow(Entity entity) {
            this.entity = entity;
        }

        synchronized void start() {
            edits++;
            changers.merge(Thread.currentThread(), 1, Integer::sum);
        }

        synchronized void stop() {
            edits++;
            changers.computeIfPresent(Thread.currentThread(), (thread, times) -> times == 1 ? null : times - 1);
        }

        synchronized boolean isChangedByOthers() {
            return changers.size() > (changers.containsKey(Thread.currentThread()) ? 1 : 0);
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

    private record Snapshot(
        ChangeEntityRequest state, CompoundTag nbt, String problems, Map<String, Attribute> attributes,
        List<SynchedEntityData.DataValue<?>> synced
    ) {}

    /** What the plugins have, and copies of what the server knows of it. */
    private static final class Lent {
        ItemStack item;
        ItemStack itemBefore;
        org.bukkit.inventory.Inventory inventory;
        List<ItemStack> inventoryBefore;

        void isKnown() {
            if (item != null) itemBefore = item.copy();
            if (inventory != null) inventoryBefore = contents();
        }

        boolean isItemChanged() {
            return item != null && !ItemStack.matches(item, itemBefore);
        }

        boolean isInventoryChanged() {
            if (inventory == null) return false;
            for (int slot = 0; slot < inventoryBefore.size(); slot++) {
                if (!ItemStack.matches(CraftItemStack.unwrap(at(slot)), inventoryBefore.get(slot))) return true;
            }
            return false;
        }

        private org.bukkit.inventory.ItemStack at(int slot) {
            org.bukkit.inventory.ItemStack item = inventory.getItem(slot);
            return item == null ? org.bukkit.inventory.ItemStack.empty() : item;
        }

        private List<ItemStack> contents() {
            List<ItemStack> contents = new ArrayList<>();
            for (int slot = 0; slot < inventory.getSize(); slot++) contents.add(CraftItemStack.asNMSCopy(at(slot)));
            return contents;
        }
    }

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
        if (known != null && isBack(known, state)) return known;
        return create(uuid, state);
    }

    /** One that was not found may only have been on its way to another world. */
    private static boolean isBack(Shadow known, EntityState state) {
        if (known.entity.getRemovalReason() == null) return true;
        if (!EntityType.getKey(known.entity.getType()).toString().equals(state.getType())) return false;
        back(known);
        return true;
    }

    private static void back(Shadow shadow) {
        REMOVAL_REASON.set(shadow.entity, null);
        shadow.entity.valid = true;
        shadow.entity.inWorld = true;
        forget(shadow);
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
        if (known != null && isBack(known, state)) return known;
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
        if (!(entity instanceof ItemEntity item) || item.getItem().getCount() <= Item.ABSOLUTE_MAX_STACK_SIZE) return add(entity);
        // More does not fit into a saved stack.
        ItemStack rest = item.getItem().copy();
        item.setItem(rest.split(Item.ABSOLUTE_MAX_STACK_SIZE));
        if (!add(item)) return false;
        ItemEntity next = new ItemEntity(item.level(), item.getX(), item.getY(), item.getZ(), rest, 0.0, 0.0, 0.0);
        next.setDeltaMovement(item.getDeltaMovement());
        next.pickupDelay = item.pickupDelay;
        ((ServerLevel) item.level()).addFreshEntity(next, item.spawnReason);
        return true;
    }

    private static boolean add(Entity entity) {
        UUID uuid = entity.getUUID();
        Shadow known = SHADOWS.get(uuid);
        if (known != null && known.entity.getRemovalReason() == null) return false;
        if (known != null) retire(known.entity);
        Entity vehicle = entity.getVehicle();
        List<Entity> passengers = entity.getPassengers();
        Snapshot snapshot = snapshot(entity);
        CompoundTag nbt = snapshot.nbt();
        if (!snapshot.problems().isEmpty()) {
            LOGGER.warn("A plugin spawns a {} that can't be saved in full: {}", entity.getType().toShortString(), snapshot.problems());
        }
        if (entity instanceof LivingEntity living && !living.getActiveEffects().isEmpty()) {
            nbt.store("active_effects", net.minecraft.world.effect.MobEffectInstance.CODEC.listOf(),
                List.copyOf(living.getActiveEffects()));
        }
        SpawnedEntity spawned = EntityCalls.spawnEntity(SpawnEntityRequest.newBuilder()
            .setType(EntityType.getKey(entity.getType()).toString())
            .setWorld(BridgeUtils.convertUuid(entity.level().getWorld().getUID()))
            .setPosition(vector(entity.position()))
            .setReason(entity.spawnReason == null ? "DEFAULT" : entity.spawnReason.name())
            .setData(snapshot.state().toBuilder().clearUsingHand().setNbt(bytes(nbt)).addAllAttributes(snapshot.attributes().values()))
            .setVisualOnly(entity instanceof LightningBolt bolt && bolt.isEffect)
            .build());
        if (!spawned.hasEntity()) {
            entity.discard(null);
            return false;
        }
        Shadow shadow = put(uuid, entity);
        PersistentData.of(entity.getBukkitEntity()).isKnown();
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
    public static void refresh(Entity entity, boolean data) {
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
        returnLent(shadow);
        int edits = shadow.edits;
        patchbukkit.common.UUID id = BridgeUtils.convertUuid(shadow.entity.getUUID());
        EntityState state;
        EntityData loaded = null;
        if (data) {
            loaded = EntityCalls.getEntityData(id);
            state = loaded.hasState() ? loaded.getState() : null;
        } else {
            List<EntityState> found = EntityCalls.findEntities(EntityQuery.newBuilder().setUuid(id).build()).getEntitiesList();
            state = found.isEmpty() ? null : found.getFirst();
        }
        if (state == null) {
            gone(shadow);
            return;
        }
        synchronized (shadow) {
            // What the main thread has read in the meantime is newer.
            if (shadow.edits != edits || isChanging(shadow) || !known && shadow.state == NativeCall.version()) return;
            apply(shadow, state);
            if (loaded == null) return;
            // It resets what is in the state, which comes from there again.
            if (load(shadow, loaded)) apply(shadow, state);
            if (known) shadow.data = version;
        }
    }

    /**
     * Changes the object and then the server. No other thread puts in values of the server until both
     * are done. The lock only covers the object, not the calls.
     */
    static void edit(CraftEntity entity, Runnable object, Runnable server) {
        Entity handle = entity.getHandleRaw();
        Shadow shadow = LOADING.get() > 0 || handle == null ? null : existing(handle);
        if (shadow == null) {
            object.run();
            return;
        }
        shadow.start();
        try {
            synchronized (shadow) {
                object.run();
            }
            server.run();
        } finally {
            shadow.stop();
        }
    }

    /** Whether values of the server must not be put in now. */
    private static boolean isChanging(Shadow shadow) {
        return shadow.isChangedByOthers() || isOwnChange(shadow);
    }

    private static boolean isOwnChange(Shadow shadow) {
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
        PASSENGER_VEHICLE.set(entity, null);
        for (Entity passenger : entity.passengers) PASSENGER_VEHICLE.set(passenger, null);
        entity.passengers = com.google.common.collect.ImmutableList.of();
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
        returnLent();
        LENT.clear();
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
        Set<UUID> gone = new HashSet<>();
        EntityCalls.findGoneEntities(ids.build()).getIdsList().forEach(id -> gone.add(BridgeUtils.convertUuid(id)));
        for (patchbukkit.common.UUID id : ids.getIdsList()) {
            UUID uuid = BridgeUtils.convertUuid(id);
            Shadow shadow = SHADOWS.get(uuid);
            if (shadow == null) continue;
            boolean missed = shadow.missed;
            shadow.missed = gone.contains(uuid);
            if (!shadow.missed && !(shadow.entity instanceof ServerPlayer) && shadow.entity.getRemovalReason() != null) back(shadow);
            if (!missed || !shadow.missed) continue;
            SHADOWS.remove(uuid);
            if (shadow.entity instanceof ServerPlayer) continue;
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
            // Its setter looks for the block below.
            entity.onGround = state.getOnGround();
            set(entity, POSE, Pose.values()[state.getPose()]);
            entity.setSharedFlag(1, state.getSneaking());
            entity.setSharedFlag(4, state.getSwimming());
            entity.setSharedFlag(5, state.getInvisible());
            entity.setSharedFlag(7, state.getGliding());
            entity.totalEntityAge = state.getTicksLived();
            FIRE_TICKS.set(entity, state.getFireTicks());
            set(entity, AIR, state.getAir());
            if (entity instanceof PrimedTnt tnt) tnt.setFuse(state.getFuse());
            if (entity instanceof TamableAnimal animal) animal.setTame(state.getTame(), false);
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
        if (Bukkit.isPrimaryThread()) {
            shadow.state = version;
        } else if (entity instanceof ServerPlayer player) {
            ShadowPlayers.forget(player);
        }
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
        living.invulnerableDuration = state.getMaxNoDamageTicks();
        DEAD.set(living, state.getDead());
        NO_ACTION_TIME.set(living, state.getNoActionTicks());
        living.getEntityData().set(LivingEntity.DATA_ARROW_COUNT_ID, state.getArrows());
        living.yBodyRot = state.getBodyYaw();
        @SuppressWarnings("unchecked")
        var flags = (EntityDataAccessor<Byte>) FLAGS.get();
        // Whether it uses an item, and whether with the off hand.
        int using = state.getUsingHand() == 0 ? 0 : state.getUsingHand() == 1 ? 1 : 3;
        living.getEntityData().set(flags, (byte) (living.getEntityData().get(flags) & ~3 | using));
        USED_ITEM.set(living, using == 0 ? ItemStack.EMPTY : living.getItemInHand(living.getUsedItemHand()));
        living.useItemRemaining = state.getUsingTicks();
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
        EntityData old = shadow.loaded;
        if (isChanging(shadow) || old != null && old.getNbt().equals(data.getNbt())
            && old.getAttributesList().equals(data.getAttributesList())) return false;
        Entity entity = shadow.entity;
        loading(() -> {
            CompoundTag tag = tag(data.getNbt());
            // ShadowPlayers brings that of a player.
            PersistentData container = entity instanceof ServerPlayer ? null : PersistentData.of(entity.getBukkitEntity());
            if (container != null) container.keepOnly(tag.getCompoundOrEmpty("BukkitValues").keySet());
            // What hangs on a block compares both.
            tag.store("Pos", Vec3.CODEC, entity.position());
            // Paper fires events for some setters, but not while a world is generated.
            boolean generation = entity.generation;
            boolean valid = entity.valid;
            entity.valid = false;
            entity.generation = true;
            // Reading none where there was one tells the other end.
            if (entity instanceof Leashable leashable) leashable.setLeashData(null);
            ProblemReporter.Collector problems = new ProblemReporter.Collector();
            CompoundTag stack = entity instanceof ItemEntity ? tag.getCompoundOrEmpty("Item") : new CompoundTag();
            int count = stack.getIntOr("count", 1);
            // The loader takes no more.
            if (count > Item.ABSOLUTE_MAX_STACK_SIZE) stack.putInt("count", Item.ABSOLUTE_MAX_STACK_SIZE);
            try {
                TagValueInput input = (TagValueInput) TagValueInput.create(problems, entity.registryAccess(), tag);
                if (entity instanceof ServerPlayer player) {
                    loadPlayer(player, input, tag);
                } else {
                    Mirrors.withoutItems(entity, () -> entity.load(input));
                }
                if (count > Item.ABSOLUTE_MAX_STACK_SIZE) ((ItemEntity) entity).getItem().setCount(count);
                if (entity instanceof Leashable leashable) holdLeash(entity, leashable);
                if (entity instanceof LivingEntity living) loadAttributes(living, data.getAttributesList());
            } finally {
                entity.generation = generation;
                entity.valid = valid;
            }
            if (container != null) container.isKnown();
            keepGiven(shadow);
            if (problems.hasAnyProblems()) {
                LOGGER.debug("Paper does not read all of {}: {}", entity.getType(), problems.getReport());
            }
        });
        shadow.loaded = data;
        return true;
    }

    /** The data only names the other end, but plugins get the entity. */
    private static void holdLeash(Entity entity, Leashable leashable) {
        Leashable.LeashData leash = leashable.getLeashData();
        if (leash == null || leash.delayedLeashInfo == null) return;
        Entity holder = leash.delayedLeashInfo.map(
            id -> reference(BridgeUtils.convertUuid(id)), pos -> knot(entity, pos));
        if (holder != null) leash.setLeashHolder(holder);
    }

    private static Entity knot(Entity entity, BlockPos pos) {
        AABB block = new AABB(pos);
        Box box = Box.newBuilder()
            .setMin(vector(block.getMinPosition())).setMax(vector(block.getMaxPosition())).build();
        EntityQuery query = EntityQuery.newBuilder()
            .setWorld(BridgeUtils.convertUuid(entity.level().getWorld().getUID())).setBox(box).build();
        for (Entity found : find(query)) {
            if (found instanceof LeashFenceKnotEntity knot && knot.getPos().equals(pos)) return knot;
        }
        return null;
    }

    /** Plugins go on with the item that they got before the entity was loaded again. */
    private static void keepGiven(Shadow shadow) {
        Entity entity = shadow.entity;
        if (!Bukkit.isPrimaryThread()) return;
        Lent lent = LENT.get(shadow);
        if (lent == null) return;
        if (lent.item != null && entity instanceof ItemEntity item) {
            ItemStack stack = item.getItem();
            if (ItemStack.isSameItemSameComponents(stack, lent.item)) {
                lent.item.setCount(stack.getCount());
                item.setItem(lent.item);
            } else {
                lent.item = null;
            }
        }
        lent.isKnown();
    }

    /** The part of Entity.load that is not about items, abilities and the game mode. */
    private static void loadPlayer(ServerPlayer player, TagValueInput input, CompoundTag tag) {
        player.fallDistance = input.getDoubleOr("fall_distance", 0.0);
        player.maxAirTicks = input.getIntOr("Bukkit.MaxAirSupply", player.maxAirTicks);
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
        if (shadow == null || isOwnChange(shadow)) return null;
        refresh(entity, true);
        if (entity.getRemovalReason() != null) return null;
        Change change = new Change(shadow);
        returnLent(shadow);
        shadow.start();
        try {
            change.before = snapshot(entity);
        } catch (RuntimeException e) {
            shadow.stop();
            throw e;
        }
        CHANGES.get().push(change);
        return change;
    }

    static void end(Change change) {
        try {
            push(change);
            CHANGES.get().remove(change);
            change.shadow.stop();
        } catch (RuntimeException e) {
            discard(change);
            throw e;
        }
    }

    /** For a method that failed: what it did half must not stay in the object. */
    static void discard(Change change) {
        CHANGES.get().remove(change);
        change.shadow.stop();
        forget(change.shadow);
    }

    /** It gets all values from the server again. */
    private static void forget(Shadow shadow) {
        shadow.state = -1;
        shadow.data = -1;
        shadow.loaded = null;
    }

    /**
     * Remembers something that a plugin got and can change without another call: an item or a whole
     * inventory. It counts until the end of the tick.
     */
    static void lend(Entity entity, Object given) {
        if (LOADING.get() > 0 || !Bukkit.isPrimaryThread()) return;
        Shadow shadow = existing(entity);
        // A player's items have calls of their own.
        if (shadow == null || entity instanceof ServerPlayer || entity.getRemovalReason() != null) return;
        if (given instanceof org.bukkit.inventory.ItemStack item) {
            ItemStack stack = CraftItemStack.unwrap(item);
            Lent lent = LENT.computeIfAbsent(shadow, key -> new Lent());
            if (stack.isEmpty() || stack == lent.item) return;
            lent.item = stack;
            lent.itemBefore = stack.copy();
        } else if (given instanceof org.bukkit.inventory.Inventory inventory
            && !(entity instanceof ContainerEntity) && !(entity instanceof AbstractHorse)) {
            // Mirrors has those of the vehicles and horses and all equipment.
            Lent lent = LENT.computeIfAbsent(shadow, key -> new Lent());
            if (lent.inventory != null) return;
            lent.inventory = inventory;
            lent.inventoryBefore = lent.contents();
        }
    }

    /** Tells the server what plugins changed in what they got. */
    public static void returnLent() {
        if (LENT.isEmpty()) return;
        if (Bukkit.isPrimaryThread()) List.copyOf(LENT.keySet()).forEach(ShadowEntities::returnLent);
    }

    private static void returnLent(Shadow shadow) {
        if (LOADING.get() > 0 || !Bukkit.isPrimaryThread() || isOwnChange(shadow)) return;
        Lent lent = LENT.get(shadow);
        if (lent == null) return;
        if (shadow.entity.getRemovalReason() != null) {
            // The plugin may do with it what it wants.
            LENT.remove(shadow);
            return;
        }
        List<String> keys = new ArrayList<>();
        if (lent.isItemChanged()) keys.add("Item");
        if (lent.isInventoryChanged()) {
            keys.addAll(INVENTORIES);
        }
        if (keys.isEmpty()) return;
        lent.isKnown();
        try {
            ChangeEntityRequest items = items(shadow.entity, keys);
            forget(shadow);
            EntityCalls.changeEntity(items);
        } catch (RuntimeException e) {
            LENT.remove(shadow);
            forget(shadow);
            EntityQuery query = EntityQuery.newBuilder().setUuid(BridgeUtils.convertUuid(shadow.entity.getUUID())).build();
            if (EntityCalls.findEntities(query).getEntitiesCount() == 0) return;
            LOGGER.error("What a plugin did with the items of a {} is lost", shadow.entity.getType().toShortString(), e);
        }
    }

    private static ChangeEntityRequest items(Entity entity, List<String> keys) {
        ProblemReporter.Collector problems = new ProblemReporter.Collector();
        CompoundTag now = loading(() -> save(entity, problems));
        if (problems.hasAnyProblems()) throw new IllegalArgumentException(problems.getReport());
        ChangeEntityRequest.Builder request = request(entity);
        if (entity instanceof ItemEntity item) request.setItemCount(item.getItem().getCount());
        CompoundTag items = new CompoundTag();
        for (String key : keys) {
            if (now.contains(key)) {
                items.put(key, now.get(key));
            } else {
                request.addRemovedNbt(key);
            }
        }
        if (!items.isEmpty()) request.setNbt(bytes(items));
        return request.build();
    }

    /**
     * Something only the server can do, for example damage. It gets what plugins changed so far, and
     * the methods around it go on with what it left behind.
     */
    static <T> T direct(Entity entity, Supplier<T> call) {
        returnLent();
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
        forget(shadow);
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

    /** @return whether the server has it now */
    static boolean pushPersistentData(CraftEntity entity, CompoundTag changed, List<String> removed) {
        Entity handle = entity.getHandleRaw();
        if (LOADING.get() > 0 || handle == null) return false;
        Shadow shadow = existing(handle);
        if (shadow == null || isOwnChange(shadow) || !isThere(handle)) return false;
        ChangeEntityRequest.Builder request = request(handle).addAllRemovedPersistentData(removed);
        if (!changed.isEmpty()) request.setPersistentData(bytes(changed));
        try {
            EntityCalls.changeEntity(request.build());
        } catch (RuntimeException e) {
            forget(shadow);
            throw e;
        }
        return true;
    }

    /** Whether the server still has it. One that is gone is only an object. */
    static boolean isThere(Entity entity) {
        if (LOADING.get() > 0 || !isShadow(entity)) return false;
        refresh(entity, false);
        return entity.getRemovalReason() == null;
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
            .setInvisible(entity.isInvisible())
            .setTicksLived(entity.totalEntityAge)
            .setFireTicks(entity.getRemainingFireTicks())
            .setAir(entity.getAirSupply());
        if (entity instanceof PrimedTnt tnt) state.setFuse(tnt.getFuse());
        if (entity instanceof TamableAnimal animal) state.setTame(animal.isTame());
        Map<String, Attribute> attributes = new HashMap<>();
        if (entity instanceof LivingEntity living) {
            state.setHealth(living.getHealth())
                .setAbsorption(living.getAbsorptionAmount())
                .setLastDamage(living.lastHurt)
                .setNoDamageTicks(living.damageCooldownTime)
                .setMaxNoDamageTicks(living.invulnerableDuration)
                .setNoActionTicks(living.getNoActionTime())
                .setArrows(living.getArrowCount())
                .setStingers(living.getStingerCount())
                .setUsingHand(living.isUsingItem() ? 1 + living.getUsedItemHand().ordinal() : 0);
            for (Holder.Reference<net.minecraft.world.entity.ai.attributes.Attribute> holder :
                BuiltInRegistries.ATTRIBUTE.listElements().toList()) {
                if (!living.getAttributes().hasAttribute(holder)) continue;
                String name = holder.key().identifier().toString();
                attributes.put(name, attribute(living.getAttribute(holder), name));
            }
        }
        if (entity instanceof ItemEntity item) state.setItemCount(item.getItem().getCount());
        if (entity instanceof Mob mob) {
            LivingEntity target = (LivingEntity) TARGET.get(mob);
            state.setTarget(target == null
                ? patchbukkit.common.UUID.getDefaultInstance() : BridgeUtils.convertUuid(target.getUUID()));
        }
        ProblemReporter.Collector problems = new ProblemReporter.Collector();
        CompoundTag nbt = save(entity, problems);
        return new Snapshot(state.build(), nbt, problems.getReport(), attributes, entity.getEntityData().packAll());
    }

    private static CompoundTag save(Entity entity, ProblemReporter problems) {
        TagValueOutput output = TagValueOutput.createWithContext(problems, entity.registryAccess());
        ItemStack stack = entity instanceof ItemEntity item ? item.getItem() : ItemStack.EMPTY;
        int count = stack.getCount();
        // A saved stack has no more, the request has the real count.
        if (count > Item.ABSOLUTE_MAX_STACK_SIZE) stack.setCount(Item.ABSOLUTE_MAX_STACK_SIZE);
        try {
            Mirrors.withoutItems(entity, () -> entity.saveWithoutId(output, true, true, true));
        } finally {
            if (count > Item.ABSOLUTE_MAX_STACK_SIZE) stack.setCount(count);
        }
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
        if (!after.problems().equals(before.problems())) {
            throw new IllegalArgumentException("This can't be saved with the entity: " + after.problems());
        }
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
            if (!isSame(before.synced(), after.synced())) throw notSupported("This change of a " + entity.getType().toShortString());
            return null;
        }
        return request.build();
    }

    private static boolean isSame(List<SynchedEntityData.DataValue<?>> before, List<SynchedEntityData.DataValue<?>> after) {
        if (before == null || after == null || before.size() != after.size()) return before == after;
        for (int i = 0; i < before.size(); i++) {
            Object old = before.get(i).value();
            Object now = after.get(i).value();
            // Every copy of an item is another one.
            boolean same = old instanceof ItemStack stack && now instanceof ItemStack other
                ? ItemStack.matches(stack, other) : old.equals(now);
            if (before.get(i).id() != after.get(i).id() || !same) return false;
        }
        return true;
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
