package org.patchbukkit.bootstrap;

import ca.spottedleaf.moonrise.patches.chunk_system.level.entity.EntityLookup;
import com.destroystokyo.paper.entity.PaperPathfinder;
import com.destroystokyo.paper.entity.ai.PaperMobGoals;
import com.google.common.base.Preconditions;
import io.papermc.paper.FeatureHooks;
import io.papermc.paper.entity.TeleportFlag;
import java.io.IOException;
import java.net.URISyntaxException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.WeakHashMap;
import java.util.concurrent.CompletableFuture;
import java.util.function.Predicate;
import java.util.jar.JarFile;
import java.util.regex.Pattern;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.description.method.MethodDescription;
import net.bytebuddy.description.type.TypeDescription;
import net.bytebuddy.implementation.MethodDelegation;
import net.bytebuddy.implementation.bind.annotation.Argument;
import net.bytebuddy.implementation.bind.annotation.This;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.bytebuddy.matcher.ElementMatcher;
import net.bytebuddy.matcher.ElementMatchers;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.util.AbortableIterationConsumer;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.level.entity.EntityTypeTest;
import net.minecraft.world.level.entity.Visibility;
import net.minecraft.world.phys.AABB;
import org.bukkit.EntityEffect;
import org.bukkit.Location;
import org.bukkit.craftbukkit.attribute.CraftAttributeInstance;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.entity.CraftHumanEntity;
import org.bukkit.craftbukkit.entity.CraftItem;
import org.bukkit.craftbukkit.entity.CraftLivingEntity;
import org.bukkit.craftbukkit.entity.CraftMob;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.persistence.CraftPersistentDataContainer;
import org.bukkit.craftbukkit.inventory.CraftEntityEquipment;
import org.bukkit.event.entity.EntityRegainHealthEvent.RegainReason;
import org.bukkit.event.player.PlayerTeleportEvent.TeleportCause;
import org.bukkit.inventory.Inventory;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.network.ShadowPlayers;
import patchbukkit.entity.AddPotionEffectRequest;
import patchbukkit.entity.AnimateEntityRequest;
import patchbukkit.entity.AttackEntityRequest;
import patchbukkit.entity.Box;
import patchbukkit.entity.ChangeEntityRequest;
import patchbukkit.entity.ChangePassengerRequest;
import patchbukkit.entity.Chunk;
import patchbukkit.entity.DamageEntityRequest;
import patchbukkit.entity.EntityCalls;
import patchbukkit.entity.EntityQuery;
import patchbukkit.entity.HealEntityRequest;
import patchbukkit.entity.RemovePotionEffectRequest;
import patchbukkit.entity.SwingHandRequest;
import patchbukkit.entity.TeleportEntityRequest;

/**
 * Connects Paper's entities with the server. Every public method of Bukkit's side reads or changes
 * the object in {@link ShadowEntities}. What only the server can do has a method of its own here.
 */
public final class EntityBridge {

    /** What a method of an entity needs. */
    private enum Kind {
        /** Nothing from the server, or it is replaced below. */
        NONE,
        /** Where the entity is and how it moves. */
        STATE,
        /** Everything that is saved with it. */
        DATA,
        /** Like {@link #DATA}, but the plugin can change what it gets. */
        LENDS,
        CHANGE,
        UNSUPPORTED,
    }

    private static final Set<String> NO_STATE = Set.of(
        "addAttachment", "addAdditionalAlliedRule", "attack", "equals", "getAdditionalAlliedRules", "getCategory",
        "getEffectivePermissions", "getEquipment", "getHandle", "getHandleRaw", "getHolder", "getLastDamageCause",
        "getMetadata", "getScheduler", "getServer", "getSpawnCategory", "getType", "getUniqueId", "hasMetadata",
        "hasPermission", "hashCode", "isOp", "isPermissionSet", "pointers", "readBukkitValues",
        "recalculatePermissions", "removeAdditionalAlliedRule", "removeAttachment", "removeMetadata", "sendMessage",
        "setHandle", "setLastDamageCause", "setMetadata", "setOp", "spigot", "storeBukkitValues", "toString",
        // These have hooks of their own.
        "addPassenger", "addPotionEffect", "addPotionEffects", "clearActivePotionEffects", "damage", "eject", "heal",
        "leaveVehicle", "playEffect", "playHurtAnimation", "remove", "removePassenger", "removePotionEffect", "setPassenger", "setVelocity",
        "swingMainHand", "swingOffHand", "teleport", "teleport0", "teleportAsync"
    );

    private static final Set<String> STATE = Set.of(
        "getBodyYaw", "getBoundingBox", "getEntityId", "getFacing", "getKiller", "getLocation", "getPassenger", "getPassengers", "getPitch",
        "getPose", "getRemovalReason", "getTicksLived", "getVehicle", "getVelocity", "getWorld", "getX", "getY", "getYaw", "getZ",
        "isDead", "isEmpty", "isGliding", "isInLava", "isInWater", "isInWorld", "isInsideVehicle", "isOnGround",
        "isSneaking", "isSwimming", "isTicking", "isValid", "getNearbyEntities"
    );

