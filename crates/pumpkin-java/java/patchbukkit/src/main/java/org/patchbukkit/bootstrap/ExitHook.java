package org.patchbukkit.bootstrap;

/** What {@link Runtime#exit} does instead. {@link ExitBridge} puts this class among those of Java itself. */
public final class ExitHook {

    public static volatile Runnable stop;

    private ExitHook() {}
}
