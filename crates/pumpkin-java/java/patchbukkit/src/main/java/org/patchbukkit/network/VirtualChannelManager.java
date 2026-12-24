package org.patchbukkit.network;

import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.logging.Level;
import java.util.logging.Logger;

/**
 * Takes the packets of the server through the virtual channels of the players, for plugins that
 * hook into them. {@link ShadowPlayers} makes the channels.
 */
public final class VirtualChannelManager {

    private static final Logger LOGGER = Logger.getLogger("VirtualChannelManager");
    private static final VirtualChannelManager INSTANCE = new VirtualChannelManager();

    private final Map<UUID, PatchBukkitVirtualChannel> channels = new ConcurrentHashMap<>();

    private static final java.util.concurrent.atomic.AtomicLong INBOUND_COUNT = new java.util.concurrent.atomic.AtomicLong();
    private static final java.util.concurrent.atomic.AtomicLong OUTBOUND_COUNT = new java.util.concurrent.atomic.AtomicLong();

    private VirtualChannelManager() {}

    public static VirtualChannelManager getInstance() {
        return INSTANCE;
    }

    void add(PatchBukkitVirtualChannel channel) {
        channels.put(channel.getPlayerUuid(), channel);
        refreshPacketInterceptionState();
    }

    void remove(PatchBukkitVirtualChannel channel) {
        channels.remove(channel.getPlayerUuid(), channel);
        refreshPacketInterceptionState();
    }

    public static boolean hasPacketPlugins() {
        return hasNettyInjectors();
    }

    /**
     * Generic detection of Netty-level packet interception, independent of which library a plugin
     * shades or relocates: on Paper, packet libraries either register a Paper
     * {@link io.papermc.paper.network.ChannelInitializeListener} or inject a handler into the
     * server channel pipeline of {@code ServerConnectionListener}. If either happened, every
     * play-phase packet (including the very first join teleport) must flow through the virtual
     * channel pipeline, exactly as on a real Paper server.
     */
    private static boolean hasNettyInjectors() {
        try {
            if (!io.papermc.paper.network.ChannelInitializeListenerHolder.getListeners().isEmpty()) {
                return true;
            }
        } catch (Throwable ignored) {}
        try {
            if (!org.patchbukkit.bootstrap.HeadlessPaperServer.isBooted()) return false;
            net.minecraft.server.network.ServerConnectionListener scl =
                    org.patchbukkit.bootstrap.HeadlessPaperServer.get().getConnection();
            if (scl == null) return false;
            java.lang.reflect.Field channelsField =
                    net.minecraft.server.network.ServerConnectionListener.class.getDeclaredField("channels");
            channelsField.setAccessible(true);
            @SuppressWarnings("unchecked")
            java.util.List<io.netty.channel.ChannelFuture> chList =
                    (java.util.List<io.netty.channel.ChannelFuture>) channelsField.get(scl);
            if (chList == null) return false;
            for (io.netty.channel.ChannelFuture cf : chList) {
                if (cf == null || cf.channel() == null) continue;
                for (String name : cf.channel().pipeline().names()) {
                    if (!name.startsWith("DefaultChannelPipeline$TailContext")
                            && !name.startsWith("EmbeddedChannel$")) {
                        return true;
                    }
                }
            }
        } catch (Throwable ignored) {}
        return false;
    }

    private static volatile boolean lastInterceptionState = false;
    private static final java.util.concurrent.atomic.AtomicBoolean WARNED = new java.util.concurrent.atomic.AtomicBoolean();

    /**
     * Updates Rust-side {@code PACKET_INTERCEPTION_ENABLED} flag based on whether any active
     * virtual channel has custom Netty pipeline handlers attached or packet plugins are installed.
     */
    public void refreshPacketInterceptionState() {
        boolean needed = hasPacketPlugins();
        if (!needed) {
            for (PatchBukkitVirtualChannel ch : channels.values()) {
                if (ch != null && ch.isOpen() && ch.hasCustomPipelineHandlers()) {
                    needed = true;
                    break;
                }
            }
        }
        // The server starts without it.
        if (needed == lastInterceptionState) return;
        lastInterceptionState = needed;
        try {
            org.patchbukkit.bridge.NativeFastPathFfi.setPacketInterception(needed);
        } catch (org.patchbukkit.bridge.NativeCallException e) {
            // Whoever calls this makes a player or starts the server, and other plugins need both.
            if (needed && WARNED.compareAndSet(false, true)) {
                LOGGER.warning("A plugin wants to read or change the packets of the server. Phynix does not support this yet: the plugin only sees the packets that plugins send.");
            }
        }
    }