    /** What {@link ShadowPlayers} keeps up to date, the rest of a player's state is only here. */
    private static final Set<String> STATE_OF_PLAYERS = Set.of(
        "getLocation", "getPitch", "getVelocity", "getWorld", "getX", "getY", "getYaw", "getZ", "isGliding",
        "isOnGround", "isSleeping", "isSneaking", "isSwimming"
    );

    /** They only change something the server does not have. */
    private static final Set<String> UNSUPPORTED = Set.of(
        "broadcastHurtAnimation", "broadcastSlotBreak", "completeUsingActiveItem",
        "getTrackedBy", "lockFreezeTicks", "playPickupItemAnimation",
        "registerAttribute", "setActiveItemRemainingTime", "setArrowCooldown", "setBeeStingerCooldown", "setBodyYaw",
        "setCollidable",
        "setDespawnInPeacefulOverride", "setHurtDirection", "setItemInUseTicks", "setJumping",
        "setMaximumAir", "setMaximumNoDamageTicks", "setMemory", "setNoPhysics", "setRiptiding", "setShouldBurnInDay",
        "setVisibleByDefault", "setWaypointColor", "setWaypointStyle", "spawnAt", "startUsingItem", "swingHand"
    );

    private static final Pattern READS = Pattern.compile(
        "(get|is|has|can|should|ray|considers|collides|would|name|team|sound|create|copy|launch)([A-Z0-9].*)?");

    private static final Map<Object, CraftLivingEntity> ATTRIBUTE_OWNERS = Collections.synchronizedMap(new WeakHashMap<>());

    private EntityBridge() {}

    private static Kind kind(MethodDescription method) {
        String name = method.getName();
        if (!method.isMethod() || !method.isPublic() || method.isStatic() || method.isAbstract() || method.isSynthetic()) {
            return Kind.NONE;
        }
        if (NO_STATE.contains(name)) return Kind.NONE;
        if (UNSUPPORTED.contains(name)) return Kind.UNSUPPORTED;
        // What a mob looks at is not where it is turned to.
        if (name.equals("lookAt") && method.getDeclaringType().represents(CraftMob.class)) return Kind.UNSUPPORTED;
        if (STATE.contains(name)) return Kind.STATE;
        // A name that is both, like customName, reads without an argument.
        boolean reads = READS.matcher(name).matches()
            || method.getParameters().isEmpty() && !method.getReturnType().represents(void.class);
        if (!reads) return Kind.CHANGE;
        boolean lends = method.getDeclaringType().represents(CraftItem.class) && name.equals("getItemStack")
            || method.getReturnType().asErasure().isAssignableTo(Inventory.class);
        return lends ? Kind.LENDS : Kind.DATA;
    }

    public static void patch() {
        Map<Kind, Class<?>> adviceByKind = Map.of(
            Kind.STATE, StateAdvice.class,
            Kind.DATA, DataAdvice.class,
            Kind.LENDS, LendAdvice.class,
            Kind.CHANGE, ChangeAdvice.class,
            Kind.UNSUPPORTED, UnsupportedAdvice.class
        );
        List<Class<?>> classes = entityClasses();
        Set<String> unknown = new TreeSet<>();
        for (Set<String> names : List.of(NO_STATE, STATE, STATE_OF_PLAYERS, UNSUPPORTED)) unknown.addAll(names);
        classes.add(CraftEntityEquipment.class);
        classes.add(CraftAttributeInstance.class);
        for (Class<?> type : classes) {
            Map<Kind, Class<?>> used = new EnumMap<>(Kind.class);
            for (MethodDescription method : TypeDescription.ForLoadedType.of(type).getDeclaredMethods()) {
                unknown.remove(method.getName());
                Kind kind = kind(method);
                if (kind != Kind.NONE) used.put(kind, adviceByKind.get(kind));
            }
            if (used.isEmpty()) continue;
            BridgePatcher.register(type, "EntityBridge", builder -> {
                for (Map.Entry<Kind, Class<?>> entry : used.entrySet()) {
                    ElementMatcher<MethodDescription> matcher = method -> kind(method) == entry.getKey();
                    builder = builder.visit(Advice.to(entry.getValue()).on(matcher));
                }
                return builder;
            });
        }
        if (!unknown.isEmpty()) throw new IllegalStateException("EntityBridge names methods that no entity has: " + unknown);
        patchDirectCalls();
        patchLookup();
    }

    /** All kinds of entities, without players: what only they have belongs to {@link PlayerBridge}. */
    private static List<Class<?>> entityClasses() {
        String folder = CraftEntity.class.getPackageName().replace('.', '/') + "/";
        List<Class<?>> classes = new ArrayList<>();
        try (JarFile jar = new JarFile(
            Path.of(CraftEntity.class.getProtectionDomain().getCodeSource().getLocation().toURI()).toFile())) {
            for (String entry : (Iterable<String>) jar.stream().map(java.util.zip.ZipEntry::getName)::iterator) {
                if (!entry.startsWith(folder) || !entry.endsWith(".class") || entry.contains("$")) continue;
                String name = entry.substring(0, entry.length() - ".class".length()).replace('/', '.');
                Class<?> type = Class.forName(name, false, CraftEntity.class.getClassLoader());
                if (CraftEntity.class.isAssignableFrom(type) && !CraftHumanEntity.class.isAssignableFrom(type)) {
                    classes.add(type);
                }
            }
        } catch (IOException | URISyntaxException | ClassNotFoundException e) {
            throw new IllegalStateException("Paper's kinds of entities can't be listed", e);
        }
        return classes;
    }

