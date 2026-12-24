package org.patchbukkit.events;

import com.destroystokyo.paper.network.PaperNetworkClient;
import com.destroystokyo.paper.profile.CraftPlayerProfile;
import com.google.common.net.InetAddresses;
import com.mojang.authlib.GameProfile;
import com.mojang.datafixers.util.Either;
import io.netty.channel.embedded.EmbeddedChannel;
import io.papermc.paper.connection.PaperPlayerLoginConnection;
import io.papermc.paper.registry.RegistryAccess;
import io.papermc.paper.registry.RegistryKey;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import net.minecraft.advancements.AdvancementHolder;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.common.ServerboundCustomPayloadPacket;
import net.minecraft.network.protocol.common.ServerboundResourcePackPacket;
import net.minecraft.network.protocol.common.custom.DiscardedPayload;
import net.minecraft.resources.Identifier;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.ServerLoginPacketListenerImpl;
import net.minecraft.util.Unit;
import net.minecraft.world.attribute.BedRule;
import net.minecraft.world.attribute.EnvironmentAttributes;
import net.minecraft.world.entity.projectile.FishingHook;
import net.minecraft.world.item.Item;
import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.SoundCategory;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.craftbukkit.block.CraftBlock;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.event.CraftEventFactory;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.damage.DamageSource;
import org.bukkit.entity.Egg;
import org.bukkit.entity.Entity;
import org.bukkit.entity.FishHook;
import org.bukkit.entity.Player;
import org.bukkit.event.Event.Result;
import org.bukkit.event.block.Action;
import org.bukkit.event.entity.FoodLevelChangeEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerAdvancementDoneEvent;
import org.bukkit.event.player.PlayerChangedWorldEvent;
import org.bukkit.event.player.PlayerEggThrowEvent;
import org.bukkit.event.player.PlayerExpChangeEvent;
import org.bukkit.event.player.PlayerFishEvent;
import org.bukkit.event.player.PlayerGameModeChangeEvent;
import org.bukkit.event.player.PlayerInteractAtEntityEvent;
import org.bukkit.event.player.PlayerInteractEntityEvent;
import org.bukkit.event.player.PlayerInteractEvent;
import org.bukkit.event.player.PlayerItemConsumeEvent;
import org.bukkit.event.player.PlayerItemHeldEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerKickEvent;
import org.bukkit.event.player.PlayerLevelChangeEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerRespawnEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.player.PlayerToggleFlightEvent;
import org.bukkit.event.player.PlayerToggleSneakEvent;
import org.bukkit.event.player.PlayerToggleSprintEvent;
import org.bukkit.event.player.PlayerVelocityEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;
import org.patchbukkit.bootstrap.HeadlessPaperServer;
import org.patchbukkit.bootstrap.PlayerBridge;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.network.ShadowChat;
import org.patchbukkit.network.ShadowPlayers;
import patchbukkit.common.Vec3;
import patchbukkit.events.ChatDelivery;
import patchbukkit.events.Event;

/** Events of players. src/events/player.rs is the other half. */
final class PlayerEvents {

