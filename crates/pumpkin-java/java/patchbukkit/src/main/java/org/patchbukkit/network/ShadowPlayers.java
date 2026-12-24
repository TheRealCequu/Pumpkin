package org.patchbukkit.network;

import com.destroystokyo.paper.network.PaperNetworkClient;
import com.google.protobuf.ByteString;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.UncheckedIOException;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtIo;
import patchbukkit.player.ChangePlayerRequest;
import patchbukkit.player.PersistentDataChange;
import com.google.common.collect.HashMultimap;
import com.google.common.collect.Multimap;
import com.google.common.net.InetAddresses;
import com.mojang.authlib.GameProfile;
import com.mojang.authlib.properties.Property;
import com.mojang.authlib.properties.PropertyMap;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.VarHandle;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.minecraft.core.BlockPos;
import net.minecraft.network.Connection;
import net.minecraft.network.PacketEncoder;
import net.minecraft.network.PacketListener;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.GameProtocols;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.stats.ServerStatsCounter;
import net.minecraft.server.level.ServerPlayerGameMode;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ClientDebugInfo;
import net.minecraft.server.network.ServerCommonPacketListenerImpl;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.server.players.PlayerList;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.player.Abilities;
import net.minecraft.world.entity.player.ChatVisiblity;
import net.minecraft.world.food.FoodData;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.storage.LevelData.RespawnData;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.persistence.CraftPersistentDataContainer;
import org.patchbukkit.bootstrap.HeadlessPaperServer;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.bridge.NativeCall;
import org.patchbukkit.inventory.Mirrors;
import org.patchbukkit.inventory.Screens;
import patchbukkit.common.EmptyRequest;
import patchbukkit.player.ClientOptions;
import patchbukkit.player.OnlinePlayer;
import patchbukkit.player.PlayerAbilities;
import patchbukkit.player.PlayerCalls;
import patchbukkit.player.PlayerProfile;
import patchbukkit.player.PlayerState;
import patchbukkit.player.ProfileProperty;

/**
 * The players that plugins see. Each stands for a player of the server: {@link #refresh} copies its
 * state, and what it sends to its client goes through a {@link PatchBukkitVirtualChannel}.
 */
public final class ShadowPlayers {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");

    /** Flags of Entity.DATA_SHARED_FLAGS_ID. */
    private static final int SNEAKING = 1;
    private static final int SPRINTING = 3;
    private static final int SWIMMING = 4;
    private static final int GLIDING = 7;

    private static final VarHandle PACKET_LISTENER = field(Connection.class, "packetListener", PacketListener.class);
    private static final VarHandle PLAYERS_BY_ID = field(PlayerList.class, "playersByUUID", Map.class);
    private static final VarHandle PLAYERS_BY_NAME = field(PlayerList.class, "playersByName", Map.class);
    private static final VarHandle LATENCY = field(ServerCommonPacketListenerImpl.class, "latency", int.class);
    private static final VarHandle GAME_MODE = field(ServerPlayerGameMode.class, "gameModeForPlayer", GameType.class);
    private static final VarHandle PREVIOUS_GAME_MODE = field(ServerPlayerGameMode.class, "previousGameModeForPlayer", GameType.class);
    private static final VarHandle RESPAWN_CONFIG = field(ServerPlayer.class, "respawnConfig", ServerPlayer.RespawnConfig.class);
    private static final VarHandle BRAND = field(ClientDebugInfo.class, "brand", String.class);
    private static final VarHandle DISCONNECTED = field(ServerPlayer.class, "disconnected", boolean.class);
    private static final VarHandle PLAYED_BEFORE = field(CraftPlayer.class, "hasPlayedBefore", boolean.class);
    private static final VarHandle FIRST_PLAYED = field(CraftPlayer.class, "firstPlayed", long.class);
    private static final VarHandle LAST_PLAYED = field(CraftPlayer.class, "lastPlayed", long.class);
    /** Plugins can read the fields of Minecraft's players, which nobody notices. */
    private static final int FULL_COPY_TICKS = 20;
    private static int ticks;
    /** Without the hook of its getter, which asks the server for everything that is saved. */
    private static final VarHandle PERSISTENT_DATA =
        field(CraftEntity.class, "persistentDataContainer", CraftPersistentDataContainer.class);