    private static void patchDirectCalls() {
        BridgePatcher.register(CraftPersistentDataContainer.class, "EntityBridge", builder -> builder
            .visit(Advice.to(CopyDataAdvice.class).on(ElementMatchers.named("copyTo"))));
        BridgePatcher.register(PaperPathfinder.class, "EntityBridge", builder -> builder
            .visit(Advice.to(RefuseAdvice.class).on(ElementMatchers.isPublic().and(ElementMatchers.nameMatches(
                "(moveTo|findPath|stopPathfinding|getCurrentPath|(set)?[cC]an(OpenDoors|PassDoors|Float))")))));
        BridgePatcher.register(PaperMobGoals.class, "EntityBridge", builder -> builder
            .visit(Advice.to(RefuseAdvice.class).on(ElementMatchers.isPublic().and(ElementMatchers.isMethod())
                .and(ElementMatchers.not(ElementMatchers.isSynthetic())))));
        BridgePatcher.register(CraftEntity.class, "EntityBridge", builder -> builder
            .visit(Advice.to(NewEntityAdvice.class).on(ElementMatchers.isConstructor()))
            .visit(Advice.to(PlayEffectAdvice.class).on(ElementMatchers.named("playEffect")))
            .visit(Advice.to(SetVelocityAdvice.class).on(ElementMatchers.named("setVelocity")))
            .visit(Advice.to(TeleportAdvice.class).on(ElementMatchers.named("teleport0")))
            .visit(Advice.to(TeleportAsyncAdvice.class).on(ElementMatchers.named("teleportAsync")
                .and(ElementMatchers.takesArgument(2, TeleportFlag[].class))))
            .visit(Advice.to(RemoveAdvice.class).on(ElementMatchers.named("remove")))
            .visit(Advice.to(SetPassengerAdvice.class).on(ElementMatchers.named("setPassenger")))
            .visit(Advice.to(AddPassengerAdvice.class).on(ElementMatchers.named("addPassenger")))
            .visit(Advice.to(RemovePassengerAdvice.class).on(ElementMatchers.named("removePassenger")))
            .visit(Advice.to(EjectAdvice.class).on(ElementMatchers.named("eject")))
            .visit(Advice.to(LeaveVehicleAdvice.class).on(ElementMatchers.named("leaveVehicle")))
        );
        BridgePatcher.register(CraftLivingEntity.class, "EntityBridge", builder -> builder
            .visit(Advice.to(DamageAdvice.class).on(
                ElementMatchers.named("damage").and(ElementMatchers.takesArguments(double.class, DamageSource.class))))
            .visit(Advice.to(AttackAdvice.class).on(ElementMatchers.named("attack")))
            .visit(Advice.to(PlayHurtAdvice.class).on(ElementMatchers.named("playHurtAnimation")))
            .visit(Advice.to(HealAdvice.class).on(
                ElementMatchers.named("heal").and(ElementMatchers.takesArguments(double.class, RegainReason.class))))
            .visit(Advice.to(AddPotionEffectAdvice.class).on(
                ElementMatchers.named("addPotionEffect").and(ElementMatchers.takesArguments(PotionEffect.class))))
            .visit(Advice.to(RemovePotionEffectAdvice.class).on(ElementMatchers.named("removePotionEffect")))
            .visit(Advice.to(ClearPotionEffectsAdvice.class).on(ElementMatchers.named("clearActivePotionEffects")))
            .visit(Advice.to(SwingMainHandAdvice.class).on(ElementMatchers.named("swingMainHand")))
            .visit(Advice.to(SwingOffHandAdvice.class).on(ElementMatchers.named("swingOffHand")))
            .visit(Advice.to(GetAttributeAdvice.class).on(ElementMatchers.named("getAttribute")))
        );
        // A player dies without asking the class of all living things.
        for (Class<?> type : List.of(LivingEntity.class, ServerPlayer.class)) {
            BridgePatcher.register(type, "EntityBridge", builder -> builder
                .visit(Advice.to(DieAdvice.class).on(
                    ElementMatchers.named("die").and(ElementMatchers.takesArguments(DamageSource.class))))
            );
        }
    }