    private PlayerEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case ASYNC_PLAYER_PRE_LOGIN -> asyncPreLogin(event.getAsyncPlayerPreLogin(), event.getCancelled());
            case PLAYER_LOGIN -> login(event.getPlayerLogin(), event.getCancelled());
            case PLAYER_JOIN -> join(event.getPlayerJoin());
            case PLAYER_LEAVE -> quit(event.getPlayerLeave());
            case PLAYER_KICK -> kick(event.getPlayerKick());
            case PLAYER_CHAT -> chat(event.getPlayerChat(), event.getCancelled());
            case PLAYER_TELEPORT -> teleport(event.getPlayerTeleport());
            case PLAYER_CHANGED_WORLD -> changedWorld(event.getPlayerChangedWorld());
            case PLAYER_RESPAWN -> respawn(event.getPlayerRespawn());
            case PLAYER_TOGGLE_SNEAK -> {
                var data = event.getPlayerToggleSneak();
                yield new Fired(new PlayerToggleSneakEvent(Convert.player(data.getPlayerUuid()), data.getIsSneaking()));
            }
            case PLAYER_TOGGLE_SPRINT -> {
                var data = event.getPlayerToggleSprint();
                yield new Fired(new PlayerToggleSprintEvent(Convert.player(data.getPlayerUuid()), data.getIsSprinting()));
            }
            case PLAYER_TOGGLE_FLIGHT -> {
                var data = event.getPlayerToggleFlight();
                yield new Fired(new PlayerToggleFlightEvent(Convert.player(data.getPlayerUuid()), data.getIsFlying()));
            }
            case PLAYER_GAMEMODE_CHANGE -> {
                var data = event.getPlayerGamemodeChange();
                yield new Fired(new PlayerGameModeChangeEvent(
                    Convert.player(data.getPlayerUuid()), GameMode.getByValue(data.getNewGamemode()),
                    PlayerBridge.gameModeCause(), null));
            }
            case PLAYER_ITEM_HELD -> {
                var data = event.getPlayerItemHeld();
                yield new Fired(new PlayerItemHeldEvent(
                    Convert.player(data.getPlayerUuid()), data.getPreviousSlot(), data.getNewSlot()));
            }
            case PLAYER_LEVEL_CHANGE -> {
                var data = event.getPlayerLevelChange();
                yield new Fired(new PlayerLevelChangeEvent(
                    Convert.player(data.getPlayerUuid()), data.getOldLevel(), data.getNewLevel()));
            }
            case PLAYER_EXP_CHANGE -> expChange(event.getPlayerExpChange());
            case PLAYER_VELOCITY -> velocity(event.getPlayerVelocity());
            case PLAYER_MOVE -> move(event.getPlayerMove());
            case PLAYER_INTERACT -> interact(event.getPlayerInteract(), event.getCancelled());
            case PLAYER_INTERACT_ENTITY -> interactEntity(event.getPlayerInteractEntity());
            case PLAYER_ITEM_CONSUME -> consume(event.getPlayerItemConsume());
            case FOOD_LEVEL_CHANGE -> foodLevel(event.getFoodLevelChange());
            case PLAYER_ADVANCEMENT_DONE -> advancementDone(event.getPlayerAdvancementDone());
            case PLAYER_BED_ENTER -> bedEnter(event.getPlayerBedEnter());
            case PLAYER_EGG_THROW -> eggThrow(event.getPlayerEggThrow());
            case PLAYER_FISH -> fish(event.getPlayerFish());
            case PLAYER_DEATH -> death(event.getPlayerDeath());
            case PLAYER_CUSTOM_PAYLOAD -> {
                var data = event.getPlayerCustomPayload();
                handle(data.getPlayerUuid()).connection.handleCustomPayload(new ServerboundCustomPayloadPacket(
                    new DiscardedPayload(Identifier.parse(data.getChannel()), data.getData().toByteArray())));
                yield new Fired(null);
            }
            case PLAYER_RESOURCE_PACK_STATUS -> {
                var data = event.getPlayerResourcePackStatus();
                handle(data.getPlayerUuid()).connection.handleResourcePackResponse(new ServerboundResourcePackPacket(
                    UUID.fromString(data.getPackId()), ServerboundResourcePackPacket.Action.valueOf(data.getStatus())));
                yield new Fired(null);
            }
            default -> null;
        };
    }

    private static Fired asyncPreLogin(patchbukkit.events.AsyncPlayerPreLoginEvent data, boolean refused) {
        UUID id = BridgeUtils.convertUuid(data.getPlayerUuid());
        InetSocketAddress address = new InetSocketAddress(InetAddresses.forString(data.getIpAddress()), data.getPort());
        Connection network = new Connection(PacketFlow.SERVERBOUND);
        network.channel = new EmbeddedChannel();
        network.address = address;
        String hostname = "";
        if (!data.getHost().isEmpty()) {
            network.virtualHost = PaperNetworkClient.prepareVirtualHost(data.getHost(), data.getHostPort());
            hostname = network.virtualHost.getHostString() + ":" + network.virtualHost.getPort();
        }
        ServerLoginPacketListenerImpl listener =
            new ServerLoginPacketListenerImpl(HeadlessPaperServer.get(), network, false);
        listener.requestedUsername = data.getPlayerName();
        listener.requestedUuid = id;
        listener.resolvedUserProfile = new GameProfile(id, data.getPlayerName());
        LoggingIn connection = new LoggingIn(listener);
        AsyncPlayerPreLoginEvent event = new AsyncPlayerPreLoginEvent(
            data.getPlayerName(), address.getAddress(), address, id, false,
            // Bukkit's own way to make a profile refuses names that the server allows.
            new CraftPlayerProfile(new GameProfile(id, data.getPlayerName())), hostname, connection
        );
        if (refused) event.disallow(AsyncPlayerPreLoginEvent.Result.KICK_OTHER, Convert.text(data.getKickMessage()));
        return new Fired(event, answer -> {
            Component message = connection.kickMessage;
            if (event.getLoginResult() != AsyncPlayerPreLoginEvent.Result.ALLOWED) message = event.kickMessage();
            answer.setCancelled(message != null);
            if (message != null) {
                answer.setAsyncPlayerPreLogin(data.toBuilder().setKickMessage(Convert.json(message)));
            }
        });
    }

    /** A client that is about to log in. What plugins send it here gets lost. */
    private static final class LoggingIn extends PaperPlayerLoginConnection {

        private volatile Component kickMessage;

        LoggingIn(ServerLoginPacketListenerImpl listener) {
            super(listener);
        }

        @Override
        public void disconnect(Component reason) {
            this.kickMessage = reason;
        }

        @Override
        public boolean isConnected() {
            return this.kickMessage == null;
        }
    }

    private static Fired login(patchbukkit.events.PlayerLoginEvent data, boolean refused) {
        UUID id = BridgeUtils.convertUuid(data.getPlayerUuid());
        CraftPlayer player = ShadowPlayers.logIn(id);
        Connection connection = player.getHandle().connection.connection;
        InetAddress address = ((InetSocketAddress) connection.getRemoteAddress()).getAddress();
        String hostname = connection.virtualHost == null
            ? ""
            : connection.virtualHost.getHostString() + ":" + connection.virtualHost.getPort();
        PlayerLoginEvent event = new PlayerLoginEvent(player, hostname, address, address);
        PlayerLoginEvent.Result refusal = data.getServerFull()
            ? PlayerLoginEvent.Result.KICK_FULL
            : PlayerLoginEvent.Result.KICK_OTHER;
        if (refused) event.disallow(refusal, Convert.text(data.getKickMessage()));
        return new Fired(event, answer -> {
            boolean kicked = event.getResult() != PlayerLoginEvent.Result.ALLOWED;
            answer.setCancelled(kicked);
            if (kicked) {
                ShadowPlayers.refuse(id);
                answer.setPlayerLogin(data.toBuilder().setKickMessage(Convert.json(event.kickMessage())));
            }
        });
    }

    private static Fired join(patchbukkit.events.PlayerJoinEvent data) {
        CraftPlayer player = ShadowPlayers.join(BridgeUtils.convertUuid(data.getPlayerUuid()));
        Component before = Convert.text(data.getJoinMessage());
        PlayerJoinEvent event = new PlayerJoinEvent(player, before);
        return new Fired(event, answer -> {
            Component message = event.joinMessage();
            if (isEmpty(message)) {
                answer.setPlayerJoin(data.toBuilder().setClearJoinMessage(true));
            } else if (!message.equals(before)) {
                answer.setPlayerJoin(data.toBuilder().setJoinMessage(Convert.json(message)));
            }
        });
    }

    private static Fired quit(patchbukkit.events.PlayerLeaveEvent data) {
        UUID id = BridgeUtils.convertUuid(data.getPlayerUuid());
        Component before = Convert.text(data.getLeaveMessage());
        PlayerQuitEvent event = new PlayerQuitEvent(
            Convert.player(data.getPlayerUuid()),
            before,
            data.getKicked() ? PlayerQuitEvent.QuitReason.KICKED : PlayerQuitEvent.QuitReason.DISCONNECTED
        );
        return new Fired(event, answer -> {
            // The player goes out of the world, and their own inventory closes.
            CraftEventFactory.handleInventoryCloseEvent(
                handle(data.getPlayerUuid()), InventoryCloseEvent.Reason.UNLOADED);
            ShadowPlayers.leave(id);
            Component message = event.quitMessage();
            if (isEmpty(message)) {
                answer.setPlayerLeave(data.toBuilder().setClearLeaveMessage(true));
            } else if (!message.equals(before)) {
                answer.setPlayerLeave(data.toBuilder().setLeaveMessage(Convert.json(message)));
            }
        });
    }

    private static boolean isEmpty(Component message) {
        return message == null || message.equals(Component.empty());
    }

    private static Fired kick(patchbukkit.events.PlayerKickEvent data) {
        PlayerKickEvent.Cause cause = PlayerBridge.kickCause(BridgeUtils.convertUuid(data.getPlayerUuid()));
        if (cause == null) cause = data.getTimeout() ? PlayerKickEvent.Cause.TIMEOUT : PlayerKickEvent.Cause.UNKNOWN;
        Component reason = Convert.text(data.getReason());
        Component leaveMessage = Convert.text(data.getLeaveMessage());
        PlayerKickEvent event = new PlayerKickEvent(Convert.player(data.getPlayerUuid()), reason, leaveMessage, cause);
        return new Fired(event, answer -> {
            var changed = data.toBuilder();
            if (!event.reason().equals(reason)) changed.setReason(Convert.json(event.reason()));
            if (!event.leaveMessage().equals(leaveMessage)) changed.setLeaveMessage(Convert.json(event.leaveMessage()));
            answer.setPlayerKick(changed);
        });
    }

    /** Runs all chat events, each with what the one before left of the message. */
    private static Fired chat(patchbukkit.events.PlayerChatEvent data, boolean cancelled) {
        if (cancelled) return new Fired(null);
        CraftPlayer player = (CraftPlayer) Convert.player(data.getPlayerUuid());
        if (player.isConversing()) {
            HeadlessPaperServer.get().processQueue.add(() -> player.acceptConversationInput(data.getMessage()));
            return new Fired(null, answer -> answer.setCancelled(true));
        }
        List<ChatDelivery> deliveries = ShadowChat.process(player.getHandle(), data.getMessage());
        return new Fired(null, answer -> answer
            .setCancelled(deliveries.isEmpty())
            .setPlayerChat(data.toBuilder().setHandled(true).addAllDeliveries(deliveries)));
    }

    private static Fired teleport(patchbukkit.events.PlayerTeleportEvent data) {
        Location from = new Location(
            Convert.world(data.getFromWorldUuid()),
            data.getFromX(), data.getFromY(), data.getFromZ(), data.getFromYaw(), data.getFromPitch());
        Location to = new Location(
            Convert.world(data.getToWorldUuid()),
            data.getToX(), data.getToY(), data.getToZ(), data.getToYaw(), data.getToPitch());
        PlayerTeleportEvent event = new PlayerTeleportEvent(
            Convert.player(data.getPlayerUuid()), from, to, PlayerTeleportEvent.TeleportCause.valueOf(data.getCause()));
        return new Fired(event, answer -> {
            Location target = event.getTo();
            answer.setPlayerTeleport(data.toBuilder()
                .setToX(target.getX())
                .setToY(target.getY())
                .setToZ(target.getZ())
                .setToYaw(target.getYaw())
                .setToPitch(target.getPitch())
                .setToWorldUuid(BridgeUtils.convertUuid(target.getWorld().getUID())));
        });
    }

    private static Fired changedWorld(patchbukkit.events.PlayerChangedWorldEvent data) {
        return new Fired(new PlayerChangedWorldEvent(Convert.player(data.getPlayerUuid()), Convert.world(data.getFromWorldUuid())));
    }

    private static Fired respawn(patchbukkit.events.PlayerRespawnEvent data) {
        Location place = new Location(
            Convert.world(data.getRespawnedWorldUuid()),
            data.getPosX(), data.getPosY(), data.getPosZ(), data.getYaw(), data.getPitch());
        PlayerRespawnEvent event = new PlayerRespawnEvent(
            Convert.player(data.getPlayerUuid()),
            place,
            data.getBed(),
            data.getAnchor(),
            data.getMissingBlock(),
            data.getAlive() ? PlayerRespawnEvent.RespawnReason.END_PORTAL : PlayerRespawnEvent.RespawnReason.DEATH
        );
        return new Fired(event, answer -> {
            Location target = event.getRespawnLocation();
            answer.setPlayerRespawn(data.toBuilder()
                .setPosX(target.getX())
                .setPosY(target.getY())
                .setPosZ(target.getZ())
                .setYaw(target.getYaw())
                .setPitch(target.getPitch())
                .setRespawnedWorldUuid(BridgeUtils.convertUuid(target.getWorld().getUID())));
        });
    }

    private static Fired expChange(patchbukkit.events.PlayerExpChangeEvent data) {
        PlayerExpChangeEvent event = new PlayerExpChangeEvent(Convert.player(data.getPlayerUuid()), data.getAmount());
        return new Fired(event, answer -> answer.setPlayerExpChange(data.toBuilder().setAmount(event.getAmount())));
    }

    private static Fired velocity(patchbukkit.events.PlayerVelocityEvent data) {
        PlayerVelocityEvent event = new PlayerVelocityEvent(
            Convert.player(data.getPlayerUuid()), new Vector(data.getVelocityX(), data.getVelocityY(), data.getVelocityZ()));
        return new Fired(event, answer -> answer.setPlayerVelocity(data.toBuilder()
            .setVelocityX(event.getVelocity().getX())
            .setVelocityY(event.getVelocity().getY())
            .setVelocityZ(event.getVelocity().getZ())));
    }

    private static Fired move(patchbukkit.events.PlayerMoveEvent data) {
        Location to = Convert.location(data.getTo());
        PlayerMoveEvent event = new PlayerMoveEvent(Convert.player(data.getPlayerUuid()), Convert.location(data.getFrom()), to.clone());
        return new Fired(event, answer -> {
            // What nobody changed stays exactly as it is, because a change teleports.
            if (!event.getTo().equals(to)) answer.setPlayerMove(data.toBuilder().setTo(Convert.location(event.getTo())));
        });
    }

    private static Fired interact(patchbukkit.events.PlayerInteractEvent data, boolean cancelled) {
        Player player = Convert.player(data.getPlayerUuid());
        Action action = Action.valueOf(data.getAction());
        Vec3 position = data.getBlock();
        Block block = data.hasBlock()
            ? Convert.world(data.getWorldUuid()).getBlockAt((int) position.getX(), (int) position.getY(), (int) position.getZ())
            : null;
        ItemStack item = item(data.getItem());
        PlayerInteractEvent event = new PlayerInteractEvent(
            player,
            action,
            item.isEmpty() ? null : item,
            block,
            block == null ? BlockFace.SOUTH : CraftBlock.notchToBlockFace(Direction.from3DDataValue(data.getFace())),
            hand(data.getOffHand()),
            data.hasCursor() ? vector(data.getCursor()) : null
        );
        Result useBlock = Result.valueOf(data.getUseBlock());
        if (useBlock != Result.DEFAULT) event.setUseInteractedBlock(useBlock);
        event.setUseItemInHand(cancelled ? Result.DENY : Result.valueOf(data.getUseItem()));
        return new Fired(event, answer -> {
            boolean deniesAll = event.useInteractedBlock() == Result.DENY && event.useItemInHand() == Result.DENY;
            // Nobody can cancel a click into the air with the left hand, the arm swings anyway.
            answer.setCancelled(deniesAll && action != Action.LEFT_CLICK_AIR);
            answer.setPlayerInteract(data.toBuilder()
                .setUseBlock(event.useInteractedBlock().name())
                .setUseItem(event.useItemInHand().name()));
        });
    }

    private static ServerPlayer handle(patchbukkit.common.UUID id) {
        return ((CraftPlayer) Convert.player(id)).getHandle();
    }

    private static ItemStack item(patchbukkit.itemstack.ItemStack item) {
        return CraftItemStack.asBukkitMirror(Convert.item(item));
    }

    private static patchbukkit.itemstack.ItemStack item(ItemStack item) {
        return Convert.item(CraftItemStack.asNMSCopy(item));
    }

    /** Split if there are more than one stack can have. */
    private static List<patchbukkit.itemstack.ItemStack> stacks(ItemStack item) {
        List<patchbukkit.itemstack.ItemStack> stacks = new ArrayList<>();
        for (int left = item.getAmount(); left > 0; left -= Math.min(left, Item.ABSOLUTE_MAX_STACK_SIZE)) {
            stacks.add(item(item.asQuantity(Math.min(left, Item.ABSOLUTE_MAX_STACK_SIZE))));
        }
        return stacks;
    }

    private static EquipmentSlot hand(boolean offHand) {
        return offHand ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
    }

    private static Vector vector(Vec3 vector) {
        return new Vector(vector.getX(), vector.getY(), vector.getZ());
    }

    private static Entity entity(patchbukkit.common.UUID id) {
        Entity entity = ShadowEntities.named(BridgeUtils.convertUuid(id));
        if (entity == null) throw new IllegalArgumentException("Java has no entity " + id.getValue());
        return entity;
    }

    private static Fired interactEntity(patchbukkit.events.PlayerInteractEntityEvent data) {
        Player player = Convert.player(data.getPlayerUuid());
        Entity target = entity(data.getTargetUuid());
        EquipmentSlot hand = hand(data.getOffHand());
        return new Fired(data.hasPosition()
            ? new PlayerInteractAtEntityEvent(player, target, vector(data.getPosition()), hand)
            : new PlayerInteractEntityEvent(player, target, hand));
    }

    private static Fired consume(patchbukkit.events.PlayerItemConsumeEvent data) {
        ItemStack item = item(data.getItem());
        PlayerItemConsumeEvent event = new PlayerItemConsumeEvent(
            Convert.player(data.getPlayerUuid()), item.clone(), hand(data.getOffHand()));
        if (data.hasReplacement()) event.setReplacement(item(data.getReplacement()));
        return new Fired(event, answer -> {
            var changed = data.toBuilder().clearItem().clearReplacement();
            if (!event.getItem().equals(item)) changed.setItem(item(event.getItem()));
            if (event.getReplacement() != null) changed.setReplacement(item(event.getReplacement()));
            answer.setPlayerItemConsume(changed);
        });
    }

    private static Fired foodLevel(patchbukkit.events.FoodLevelChangeEvent data) {
        FoodLevelChangeEvent event = new FoodLevelChangeEvent(
            Convert.player(data.getPlayerUuid()), data.getFoodLevel(), data.hasItem() ? item(data.getItem()) : null);
        return new Fired(event, answer -> answer.setFoodLevelChange(data.toBuilder().setFoodLevel(event.getFoodLevel())));
    }

    private static Fired death(patchbukkit.events.PlayerDeathEvent data) {
        DamageSource.Builder source = DamageSource.builder(RegistryAccess.registryAccess()
            .getRegistry(RegistryKey.DAMAGE_TYPE)
            .getOrThrow(NamespacedKey.fromString(data.getDamageType())));
        if (data.hasCausingEntity()) {
            source.withCausingEntity(entity(data.getCausingEntity()));
            source.withDirectEntity(entity(data.hasDirectEntity() ? data.getDirectEntity() : data.getCausingEntity()));
        } else if (data.hasDirectEntity()) {
            source.withDirectEntity(entity(data.getDirectEntity()));
        }
        List<ItemStack> drops = new ArrayList<>();
        for (var drop : data.getDropsList()) drops.add(item(drop));
        PlayerDeathEvent event = new PlayerDeathEvent(
            Convert.player(data.getPlayerUuid()), source.build(), drops, data.getDroppedExp(), data.getNewExp(),
            0, data.getNewLevel(), Convert.text(data.getDeathMessage()), data.getShowMessage());
        event.setKeepInventory(data.getKeepInventory());
        event.setKeepLevel(data.getKeepLevel());
        event.setReviveHealth(data.getReviveHealth());
        event.setShouldPlayDeathSound(data.getPlaySound());
        event.setDeathSound(Sound.ENTITY_PLAYER_DEATH);
        event.setDeathSoundCategory(SoundCategory.PLAYERS);
        event.setDeathSoundVolume(1);
        event.setDeathSoundPitch(1);
        return new Fired(event, answer -> {
            var changed = data.toBuilder()
                .clearDrops()
                .clearKeptItems()
                .setDroppedExp(event.shouldDropExperience() ? event.getDroppedExp() : 0)
                .setKeepInventory(event.getKeepInventory())
                .setKeepLevel(event.getKeepLevel())
                .setNewLevel(event.getNewLevel())
                .setNewExp(event.getNewExp())
                .setShowMessage(event.getShowDeathMessages())
                .setReviveHealth(event.getReviveHealth())
                .setPlaySound(event.shouldPlayDeathSound() && event.getDeathSound() != null);
            for (ItemStack drop : event.getDrops()) {
                if (drop != null) changed.addAllDrops(stacks(drop));
            }
            for (ItemStack kept : event.getItemsToKeep()) {
                if (kept != null) changed.addAllKeptItems(stacks(kept));
            }
            Component message = event.deathMessage();
            if (isEmpty(message)) {
                changed.setClearDeathMessage(true);
            } else {
                changed.setDeathMessage(Convert.json(message));
            }
            answer.setPlayerDeath(changed);
        });
    }

    private static Fired advancementDone(patchbukkit.events.PlayerAdvancementDoneEvent data) {
        AdvancementHolder advancement = HeadlessPaperServer.get().getAdvancements().get(Identifier.parse(data.getAdvancementId()));
        // Java only knows those of the game.
        if (advancement == null) return new Fired(null);
        PlayerAdvancementDoneEvent event = new PlayerAdvancementDoneEvent(
            Convert.player(data.getPlayerUuid()), advancement.toBukkit(), data.hasMessage() ? Convert.text(data.getMessage()) : null);
        Component before = event.message();
        return new Fired(event, answer -> {
            Component message = event.message();
            if (message == null) {
                answer.setPlayerAdvancementDone(data.toBuilder().clearMessage());
            } else if (!message.equals(before)) {
                answer.setPlayerAdvancementDone(data.toBuilder().setMessage(Convert.json(message)));
            }
        });
    }

    /** The server only asks when nothing else keeps the player from sleeping. */
    private static Fired bedEnter(patchbukkit.events.PlayerBedEnterEvent data) {
        ServerPlayer player = handle(data.getPlayerUuid());
        BlockPos bed = new BlockPos(data.getBedPosX(), data.getBedPosY(), data.getBedPosZ());
        BedRule rule = player.level().environmentAttributes().getValue(EnvironmentAttributes.BED_RULE, bed);
        boolean refused = CraftEventFactory.callPlayerBedEnterEvent(player, bed, rule, Either.right(Unit.INSTANCE)).left().isPresent();
        return new Fired(null, answer -> answer.setCancelled(refused));
    }

    private static Fired eggThrow(patchbukkit.events.PlayerEggThrowEvent data) {
        PlayerEggThrowEvent event = new PlayerEggThrowEvent(
            Convert.player(data.getPlayerUuid()), (Egg) entity(data.getEggUuid()), data.getHatching(), (byte) data.getNumHatches(),
            Registry.ENTITY_TYPE.getOrThrow(NamespacedKey.minecraft(data.getHatchingType())));
        return new Fired(event, answer -> answer.setPlayerEggThrow(data.toBuilder()
            .setHatching(event.isHatching())
            .setNumHatches(Math.max(0, event.getNumHatches()))
            .setHatchingType(event.getHatchingType().getKey().getKey())));
    }

    private static Fired fish(patchbukkit.events.PlayerFishEvent data) {
        Player player = Convert.player(data.getPlayerUuid());
        PlayerFishEvent.State state = PlayerFishEvent.State.valueOf(data.getState());
        FishHook hook;
        if (state == PlayerFishEvent.State.FISHING) {
            ServerPlayer handle = handle(data.getPlayerUuid());
            hook = (FishHook) new FishingHook(handle, handle.level(), 0, 0).getBukkitEntity();
        } else {
            hook = (FishHook) entity(data.getHookUuid());
        }
        PlayerFishEvent event = new PlayerFishEvent(
            player, data.hasCaughtUuid() ? entity(data.getCaughtUuid()) : null, hook, hand(data.getOffHand()), state);
        event.setExpToDrop(data.getExpToDrop());
        return new Fired(event, answer -> answer.setPlayerFish(data.toBuilder().setExpToDrop(event.getExpToDrop())));
    }
}
