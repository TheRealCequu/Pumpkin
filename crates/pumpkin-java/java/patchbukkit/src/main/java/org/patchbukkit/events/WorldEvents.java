package org.patchbukkit.events;

import io.papermc.paper.world.PaperWorldClock;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.LightningBolt;
import org.bukkit.Chunk;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.craftbukkit.CraftChunk;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.entity.LightningStrike;
import org.bukkit.event.weather.LightningStrikeEvent;
import org.bukkit.event.weather.ThunderChangeEvent;
import org.bukkit.event.weather.WeatherChangeEvent;
import org.bukkit.event.world.ChunkLoadEvent;
import org.bukkit.event.world.ChunkUnloadEvent;
import org.bukkit.event.world.ClockTimeSkipEvent;
import org.bukkit.event.world.SpawnChangeEvent;
import org.bukkit.event.world.TimeSkipEvent;
import org.bukkit.event.world.WorldSaveEvent;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.ChunkLoad;
import patchbukkit.events.Event;

/** Events of worlds. src/events/world.rs is the other half. */
final class WorldEvents {

    private WorldEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case CHUNK_LOAD -> chunkLoad(event.getChunkLoad());
            case CHUNK_UNLOAD -> chunkUnload(event.getChunkUnload());
            case LIGHTNING_STRIKE -> lightning(event.getLightningStrike());
            case SPAWN_CHANGE -> spawn(event.getSpawnChange());
            case THUNDER_CHANGE -> new Fired(new ThunderChangeEvent(
                Convert.world(event.getThunderChange().getWorldUuid()),
                event.getThunderChange().getToThunderState(),
                ThunderChangeEvent.Cause.valueOf(event.getThunderChange().getCause())));
            case TIME_SKIP -> timeSkip(event.getTimeSkip());
            case WEATHER_CHANGE -> new Fired(new WeatherChangeEvent(
                Convert.world(event.getWeatherChange().getWorldUuid()),
                event.getWeatherChange().getToWeatherState(),
                WeatherChangeEvent.Cause.valueOf(event.getWeatherChange().getCause())));
            case WORLD_SAVE -> new Fired(new WorldSaveEvent(Convert.world(event.getWorldSave().getWorldUuid())));
            default -> null;
        };
    }

    /** The lightning is not in the world yet, and never comes there if a plugin is against it. */
    private static Fired lightning(patchbukkit.events.LightningStrikeEvent data) {
        World world = Convert.world(data.getWorldUuid());
        LightningBolt bolt = new LightningBolt(EntityTypes.LIGHTNING_BOLT, ((CraftWorld) world).getHandle());
        bolt.setPos(data.getPosX(), data.getPosY(), data.getPosZ());
        bolt.isEffect = data.getIsEffect();
        return new Fired(new LightningStrikeEvent(world, (LightningStrike) bolt.getBukkitEntity(),
            LightningStrikeEvent.Cause.valueOf(data.getCause())));
    }

    private static Fired spawn(patchbukkit.events.SpawnChangeEvent data) {
        World world = Convert.world(data.getWorldUuid());
        return new Fired(new SpawnChangeEvent(world, new Location(world,
            data.getPreviousPositionX(), data.getPreviousPositionY(), data.getPreviousPositionZ(),
            data.getPreviousYaw(), data.getPreviousPitch())));
    }

    private static Fired timeSkip(patchbukkit.events.TimeSkipEvent data) {
        World world = Convert.world(data.getWorldUuid());
        TimeSkipEvent event = new TimeSkipEvent(world,
            PaperWorldClock.minecraftHolderToBukkit(((CraftWorld) world).getHandle().dimensionType().defaultClock().orElseThrow()),
            ClockTimeSkipEvent.SkipReason.valueOf(data.getReason()), data.getSkipAmount());
        return new Fired(event, answer -> answer.setTimeSkip(data.toBuilder().setSkipAmount(event.getSkipAmount())));
    }

    private static Fired chunkLoad(ChunkLoad data) {
        return new Fired(new ChunkLoadEvent(chunk(data.getWorldUuid(), data.getChunkX(), data.getChunkZ()), data.getNew()));
    }

    private static Fired chunkUnload(patchbukkit.events.ChunkUnloadEvent data) {
        return new Fired(new ChunkUnloadEvent(chunk(data.getWorldUuid(), data.getChunkX(), data.getChunkZ())));
    }

    /** Doesn't load the chunk, which would undo an unload. */
    private static Chunk chunk(patchbukkit.common.UUID world, int x, int z) {
        return new CraftChunk(((CraftWorld) Convert.world(world)).getHandle(), x, z);
    }
}