    private static void patchLookup() {
        BridgePatcher.register(EntityLookup.class, "EntityBridge", builder -> builder
            .method(ElementMatchers.named("getEntityStatus")).intercept(MethodDelegation.to(Status.class))
            .visit(Advice.to(AddAdvice.class).on(
                ElementMatchers.named("addNewEntity").and(ElementMatchers.takesArguments(2))))
            .visit(Advice.to(GetByIdAdvice.class).on(
                ElementMatchers.named("get").and(ElementMatchers.takesArguments(int.class))))
            .visit(Advice.to(GetByUuidAdvice.class).on(
                ElementMatchers.named("get").and(ElementMatchers.takesArguments(java.util.UUID.class))))
            .method(ElementMatchers.named("get").and(ElementMatchers.takesArguments(2)).or(
                ElementMatchers.named("get").and(ElementMatchers.takesArguments(3))))
            .intercept(MethodDelegation.to(ForEach.class))
            .method(ElementMatchers.named("hasEntity")).intercept(MethodDelegation.to(Has.class))
            .method(ElementMatchers.named("getAll").or(ElementMatchers.named("getAllMapped")))
            .intercept(MethodDelegation.to(All.class))
            .method(ElementMatchers.named("getAllCopy")).intercept(MethodDelegation.to(Copy.class))
            .method(ElementMatchers.named("getEntityCount")).intercept(MethodDelegation.to(Count.class))
            .method(ElementMatchers.named("getEntities").or(ElementMatchers.named("getHardCollidingEntities")))
            .intercept(MethodDelegation.to(InBox.class))
        );
        BridgePatcher.register(FeatureHooks.class, "EntityBridge", builder -> builder
            .method(ElementMatchers.named("getChunkEntities")).intercept(MethodDelegation.to(InChunk.class))
        );
    }

    // ---- What PlayerBridge needs ----

    public static void syncLivingHealthFromPumpkin(CraftLivingEntity living) {
        ShadowEntities.refresh(living.getHandle(), true);
    }

    public static void pushLivingHealthToPumpkin(CraftLivingEntity living, double health) {
        change(living, request -> request.setHealth((float) health));
    }

    public static void pushMaxHealthToPumpkin(CraftLivingEntity living) {
        ShadowEntities.pushAttribute(living.getHandle(), "minecraft:max_health");
    }

    public static void pushRotationToPumpkin(CraftEntity entity, float yaw, float pitch) {
        change(entity, request -> request.setYaw(yaw).setPitch(pitch));
    }

    private static void change(CraftEntity entity, java.util.function.Consumer<ChangeEntityRequest.Builder> fields) {
        if (!isOnServer(entity)) return;
        ChangeEntityRequest.Builder request = ChangeEntityRequest.newBuilder().setUuid(id(entity));
        fields.accept(request);
        EntityCalls.changeEntity(request.build());
    }

    // ---- What the hooks do ----

    private static patchbukkit.common.UUID id(org.bukkit.entity.Entity entity) {
        return BridgeUtils.convertUuid(entity.getUniqueId());
    }

    private static patchbukkit.common.UUID id(Entity entity) {
        return BridgeUtils.convertUuid(entity.getUUID());
    }

    /** The entity a method belongs to. */
    private static Entity owner(Object object) {
        return switch (object) {
            case CraftEntity entity -> entity.getHandleRaw();
            case CraftEntityEquipment equipment ->
                equipment.getHolder() instanceof CraftPlayer ? null : ((CraftEntity) equipment.getHolder()).getHandleRaw();
            default -> {
                CraftLivingEntity owner = ATTRIBUTE_OWNERS.get(object);
                yield owner == null ? null : owner.getHandleRaw();
            }
        };
    }

    public static void read(Object object, boolean data) {
        Entity entity = owner(object);
        if (entity != null) ShadowEntities.refresh(entity, data);
    }

    public static void read(Object object, String method, boolean data) {
        if (object instanceof CraftPlayer player && STATE_OF_PLAYERS.contains(method)) {
            ShadowPlayers.refresh(player.getHandle());
        } else {
            read(object, data);
        }
    }

    public static void lend(Object object, Object given) {
        Entity entity = owner(object);
        if (entity != null) ShadowEntities.lend(entity, given);
    }

    public static Object begin(Object object) {
        Entity entity = owner(object);
        return entity == null ? null : ShadowEntities.begin(entity);
    }

    public static void end(Object change, Throwable failure) {
        if (change == null) return;
        if (failure == null) {
            ShadowEntities.end((ShadowEntities.Change) change);
        } else {
            ShadowEntities.discard((ShadowEntities.Change) change);
        }
    }

    public static void refuse(Object object, String method) {
        Entity entity = owner(object);
        if (entity != null && !ShadowEntities.isLoading() && ShadowEntities.isShadow(entity)) {
            throw ShadowEntities.notSupported("Entity." + method);
        }
    }

    /** Whether the server has to do it. An entity that no world has yet, or no longer, is only an object. */
    public static boolean isOnServer(CraftEntity entity) {
        return ShadowEntities.isThere(entity.getHandleRaw());
    }

    public static boolean isOnServer(Entity entity) {
        return ShadowEntities.isThere(entity);
    }

    public static void installData(CraftEntity entity) {
        // ShadowPlayers has that of players.
        if (!(entity instanceof CraftPlayer)) PersistentData.install(entity);
    }

