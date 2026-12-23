package org.patchbukkit.world;

import java.util.function.ToIntFunction;
import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.tags.FluidTags;
import net.minecraft.world.level.material.Fluid;

import net.minecraft.world.ticks.LevelTicks;
import net.minecraft.world.ticks.ScheduledTick;
import org.patchbukkit.bridge.NativeFastPathFfi;

/** The scheduled ticks of the blocks or fluids of a world. The server has them. */
final class ShadowTicks<T> extends LevelTicks<T> {

    private final ServerLevel level;
    private final int schedule;
    private final int has;
    private final ToIntFunction<T> number;

    /**
     * @param schedule the kind of {@link NativeFastPathFfi#updateBlock} that schedules a tick
     * @param has      the one that looks for it
     */
    ShadowTicks(ServerLevel level, int schedule, int has, ToIntFunction<T> number) {
        super(chunk -> false);
        this.level = level;
        this.schedule = schedule;
        this.has = has;
        this.number = number;
    }

    /** Flowing fluids share their ticks with the source. */
    static int fluid(Fluid fluid) {
        if (fluid.defaultFluidState().is(FluidTags.WATER)) return 1;
        if (fluid.defaultFluidState().is(FluidTags.LAVA)) return 2;
        throw new IllegalArgumentException("The server has no fluid " + fluid);
    }

    private boolean update(BlockPos pos, int kind, T type, int more) {
        return NativeFastPathFfi.updateBlock(
            level.getWorld().getUID(), pos.getX(), pos.getY(), pos.getZ(), kind, number.applyAsInt(type), more);
    }

    @Override
    public void schedule(ScheduledTick<T> tick) {
        long delay = Math.max(0, tick.triggerTick() - level.getGameTime());
        update(tick.pos(), schedule, tick.type(), Math.toIntExact(delay) << 3 | tick.priority().getValue() + 3);
    }

    @Override
    public boolean hasScheduledTick(BlockPos pos, T type) {
        return update(pos, has, type, 0);
    }

    /** Regions tick on their own, so for a plugin there is no tick that runs right now. */
    @Override
    public boolean willTickThisTick(BlockPos pos, T type) {
        return false;
    }
}
