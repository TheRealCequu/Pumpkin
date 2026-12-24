package org.patchbukkit.world;

import java.util.HashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.core.Holder;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.world.level.biome.Biome;
import org.patchbukkit.bootstrap.HeadlessPaperServer;
import patchbukkit.common.EmptyRequest;
import patchbukkit.world.WorldCalls;

/** The numbers that the server has for the biomes. They differ from those of Java's registry. */
final class ShadowBiomes {

    private static final List<Holder<Biome>> BY_NUMBER;
    private static final Map<Holder<Biome>, Integer> NUMBERS = new HashMap<>();

    static {
        Registry<Biome> registry = HeadlessPaperServer.get().registryAccess().lookupOrThrow(Registries.BIOME);
        BY_NUMBER = WorldCalls.getBiomes(EmptyRequest.getDefaultInstance()).getBiomesList().stream()
            .<Holder<Biome>>map(name -> registry.get(Identifier.parse(name))
                .orElseThrow(() -> new IllegalStateException("Java has no biome " + name)))
            .toList();
        for (int number = 0; number < BY_NUMBER.size(); number++) {
            NUMBERS.put(BY_NUMBER.get(number), number);
        }
    }

    private ShadowBiomes() {}

    static Holder<Biome> get(int number) {
        return BY_NUMBER.get(number);
    }

    static int number(Holder<Biome> biome) {
        Integer number = NUMBERS.get(biome);
        if (number == null) throw new IllegalArgumentException("The server has no biome " + biome.getRegisteredName());
        return number;
    }
}