    public static boolean copy(CraftPersistentDataContainer from, Object target, boolean replace) {
        if (!(target instanceof PersistentData data)) return false;
        data.take(from.getRaw(), replace);
        return true;
    }

    public static UnsupportedOperationException notSupported(String method) {
        return ShadowEntities.notSupported(method);
    }

    public static void attack(CraftLivingEntity entity, org.bukkit.entity.Entity target) {
        Preconditions.checkArgument(target != null, "target == null");
        if (!isOnServer((CraftEntity) target)) return;
        ShadowEntities.direct(entity.getHandleRaw(), () -> EntityCalls.attackEntity(
            AttackEntityRequest.newBuilder().setUuid(id(entity)).setTarget(id(target)).build()));
    }

    public static void playEffect(CraftEntity entity, EntityEffect effect) {
        Preconditions.checkArgument(effect != null, "Entity effect cannot be null");
        Preconditions.checkArgument(effect.isApplicableTo(entity), "Entity effect cannot apply to this entity");
        EntityCalls.animateEntity(AnimateEntityRequest.newBuilder().setUuid(id(entity)).setStatus(effect.getData()).build());
    }

    public static void playHurt(CraftEntity entity, float yaw) {
        EntityCalls.animateEntity(AnimateEntityRequest.newBuilder().setUuid(id(entity)).setHurtYaw(yaw + 90.0F).build());
    }

    public static void velocity(CraftEntity entity) {
        ShadowEntities.pushVelocity(entity.getHandleRaw());
    }

    public static boolean teleport(CraftEntity entity, Location location, TeleportCause cause) {
        if (!entity.getHandleRaw().isAlive()) return false;
        return ShadowEntities.direct(entity.getHandleRaw(), () -> EntityCalls.teleportEntity(TeleportEntityRequest.newBuilder()
            .setUuid(id(entity)).setLocation(BridgeUtils.convertLocation(location)).setCause(cause.name()).build()).getSuccess());
    }

    public static CompletableFuture<Boolean> teleportLater(
        CraftEntity entity, Location location, TeleportCause cause, TeleportFlag[] flags
    ) {
        Preconditions.checkArgument(location != null, "location cannot be null");
        Preconditions.checkArgument(location.getWorld() != null, "Target world cannot be null");
        location.checkFinite();
        Location target = location.clone();
        CompletableFuture<Boolean> teleported = new CompletableFuture<>();
        HeadlessPaperServer.get().processQueue.add(() -> {
            try {
                teleported.complete(entity.teleport(target, cause, flags));
            } catch (RuntimeException e) {
                teleported.completeExceptionally(e);
            }
        });
        return teleported;
    }

    public static boolean ride(CraftEntity vehicle, org.bukkit.entity.Entity passenger, boolean add) {
        Preconditions.checkArgument(passenger != null, "Entity passenger cannot be null");
        Preconditions.checkArgument(!vehicle.equals(passenger), "Entity cannot ride itself.");
        return ShadowEntities.direct(vehicle.getHandleRaw(), () -> EntityCalls.changePassenger(ChangePassengerRequest.newBuilder()
            .setVehicle(id(vehicle)).setPassenger(id(passenger)).setAdd(add).build()).getSuccess());
    }

    public static boolean setPassenger(CraftEntity vehicle, org.bukkit.entity.Entity passenger) {
        Preconditions.checkArgument(!vehicle.equals(passenger), "Entity cannot ride itself.");
        eject(vehicle);
        return passenger != null && ride(vehicle, passenger, true);
    }

    public static boolean removePassenger(org.bukkit.entity.Entity passenger) {
        Preconditions.checkArgument(passenger != null, "Entity passenger cannot be null");
        leave(passenger);
        return true;
    }

    public static boolean eject(CraftEntity vehicle) {
        List<org.bukkit.entity.Entity> passengers = vehicle.getPassengers();
        for (org.bukkit.entity.Entity passenger : passengers) ride(vehicle, passenger, false);
        return !passengers.isEmpty();
    }

    public static boolean leave(org.bukkit.entity.Entity passenger) {
        org.bukkit.entity.Entity vehicle = passenger.getVehicle();
        if (vehicle == null) return false;
        ride((CraftEntity) vehicle, passenger, false);
        return true;
    }

    public static void remove(CraftEntity entity) {
        ShadowEntities.direct(entity.getHandleRaw(), () -> EntityCalls.removeEntity(id(entity)));
        ShadowEntities.removed(entity.getHandleRaw());
    }

    public static void damage(Entity entity, float amount, DamageSource source, boolean kill) {
        DamageEntityRequest.Builder request = DamageEntityRequest.newBuilder()
            .setUuid(id(entity))
            .setAmount(amount)
            .setDamageType(source.typeHolder().unwrapKey().orElseThrow().identifier().toString())
            .setKill(kill);
        if (source.getDirectEntity() != null) request.setDirectEntity(id(source.getDirectEntity()));
        if (source.getEntity() != null) request.setCausingEntity(id(source.getEntity()));
        if (source.sourcePositionRaw() != null) request.setPosition(ShadowEntities.vector(source.sourcePositionRaw()));
        ShadowEntities.direct(entity, () -> EntityCalls.damageEntity(request.build()));
    }

