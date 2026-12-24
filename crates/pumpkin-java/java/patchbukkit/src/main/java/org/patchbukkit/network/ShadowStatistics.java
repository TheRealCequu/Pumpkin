package org.patchbukkit.network;

import java.nio.file.Path;
import java.util.UUID;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.MinecraftServer;
import net.minecraft.stats.ServerStatsCounter;
import net.minecraft.stats.Stat;
import net.minecraft.world.entity.player.Player;
import org.patchbukkit.bridge.BridgeUtils;
import patchbukkit.player.PlayerCalls;
import patchbukkit.player.Statistic;

/** The statistics of a player as the server counts them. */
public final class ShadowStatistics extends ServerStatsCounter {

    private final UUID player;

    ShadowStatistics(MinecraftServer server, UUID player) {
        super(server, Path.of(""));
        this.player = player;
    }

    @Override
    public int getValue(Stat<?> stat) {
        return PlayerCalls.getStatistic(statistic(stat).build()).getValue();
    }

    @Override
    public void setValue(Player ignored, Stat<?> stat, int count) {
        PlayerCalls.setStatistic(statistic(stat).setValue(count).build());
    }

    /** The server keeps them. */
    @Override
    public void save() {}

    @SuppressWarnings("unchecked")
    private Statistic.Builder statistic(Stat<?> stat) {
        return Statistic.newBuilder()
            .setPlayer(BridgeUtils.convertUuid(player))
            .setCategory(BuiltInRegistries.STAT_TYPE.getId(stat.getType()))
            .setId(((Registry<Object>) stat.getType().getRegistry()).getId(stat.getValue()));
    }
}
