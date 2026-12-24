package org.patchbukkit.world;

import com.google.common.collect.MapMaker;
import com.google.protobuf.ByteString;
import com.mojang.logging.LogUtils;
import java.util.Map;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.persistence.DirtyCraftPersistentDataContainer;
import patchbukkit.world.ChunkRequest;
import patchbukkit.world.SetChunkDataRequest;
import patchbukkit.world.WorldCalls;

/** What plugins store on chunks. The server saves it with the chunk. */
public final class ChunkValues {

    private static final Map<DirtyCraftPersistentDataContainer, ChunkRequest> KNOWN = new MapMaker().weakKeys().makeMap();

    private ChunkValues() {}

    /** The container of the chunk, with what the server has stored for it. */
    static synchronized DirtyCraftPersistentDataContainer get(ShadowChunk chunk) {
        DirtyCraftPersistentDataContainer values = chunk.persistentDataContainer;
        if (!KNOWN.containsKey(values)) {
            ByteString stored = WorldCalls.getChunkData(chunk.request()).getValues();
            if (!stored.isEmpty()) values.putAll(ShadowBlockEntities.read(stored));
            values.dirty(false);
            KNOWN.put(values, chunk.request());
        }
        // Until it is stored, nobody may throw the chunk away.
        ShadowBlockEntities.keep(chunk);
        return values;
    }

    /** Stores what plugins have changed. */
    public static void flush() {
        if (!Bukkit.isPrimaryThread()) return;
        KNOWN.forEach((values, chunk) -> {
            if (!values.dirty()) return;
            values.dirty(false);
            try {
                WorldCalls.setChunkData(SetChunkDataRequest.newBuilder()
                    .setChunk(chunk)
                    .setValues(ShadowBlockEntities.write(values.toTagCompound()))
                    .build());
            } catch (RuntimeException e) {
                LogUtils.getLogger().error("The data of a plugin on chunk {}, {} is lost", chunk.getX(), chunk.getZ(), e);
            }
        });
    }
}