    public static void heal(CraftLivingEntity entity, float amount) {
        ShadowEntities.direct(entity.getHandleRaw(), () -> EntityCalls.healEntity(
            HealEntityRequest.newBuilder().setUuid(id(entity)).setAmount(amount).build()));
    }

    public static boolean addEffect(CraftLivingEntity entity, PotionEffect effect) {
        var message = patchbukkit.entity.PotionEffect.newBuilder()
            .setType(effect.getType().getKey().toString())
            .setDuration(effect.getDuration())
            .setAmplifier(effect.getAmplifier())
            .setAmbient(effect.isAmbient())
            .setParticles(effect.hasParticles())
            .setIcon(effect.hasIcon());
        return ShadowEntities.direct(entity.getHandleRaw(), () -> EntityCalls.addPotionEffect(
            AddPotionEffectRequest.newBuilder().setUuid(id(entity)).setEffect(message).build()).getSuccess());
    }

    /** @param type {@code null} for all */
    public static boolean removeEffect(CraftLivingEntity entity, PotionEffectType type) {
        RemovePotionEffectRequest.Builder request = RemovePotionEffectRequest.newBuilder().setUuid(id(entity));
        if (type != null) request.setType(type.getKey().toString());
        return ShadowEntities.direct(
            entity.getHandleRaw(), () -> EntityCalls.removePotionEffect(request.build()).getSuccess());
    }

    public static void swing(CraftLivingEntity entity, boolean offHand) {
        EntityCalls.swingHand(SwingHandRequest.newBuilder().setUuid(id(entity)).setOffHand(offHand).build());
    }

    public static void rememberOwner(CraftLivingEntity owner, Object attribute) {
        if (attribute != null) ATTRIBUTE_OWNERS.put(attribute, owner);
    }

    // ---- Advice for the methods of entities ----