    /**
     * Drains pending and scheduled tasks across all active player virtual channels.
     * Invoked every server tick from {@link org.patchbukkit.bootstrap.SchedulerBridge#heartbeat}.
     */
    public void tickChannels() {
        for (PatchBukkitVirtualChannel ch : channels.values()) {
            if (ch != null && ch.isActive()) {
                ch.drainPendingTasks();
            }
        }
    }

    private static void writeVarInt(ByteBuf buf, int value) {
        while ((value & ~0x7F) != 0) {
            buf.writeByte((value & 0x7F) | 0x80);
            value >>>= 7;
        }
        buf.writeByte(value);
    }

    /**
     * Direct Panama FFM upcall entrypoint invoked from Rust (`try_dispatch_packet_upcall`)
     * without JNI method lookup, `JByteArray` allocation, or Protobuf serialization.
     */
    public static int handlePacketUpcall(
        long uuidMsb,
        long uuidLsb,
        int packetId,
        long payloadAddr,
        int payloadLen,
        int isOutbound
    ) {
        if (payloadLen < 0 || (payloadLen > 0 && payloadAddr == 0L)) return 0;
        UUID uuid = new UUID(uuidMsb, uuidLsb);
        PatchBukkitVirtualChannel channel = INSTANCE.channels.get(uuid);
        if (channel == null || !channel.isActive() || !channel.hasCustomPipelineHandlers()) return 0;

        byte[] payload = payloadLen > 0
            ? java.lang.foreign.MemorySegment.ofAddress(payloadAddr)
                .reinterpret(payloadLen)
                .toArray(java.lang.foreign.ValueLayout.JAVA_BYTE)
            : new byte[0];

        if (isOutbound != 0) {
            return INSTANCE.handlePacketSent(uuid, packetId, payload) ? 1 : 0;
        }
        INSTANCE.handlePacketReceived(uuid, packetId, payload);
        return 0;
    }

    public void handlePacketReceived(UUID uuid, int packetId, byte[] payload) {
        if (uuid == null || payload == null) return;
        LOGGER.fine("[VirtualChannelManager] handlePacketReceived: uuid=" + uuid + " packetId=0x" + Integer.toHexString(packetId) + " len=" + payload.length);
        PatchBukkitVirtualChannel channel = channels.get(uuid);
        if (channel == null || !channel.isActive() || !channel.hasCustomPipelineHandlers()) {
            LOGGER.warning("[VirtualChannelManager] handlePacketReceived SKIPPED (no active channel or no custom handlers): uuid=" + uuid);
            return;
        }

        try {
            ByteBuf buffer;
            if ((org.patchbukkit.bootstrap.HeadlessPaperServer.isBooted()
                    || channel.pipeline().get("decoder") instanceof net.minecraft.network.PacketDecoder)
                    && packetId >= 0) {
                buffer = channel.alloc().buffer(5 + payload.length);
                writeVarInt(buffer, packetId);
                buffer.writeBytes(payload);
            } else {
                buffer = Unpooled.wrappedBuffer(payload);
            }
            channel.fireInbound(buffer);
            long n = INBOUND_COUNT.incrementAndGet();
            if (LOGGER.isLoggable(Level.FINE) && (n == 1 || n % 2000 == 0)) {
                LOGGER.fine("[VirtualChannelManager] inbound packets forwarded to PacketEvents: " + n
                    + " (last id=0x" + Integer.toHexString(packetId) + ", handlers=" + channel.pipeline().names() + ")");
            }
        } catch (Throwable t) {
            LOGGER.log(Level.WARNING, "[VirtualChannelManager] Error in inbound packet processing for " + uuid, t);
        }
    }

    private static volatile net.minecraft.network.ProtocolInfo<net.minecraft.network.protocol.game.ClientGamePacketListener> clientboundProtocol;

    public static net.minecraft.network.ProtocolInfo<net.minecraft.network.protocol.game.ClientGamePacketListener> getClientboundProtocol() {
        net.minecraft.network.ProtocolInfo<net.minecraft.network.protocol.game.ClientGamePacketListener> p = clientboundProtocol;
        if (p == null) {
            net.minecraft.server.dedicated.DedicatedServer dedicatedServer = org.patchbukkit.bootstrap.HeadlessPaperServer.get();
            if (dedicatedServer != null) {
                p = net.minecraft.network.protocol.game.GameProtocols.CLIENTBOUND_TEMPLATE.bind(
                        net.minecraft.network.RegistryFriendlyByteBuf.decorator(dedicatedServer.registryAccess())
                );
                clientboundProtocol = p;
            }
        }
        return p;
    }