    /** Between the login event and the join event. */
    private static final Map<UUID, ServerPlayer> LOGGING_IN = new ConcurrentHashMap<>();
    private static final Map<UUID, ServerPlayer> ONLINE = new ConcurrentHashMap<>();
    private static final Set<UUID> OPERATORS = ConcurrentHashMap.newKeySet();
    /** The worlds that list the players. Only the main thread changes it. */
    private static final Map<UUID, ServerLevel> LISTED_IN = new ConcurrentHashMap<>();

    private ShadowPlayers() {}

    private static VarHandle field(Class<?> owner, String name, Class<?> type) {
        try {
            return MethodHandles.privateLookupIn(owner, MethodHandles.lookup()).findVarHandle(owner, name, type);
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    /** The player, if plugins know it. */
    public static ServerPlayer find(UUID id) {
        ServerPlayer player = ONLINE.get(id);
        return player == null ? LOGGING_IN.get(id) : player;
    }

    /** The player for an event. Players who are logging in are there, but {@link Bukkit#getPlayer} does not know them. */
    public static CraftPlayer get(UUID id) {
        ServerPlayer player = find(id);
        if (player == null) throw new IllegalStateException("Java has no player " + id);
        refresh(player);
        return player.getBukkitEntity();
    }

    /** Nothing reaches the client before {@link #join}. */
    public static CraftPlayer logIn(UUID id) {
        ServerPlayer player = create(id);
        LOGGING_IN.put(id, player);
        refresh(player);
        return player.getBukkitEntity();
    }

    public static void refuse(UUID id) {
        ServerPlayer player = LOGGING_IN.remove(id);
        if (player != null) discard(player);
    }

    /** Puts the player into the lists of the server and of its world. */
    @SuppressWarnings("unchecked")
    public static CraftPlayer join(UUID id) {
        if (ONLINE.containsKey(id)) leave(id);
        ServerPlayer player = LOGGING_IN.remove(id);
        if (player == null) player = create(id);
        player.isRealPlayer = true;
        player.joining = false;
        player.loginTime = System.currentTimeMillis();

        DedicatedServer server = HeadlessPaperServer.get();
        PlayerList list = server.getPlayerList();
        server.services().nameToIdCache().add(player.nameAndId());
        list.getPlayers().add(player);
        ((Map<String, ServerPlayer>) PLAYERS_BY_NAME.get(list)).put(nameKey(player), player);
        ((Map<UUID, ServerPlayer>) PLAYERS_BY_ID.get(list)).put(id, player);
        ONLINE.put(id, player);
        player.valid = true;
        player.inWorld = true;
        player.getBukkitEntity().taskScheduler.registerTo(server.entitySchedulerTickList);
        refresh(player);
        channel(player).open();

        player.getBukkitEntity().sendSupportedChannels();
        list.updateEntireScoreboard(server.overworld().getScoreboard(), player);
        server.getCustomBossEvents().onPlayerConnect(player);
        return player.getBukkitEntity();
    }

    /** After the quit event. Plugins can still read what was true last. */
    public static void leave(UUID id) {
        ServerPlayer player = ONLINE.get(id);
        if (player == null) return;
        try {
            ShadowEntities.refresh(player, true);
        } catch (RuntimeException e) {
            LOGGER.log(Level.WARNING, "The last state of " + player.getScoreboardName() + " could not be read", e);
        }
        Screens.leave(player);
        tryStoreData(player);
        ONLINE.remove(id);
        player.valid = false;
        player.inWorld = false;
        DISCONNECTED.set(player, true);
        DedicatedServer server = HeadlessPaperServer.get();
        PlayerList list = server.getPlayerList();
        CraftPlayer bukkit = player.getBukkitEntity();
        bukkit.disconnect();
        unlist(player);
        list.getPlayers().remove(player);
        ((Map<?, ?>) PLAYERS_BY_NAME.get(list)).remove(nameKey(player), player);
        ((Map<?, ?>) PLAYERS_BY_ID.get(list)).remove(id, player);
        for (ServerPlayer other : list.getPlayers()) other.getBukkitEntity().onEntityRemove(player);
        server.getCustomBossEvents().onPlayerDisconnect(player);
        server.server.getScoreboardManager().removePlayer(bukkit);
        discard(player);
    }

    private static void discard(ServerPlayer player) {
        player.retireScheduler();
        OPERATORS.remove(player.getUUID());
        PatchBukkitVirtualChannel channel = channel(player);
        VirtualChannelManager.getInstance().remove(channel);
        channel.close();
    }

    public static void leaveAll() {
        for (UUID id : new ArrayList<>(LOGGING_IN.keySet())) refuse(id);
        for (UUID id : new ArrayList<>(ONLINE.keySet())) leave(id);
    }

    /** Keeps the lists of the worlds right, and forgets who never joined. */
    public static void tick() {
        ticks++;
        for (OnlinePlayer online : PlayerCalls.getOnlinePlayers(EmptyRequest.getDefaultInstance()).getPlayersList()) {
            ServerPlayer player = ONLINE.get(BridgeUtils.convertUuid(online.getUuid()));
            if (player == null) continue;
            try {
                follow(player, online);
                tryStoreData(player);
            } catch (RuntimeException e) {
                LOGGER.log(Level.WARNING, "The state of " + player.getScoreboardName() + " could not be read", e);
            }
        }
        for (Map.Entry<UUID, ServerPlayer> entry : LOGGING_IN.entrySet()) {
            if (!refresh(entry.getValue()) && LOGGING_IN.remove(entry.getKey(), entry.getValue())) discard(entry.getValue());
        }
    }

    /** What has to be right without a plugin that asks. The rest is only copied when it is read. */
    private static void follow(ServerPlayer player, OnlinePlayer online) {
        ServerLevel level = ((CraftWorld) Convert.world(online.getWorld())).getHandle();
        if (LISTED_IN.get(player.getUUID()) != level || OPERATORS.contains(player.getUUID()) != online.getOp()
            || GAME_MODE.get(player.gameMode) != GameType.byId(online.getGameMode())
            || (ticks + player.getId()) % FULL_COPY_TICKS == 0) {
            channel(player).version = -1;
            refresh(player);
            return;
        }
        PatchBukkitVirtualChannel channel = channel(player);
        channel.state.lock();
        try {
            var position = online.getPosition();
            player.setPosRaw(position.getX(), position.getY(), position.getZ());
            player.setBoundingBox(player.getBoundingBoxAt(position.getX(), position.getY(), position.getZ()));
        } finally {
            unlock(player);
        }
    }

    /** Another thread has put an older state into the object. */
    public static void forget(ServerPlayer player) {
        if (player.connection != null && player.connection.connection instanceof ShadowConnection connection) {
            PatchBukkitVirtualChannel channel = connection.own;
            channel.forgotten.incrementAndGet();
            channel.version = -1;
        }
    }

    /** Before something reads the players themselves and not Bukkit's side of them. */
    public static void refreshAll(boolean data) {
        for (ServerPlayer player : ONLINE.values()) {
            refresh(player);
            if (data) ShadowEntities.refresh(player, true);
        }
    }

    private static CompoundTag readData(ByteString data) {
        if (data.isEmpty()) return new CompoundTag();
        try {
            return NbtIo.read(new DataInputStream(data.newInput()));
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    /** Data that the server refuses must not keep a player from leaving. The log says it once per change. */
    private static void tryStoreData(ServerPlayer player) {
        PatchBukkitVirtualChannel channel = channel(player);
        CompoundTag data = persistentData(player);
        if (data.equals(channel.refused)) return;
        try {
            storeData(player);
        } catch (RuntimeException e) {
            channel.refused = data.copy();
            LOGGER.log(Level.WARNING, "The persistent data of " + player.getScoreboardName() + " is not saved", e);
        }
    }

    /** Without the hook of the getter, which would read the whole player from the server. */
    private static CompoundTag persistentData(ServerPlayer player) {
        return ((CraftPersistentDataContainer) PERSISTENT_DATA.get(player.getBukkitEntity())).toTagCompound();
    }

    /** Gives the server what plugins changed in the persistent data of the player. */
    public static void storeData(ServerPlayer player) {
        PatchBukkitVirtualChannel channel = channel(player);
        CompoundTag data = persistentData(player);
        if (data.equals(channel.data)) return;
        // Other plugins of the server write to the same data.
        CompoundTag set = data.copy();
        set.keySet().removeIf(key -> set.get(key).equals(channel.data.get(key)));
        PersistentDataChange.Builder change = PersistentDataChange.newBuilder();
        for (String key : channel.data.keySet()) {
            if (!data.contains(key)) change.addRemoved(key);
        }
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try {
            NbtIo.write(set, new DataOutputStream(bytes));
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        PlayerCalls.changePlayer(ChangePlayerRequest.newBuilder()
            .setUuid(BridgeUtils.convertUuid(player.getUUID()))
            .setPersistentData(change.setSet(ByteString.copyFrom(bytes.toByteArray())))
            .build());
        channel.data = data.copy();
    }

    /** @param before what the player has while it is being made */
    public static ServerStatsCounter statistics(ServerPlayer player, ServerStatsCounter before) {
        return player.connection == null ? before : channel(player).statistics;
    }

    private static String nameKey(ServerPlayer player) {
        return player.getScoreboardName().toLowerCase(Locale.ROOT);
    }

    private static PatchBukkitVirtualChannel channel(ServerPlayer player) {
        return ((ShadowConnection) player.connection.connection).own;
    }

    /** Packet libraries put a channel of their own into the field of the connection. */
    private static final class ShadowConnection extends Connection {
        private final PatchBukkitVirtualChannel own;

        ShadowConnection(PatchBukkitVirtualChannel channel) {
            super(PacketFlow.SERVERBOUND);
            own = channel;
            this.channel = channel;
        }
    }

    private static ServerPlayer create(UUID id) {
        DedicatedServer server = HeadlessPaperServer.get();
        PlayerProfile profile = PlayerCalls.getPlayerProfile(BridgeUtils.convertUuid(id));
        PlayerState state = PlayerCalls.getPlayerState(BridgeUtils.convertUuid(id));
        if (!state.getOnline()) throw new IllegalStateException(profile.getName() + " is gone");

        GameProfile gameProfile = new GameProfile(id, profile.getName(), properties(profile));
        ServerPlayer player = new ServerPlayer(server, level(state), gameProfile, options(state.getOptions()));
        player.setId(profile.getEntityId());
        Mirrors.attach(player);
        CraftPlayer bukkit = player.getBukkitEntity();
        PLAYED_BEFORE.set(bukkit, profile.getPlayedBefore());
        FIRST_PLAYED.set(bukkit, profile.getFirstPlayed());
        LAST_PLAYED.set(bukkit, profile.getLastPlayed());

        InetSocketAddress address = new InetSocketAddress(InetAddresses.forString(profile.getAddress()), profile.getPort());
        PatchBukkitVirtualChannel channel = new PatchBukkitVirtualChannel(id, profile.getJava());
        channel.data = readData(profile.getPersistentData());
        channel.statistics = new ShadowStatistics(server, id);
        bukkit.getPersistentDataContainer().putAll(channel.data);
        channel.setRemoteAddress(address);
        channel.pipeline().replace("encoder", "encoder", new PacketEncoder<>(
            GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(server.registryAccess()))));
        VirtualChannelManager.getInstance().add(channel);

        Connection connection = new ShadowConnection(channel);
        connection.address = address;
        connection.preparing = false;
        connection.protocolVersion = profile.getProtocolVersion();
        connection.hostname = profile.getHostname();
        if (!profile.getHostname().isEmpty()) {
            connection.virtualHost = PaperNetworkClient.prepareVirtualHost(profile.getHostname(), server.getPort());
        }
        player.connection = new ServerGamePacketListenerImpl(
            server, connection, player, CommonListenerCookie.createInitial(gameProfile, false));
        PACKET_LISTENER.set(connection, player.connection);
        return player;
    }

    private static PropertyMap properties(PlayerProfile profile) {
        Multimap<String, Property> properties = HashMultimap.create();
        for (ProfileProperty property : profile.getPropertiesList()) {
            properties.put(property.getName(), new Property(
                property.getName(), property.getValue(), property.hasSignature() ? property.getSignature() : null));
        }
        return new PropertyMap(properties);
    }

    private static ClientInformation options(ClientOptions options) {
        return new ClientInformation(
            options.getLocale(),
            options.getViewDistance(),
            switch (options.getChatMode()) {
                case 0 -> ChatVisiblity.FULL;
                case 1 -> ChatVisiblity.SYSTEM;
                default -> ChatVisiblity.HIDDEN;
            },
            options.getChatColors(),
            options.getSkinParts(),
            options.getLeftHanded() ? HumanoidArm.LEFT : HumanoidArm.RIGHT,
            options.getTextFiltering(),
            options.getServerListing(),
            ClientInformation.createDefault().particleStatus()
        );
    }

    private static ServerLevel level(PlayerState state) {
        return ((CraftWorld) Convert.world(state.getLocation().getWorld().getUuid())).getHandle();
    }

    /**
     * Copies the state once more and leaves it alone until {@link #unlock}. Don't change anything on the
     * server in between, it may wait for another thread that needs the player.
     */
    public static void lock(ServerPlayer player) {
        PatchBukkitVirtualChannel channel = channel(player);
        // The change goes to the server as a whole. What happens there in between would be undone.
        if (Bukkit.isPrimaryThread() && channel.version != NativeCall.version() && ONLINE.get(player.getUUID()) == player) {
            PlayerCalls.holdPlayer(BridgeUtils.convertUuid(player.getUUID()));
        }
        channel.state.lock();
        try {
            channel.version = -1;
            copy(player);
            // The change may fail and stay in the copy.
            channel.version = -1;
        } catch (Throwable t) {
            unlock(player);
            throw t;
        }
    }

    public static void unlock(ServerPlayer player) {
        channel(player).state.unlock();
    }

    /** Whether the server lets the player use commands for operators. */
    public static boolean isOperator(ServerPlayer player) {
        return OPERATORS.contains(player.getUUID());
    }

    /**
     * Copies the state of the player from the server, without events and packets. Any thread may do it.
     *
     * @return false if the player is gone. Then everything stays as it was.
     */
    public static boolean refresh(ServerPlayer player) {
        // What a plugin is changing right now must not be lost.
        if (ShadowEntities.isInUse(player)) return true;
        // Some of the getters that ask for this are used by this.
        return channel(player).state.isHeldByCurrentThread() || copy(player);
    }

    private static boolean copy(ServerPlayer player) {
        UUID id = player.getUUID();
        if (ONLINE.get(id) != player && LOGGING_IN.get(id) != player) return false;
        PatchBukkitVirtualChannel channel = channel(player);
        // Other threads do not see when something changes, so they always ask.
        boolean known = Bukkit.isPrimaryThread();
        long version = NativeCall.version();
        if (known && channel.version == version) return true;
        boolean operatorChanged;
        channel.state.lock();
        try {
            int forgotten = channel.forgotten.get();
            PlayerState state = PlayerCalls.getPlayerState(BridgeUtils.convertUuid(id));
            if (!state.getOnline()) return false;
            operatorChanged = ShadowEntities.loading(() -> apply(player, state));
            // Otherwise its region goes on, and a plugin would write back what is out of date.
            channel.version = known && state.getHeld() ? version : -1;
            if (channel.forgotten.get() != forgotten) channel.version = -1;
        } finally {
            unlock(player);
        }
        if (operatorChanged) player.getBukkitEntity().recalculatePermissions();
        return true;
    }

    private static boolean apply(ServerPlayer player, PlayerState state) {
        CraftPlayer bukkit = player.getBukkitEntity();
        ServerLevel level = level(state);
        if (player.level() != level) player.setLevel(level);
        if (ONLINE.get(player.getUUID()) == player && Bukkit.isPrimaryThread() && LISTED_IN.get(player.getUUID()) != level) {
            unlist(player);
            level.players().add(player);
            LISTED_IN.put(player.getUUID(), level);
        }

        var position = state.getLocation().getPosition();
        player.setPosRaw(position.getX(), position.getY(), position.getZ());
        player.setBoundingBox(player.getBoundingBoxAt(position.getX(), position.getY(), position.getZ()));
        player.setYRot(state.getLocation().getYaw());
        player.setXRot(state.getLocation().getPitch());
        player.setYHeadRot(state.getHeadYaw());
        player.setDeltaMovement(state.getVelocity().getX(), state.getVelocity().getY(), state.getVelocity().getZ());
        player.onGround = state.getOnGround();

        GameType mode = GameType.byId(state.getGameMode());
        if (GAME_MODE.get(player.gameMode) != mode) {
            PREVIOUS_GAME_MODE.set(player.gameMode, GAME_MODE.get(player.gameMode));
            GAME_MODE.set(player.gameMode, mode);
        }

        bukkit.setRealHealth(state.getHealth());
        player.getEntityData().set(LivingEntity.DATA_HEALTH_ID, bukkit.getScaledHealth());
        FoodData food = player.getFoodData();
        food.setFoodLevel(state.getFood().getLevel());
        food.setSaturation(state.getFood().getSaturation());
        food.exhaustionLevel = state.getFood().getExhaustion();
        player.experienceLevel = state.getExperience().getLevel();
        player.experienceProgress = state.getExperience().getProgress();
        player.totalExperience = state.getExperience().getTotal();

        Abilities abilities = player.getAbilities();
        PlayerAbilities real = state.getAbilities();
        abilities.invulnerable = real.getInvulnerable();
        abilities.flying = real.getFlying();
        abilities.mayfly = real.getMayFly();
        abilities.instabuild = real.getInstantBuild();
        abilities.mayBuild = real.getMayBuild();
        abilities.setFlyingSpeed(real.getFlySpeed());
        abilities.setWalkingSpeed(real.getWalkSpeed());

        player.setSharedFlag(SNEAKING, state.getSneaking());
        player.setSharedFlag(SPRINTING, state.getSprinting());
        player.setSharedFlag(SWIMMING, state.getSwimming());
        player.setSharedFlag(GLIDING, state.getGliding());
        if (state.hasBed()) {
            player.setSleepingPos(BlockPos.containing(state.getBed().getX(), state.getBed().getY(), state.getBed().getZ()));
        } else {
            player.clearSleepingPos();
        }

        player.fauxSleeping = state.getSleepingIgnored();
        LATENCY.set(player.connection, state.getPing());
        // A client may send another one, setBrand allows that only once.
        if (state.hasBrand()) BRAND.set(player.connection.debugInfo(), state.getBrand());
        ClientInformation options = options(state.getOptions());
        if (!options.equals(player.clientInformation())) player.updateOptionsNoEvents(options);
        RESPAWN_CONFIG.set(player, state.hasRespawnPoint() ? respawnConfig(state) : null);

        return state.getOp() ? OPERATORS.add(player.getUUID()) : OPERATORS.remove(player.getUUID());
    }

    private static ServerPlayer.RespawnConfig respawnConfig(PlayerState state) {
        var location = state.getRespawnPoint().getLocation();
        var position = location.getPosition();
        // The player may stand in a world that Java knows and sleep in one that it does not.
        if (!(Bukkit.getWorld(BridgeUtils.convertUuid(location.getWorld().getUuid())) instanceof CraftWorld world)) return null;
        ServerLevel level = world.getHandle();
        return new ServerPlayer.RespawnConfig(
            RespawnData.of(
                level.dimension(),
                BlockPos.containing(position.getX(), position.getY(), position.getZ()),
                location.getYaw(),
                location.getPitch()
            ),
            state.getRespawnPoint().getForced()
        );
    }

    private static void unlist(ServerPlayer player) {
        ServerLevel level = LISTED_IN.remove(player.getUUID());
        if (level != null) level.players().remove(player);
    }
}