    public static final class StateAdvice {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This Object entity, @Advice.Origin("#m") String method) {
            EntityBridge.read(entity, method, false);
        }
    }

    public static final class DataAdvice {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This Object entity, @Advice.Origin("#m") String method) {
            EntityBridge.read(entity, method, true);
        }
    }

    public static final class LendAdvice {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This Object entity) {
            EntityBridge.read(entity, true);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This Object entity, @Advice.Return(typing = Assigner.Typing.DYNAMIC) Object given
        ) {
            EntityBridge.lend(entity, given);
        }
    }

    public static final class NewEntityAdvice {
        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftEntity entity) {
            EntityBridge.installData(entity);
        }
    }

    public static final class CopyDataAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.This CraftPersistentDataContainer from, @Advice.Argument(0) Object target,
            @Advice.Argument(1) boolean replace
        ) {
            return EntityBridge.copy(from, target, replace);
        }
    }

    public static final class RefuseAdvice {
        @Advice.OnMethodEnter
        public static void enter(@Advice.Origin("#t.#m") String method) {
            throw EntityBridge.notSupported(method);
        }
    }

    public static final class AttackAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.This CraftLivingEntity entity, @Advice.Argument(0) org.bukkit.entity.Entity target
        ) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.attack(entity, target);
            return true;
        }
    }

    public static final class PlayEffectAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity, @Advice.Argument(0) EntityEffect effect) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.playEffect(entity, effect);
            return true;
        }
    }

    public static final class PlayHurtAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity, @Advice.Argument(0) float yaw) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.playHurt(entity, yaw);
            return true;
        }
    }

    public static final class ChangeAdvice {
        @Advice.OnMethodEnter
        public static Object enter(@Advice.This Object entity) {
            return EntityBridge.begin(entity);
        }

        @Advice.OnMethodExit(onThrowable = Throwable.class)
        public static void exit(@Advice.Enter Object change, @Advice.Thrown Throwable failure) {
            EntityBridge.end(change, failure);
        }
    }

    public static final class UnsupportedAdvice {
        @Advice.OnMethodEnter
        public static void enter(@Advice.This Object entity, @Advice.Origin("#m") String method) {
            EntityBridge.refuse(entity, method);
        }
    }

    public static final class SetVelocityAdvice {
        /** Not later, because this may bring the velocity of the server. */
        @Advice.OnMethodEnter
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(@Advice.This CraftEntity entity, @Advice.Enter boolean onServer) {
            if (onServer) EntityBridge.velocity(entity);
        }
    }

    public static final class TeleportAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Argument(0) Location location,
            @Advice.Argument(1) TeleportCause cause,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.teleport(entity, location, cause);
        }
    }

    public static final class RemoveAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.remove(entity);
            return true;
        }
    }

    public static final class SetPassengerAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Argument(0) org.bukkit.entity.Entity passenger,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.setPassenger(entity, passenger);
        }
    }

    public static final class AddPassengerAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Argument(0) org.bukkit.entity.Entity passenger,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.ride(entity, passenger, true);
        }
    }

    public static final class RemovePassengerAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.Enter boolean onServer,
            @Advice.Argument(0) org.bukkit.entity.Entity passenger,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.removePassenger(passenger);
        }
    }

    public static final class EjectAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.eject(entity);
        }
    }

    public static final class LeaveVehicleAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.leave(entity);
        }
    }

    public static final class DamageAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(
            @Advice.This CraftLivingEntity entity,
            @Advice.Argument(0) double amount,
            @Advice.Argument(1) DamageSource source
        ) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.damage(entity.getHandle(), (float) amount, source, false);
            return true;
        }
    }

    /** The server loads the chunk in the teleport itself, but the plugin may not expect that before it returns. */
    public static final class TeleportAsyncAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter() {
            return true;
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftEntity entity,
            @Advice.Argument(0) Location location,
            @Advice.Argument(1) TeleportCause cause,
            @Advice.Argument(2) TeleportFlag[] flags,
            @Advice.Return(readOnly = false) CompletableFuture<Boolean> teleported
        ) {
            teleported = EntityBridge.teleportLater(entity, location, cause, flags);
        }
    }

    public static final class HealAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity, @Advice.Argument(0) double amount) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.heal(entity, (float) amount);
            return true;
        }
    }

    public static final class AddPotionEffectAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftLivingEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Argument(0) PotionEffect effect,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.addEffect(entity, effect);
        }
    }

    public static final class RemovePotionEffectAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity, @Advice.Argument(0) PotionEffectType type) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.removeEffect(entity, java.util.Objects.requireNonNull(type, "type"));
            return true;
        }
    }

    public static final class ClearPotionEffectsAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity) {
            return EntityBridge.isOnServer(entity);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftLivingEntity entity,
            @Advice.Enter boolean onServer,
            @Advice.Return(readOnly = false) boolean result
        ) {
            if (onServer) result = EntityBridge.removeEffect(entity, null);
        }
    }

    public static final class SwingMainHandAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.swing(entity, false);
            return true;
        }
    }

    public static final class SwingOffHandAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This CraftLivingEntity entity) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.swing(entity, true);
            return true;
        }
    }

    public static final class GetAttributeAdvice {
        @Advice.OnMethodExit
        public static void exit(
            @Advice.This CraftLivingEntity entity,
            @Advice.Return(typing = Assigner.Typing.DYNAMIC) Object attribute
        ) {
            EntityBridge.rememberOwner(entity, attribute);
        }
    }

    /** Reached by setHealth(0) and kill. The server lets it die, with the event and the drops. */
    public static final class DieAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.This LivingEntity entity, @Advice.Argument(0) DamageSource source) {
            if (!EntityBridge.isOnServer(entity)) return false;
            EntityBridge.damage(entity, 0.0F, source, true);
            return true;
        }
    }

    // ---- Looking for entities ----

    private static List<Entity> find(EntityLookup lookup, EntityQuery.Builder query) {
        return ShadowEntities.find(query.setWorld(BridgeUtils.convertUuid(lookup.world.getWorld().getUID())).build());
    }

    public static Entity findOne(EntityLookup lookup, EntityQuery.Builder query) {
        if (ShadowEntities.isLoading()) return null;
        List<Entity> found = find(lookup, query);
        return found.isEmpty() ? null : found.getFirst();
    }

    private static List<Entity> find(EntityLookup lookup, AABB box) {
        return find(lookup, EntityQuery.newBuilder().setBox(Box.newBuilder()
            .setMin(ShadowEntities.vector(box.getMinPosition())).setMax(ShadowEntities.vector(box.getMaxPosition()))));
    }

    public static final class Status {
        public static Visibility of(@Argument(0) Entity entity) {
            return Visibility.TICKING;
        }
    }

    /** A player Java knows is found without asking, also while the object is made. */
    public static final class GetByIdAdvice {
        @Advice.OnMethodExit
        public static void exit(
            @Advice.This EntityLookup lookup, @Advice.Argument(0) int id, @Advice.Return(readOnly = false) Entity found
        ) {
            if (found == null) found = EntityBridge.findOne(lookup, EntityQuery.newBuilder().setId(id));
        }
    }

    /** Players come from the server, all others are added by plugins. */
    public static final class AddAdvice {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean enter(@Advice.Argument(0) Entity entity) {
            return !(entity instanceof ServerPlayer);
        }

        @Advice.OnMethodExit
        public static void exit(
            @Advice.Enter boolean ours,
            @Advice.Argument(0) Entity entity,
            @Advice.Return(readOnly = false) boolean added
        ) {
            if (ours) added = ShadowEntities.spawn(entity);
        }
    }

    public static final class GetByUuidAdvice {
        @Advice.OnMethodExit
        public static void exit(
            @Advice.This EntityLookup lookup,
            @Advice.Argument(0) java.util.UUID id,
            @Advice.Return(readOnly = false) Entity found
        ) {
            if (found == null && id != null) {
                found = EntityBridge.findOne(lookup, EntityQuery.newBuilder().setUuid(BridgeUtils.convertUuid(id)));
            }
        }
    }

    public static final class Has {
        public static boolean byId(@This EntityLookup lookup, @Argument(0) int id) {
            return lookup.get(id) != null;
        }

        public static boolean byUuid(@This EntityLookup lookup, @Argument(0) java.util.UUID id) {
            return lookup.get(id) != null;
        }
    }

    public static final class All {
        public static Iterable<Entity> all(@This EntityLookup lookup) {
            return EntityBridge.find(lookup, EntityQuery.newBuilder());
        }
    }

    public static final class Copy {
        public static Entity[] all(@This EntityLookup lookup) {
            return EntityBridge.find(lookup, EntityQuery.newBuilder()).toArray(Entity[]::new);
        }
    }

    public static final class Count {
        public static int all(@This EntityLookup lookup) {
            return EntityBridge.find(lookup, EntityQuery.newBuilder()).size();
        }
    }

    public static final class ForEach {
        public static <U extends Entity> void ofType(
            @This EntityLookup lookup, @Argument(0) EntityTypeTest<Entity, U> type, @Argument(1) AbortableIterationConsumer<U> action
        ) {
            each(EntityBridge.find(lookup, EntityQuery.newBuilder()), type, action);
        }

        public static void inBox(
            @This EntityLookup lookup, @Argument(0) AABB box, @Argument(1) java.util.function.Consumer<Entity> action
        ) {
            EntityBridge.find(lookup, box).forEach(action);
        }

        public static <U extends Entity> void ofTypeInBox(
            @This EntityLookup lookup,
            @Argument(0) EntityTypeTest<Entity, U> type,
            @Argument(1) AABB box,
            @Argument(2) AbortableIterationConsumer<U> action
        ) {
            each(EntityBridge.find(lookup, box), type, action);
        }

        private static <U extends Entity> void each(
            List<Entity> entities, EntityTypeTest<Entity, U> type, AbortableIterationConsumer<U> action
        ) {
            for (Entity entity : entities) {
                U wanted = type.tryCast(entity);
                if (wanted != null && action.accept(wanted).shouldAbort()) return;
            }
        }
    }

    @SuppressWarnings({"rawtypes", "unchecked"})
    public static final class InBox {
        public static void plain(
            @This EntityLookup lookup, @Argument(0) Entity except, @Argument(1) AABB box,
            @Argument(2) List into, @Argument(3) Predicate wanted
        ) {
            add(lookup, box, into, entity -> entity != except && (wanted == null || wanted.test(entity)), Integer.MAX_VALUE);
        }

        public static void atMost(
            @This EntityLookup lookup, @Argument(0) Entity except, @Argument(1) AABB box,
            @Argument(2) List into, @Argument(3) Predicate wanted, @Argument(4) int most
        ) {
            add(lookup, box, into, entity -> entity != except && (wanted == null || wanted.test(entity)), most);
        }

        public static void ofType(
            @This EntityLookup lookup, @Argument(0) EntityType type, @Argument(1) AABB box,
            @Argument(2) List into, @Argument(3) Predicate wanted
        ) {
            ofTypeAtMost(lookup, type, box, into, wanted, Integer.MAX_VALUE);
        }

        public static void ofTypeAtMost(
            @This EntityLookup lookup, @Argument(0) EntityType type, @Argument(1) AABB box,
            @Argument(2) List into, @Argument(3) Predicate wanted, @Argument(4) int most
        ) {
            add(lookup, box, into,
                entity -> (type == null || entity.getType() == type) && (wanted == null || wanted.test(entity)), most);
        }

        public static void ofClass(
            @This EntityLookup lookup, @Argument(0) Class type, @Argument(1) Entity except, @Argument(2) AABB box,
            @Argument(3) List into, @Argument(4) Predicate wanted
        ) {
            ofClassAtMost(lookup, type, except, box, into, wanted, Integer.MAX_VALUE);
        }

        public static void ofClassAtMost(
            @This EntityLookup lookup, @Argument(0) Class type, @Argument(1) Entity except, @Argument(2) AABB box,
            @Argument(3) List into, @Argument(4) Predicate wanted, @Argument(5) int most
        ) {
            add(lookup, box, into, entity -> entity != except && (type == null || type.isInstance(entity))
                && (wanted == null || wanted.test(entity)), most);
        }

        private static void add(EntityLookup lookup, AABB box, List into, Predicate<Entity> wanted, int most) {
            for (Entity entity : EntityBridge.find(lookup, box)) {
                if (into.size() >= most) return;
                if (wanted.test(entity)) into.add(entity);
            }
        }
    }

    public static final class InChunk {
        public static org.bukkit.entity.Entity[] of(
            @Argument(0) ServerLevel level, @Argument(1) int x, @Argument(2) int z
        ) {
            EntityQuery query = EntityQuery.newBuilder()
                .setWorld(BridgeUtils.convertUuid(level.getWorld().getUID()))
                .setChunk(Chunk.newBuilder().setX(x).setZ(z))
                .build();
            return ShadowEntities.find(query).stream().map(Entity::getBukkitEntity).toArray(org.bukkit.entity.Entity[]::new);
        }
    }
}