    /**
     * Runs an outbound packet through the player's virtual pipeline (PacketEvents etc.).
     *
     * <p>Returns {@code true} when the pipeline took ownership of the packet: it is written out
     * through {@code bridge_outbound} in pipeline order, so packets a plugin sends before/after it
     * (e.g. pre/post transactions) keep their position relative to it on the wire, exactly as
     * on a real Paper server. The caller must then NOT send the packet itself. Returns
     * {@code false} when the caller still has to send it.
     */
    public boolean handlePacketSent(UUID uuid, int packetId, byte[] payload) {
        if (uuid == null || payload == null) return false;
        LOGGER.fine("[VirtualChannelManager] handlePacketSent: uuid=" + uuid + " packetId=0x" + Integer.toHexString(packetId) + " len=" + payload.length);
        PatchBukkitVirtualChannel channel = channels.get(uuid);
        if (channel == null || !channel.isActive() || !channel.hasCustomPipelineHandlers()) {
            LOGGER.warning("[VirtualChannelManager] handlePacketSent SKIPPED (no active channel or no custom handlers): uuid=" + uuid);
            return false;
        }

        if (!(org.patchbukkit.bootstrap.HeadlessPaperServer.isBooted() && packetId >= 0)) {
            PatchBukkitVirtualChannel.quiet();
            try {
                channel.writeAndFlush(Unpooled.wrappedBuffer(payload));
            } catch (Throwable t) {
                LOGGER.log(Level.WARNING, "[VirtualChannelManager] Error in outbound packet processing for " + uuid, t);
            } finally {
                PatchBukkitVirtualChannel.loud();
            }
            return false;
        }

        try {
            ByteBuf buffer = channel.alloc().buffer(5 + payload.length);
            writeVarInt(buffer, packetId);
            buffer.writeBytes(payload);

            net.minecraft.network.ProtocolInfo<net.minecraft.network.protocol.game.ClientGamePacketListener> protocol = getClientboundProtocol();
            if (packetId == 0x49 || packetId == 73) {
                LOGGER.info("[VirtualChannelManager] Attempting to decode 0x49: protocol=" + (protocol != null)
                    + " encoder=" + (channel.pipeline().get("encoder") != null ? channel.pipeline().get("encoder").getClass().getName() : "null")
                    + " handlers=" + channel.pipeline().names());
            }
            if (protocol != null && channel.pipeline().get("encoder") instanceof net.minecraft.network.PacketEncoder) {
                try {
                    net.minecraft.network.protocol.Packet<?> packet = protocol.codec().decode(buffer);
                    if (packet != null) {
                        io.netty.util.ReferenceCountUtil.release(buffer);
                        io.netty.channel.ChannelFuture writeFuture = channel.writeAndFlush(packet);
                        if (writeFuture.cause() != null) {
                            LOGGER.log(Level.WARNING, "[VirtualChannelManager] Outbound write failed for 0x" + Integer.toHexString(packetId), writeFuture.cause());
                        }
                        channel.runPendingTasks();
                        channel.drainPendingTasks();
                        long n = OUTBOUND_COUNT.incrementAndGet();
                        if (LOGGER.isLoggable(Level.FINE) && (n == 1 || n % 1000 == 0)) {
                            LOGGER.fine("[VirtualChannelManager] Outbound packet decoded & forwarded to PacketEvents: " + n
                                + " (last id=0x" + Integer.toHexString(packetId) + " class=" + packet.getClass().getSimpleName() + ")");
                        }
                        return true;
                    }
                } catch (Throwable t) {
                    LOGGER.log(Level.WARNING, "[VirtualChannelManager] Failed to decode outbound packet 0x"
                        + Integer.toHexString(packetId) + " (" + payload.length + " bytes) as NMS packet, falling back to raw ByteBuf", t);
                    buffer.readerIndex(0);
                }
            }

            channel.writeAndFlush(buffer);
            long n = OUTBOUND_COUNT.incrementAndGet();
            if (packetId == 0x49 || packetId == 73) {
                LOGGER.warning("[VirtualChannelManager] OUTBOUND 0x49 FELL BACK TO RAW BYTEBUF!");
            }
            return true;
        } catch (Throwable t) {
            LOGGER.log(Level.WARNING, "[VirtualChannelManager] Error in outbound packet processing for " + uuid, t);
            return false;
        }
    }
}
