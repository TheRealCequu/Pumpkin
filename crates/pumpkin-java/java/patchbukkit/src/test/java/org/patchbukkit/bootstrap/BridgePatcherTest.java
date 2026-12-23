package org.patchbukkit.bootstrap;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import net.bytebuddy.implementation.FixedValue;
import net.bytebuddy.matcher.ElementMatchers;
import org.junit.jupiter.api.Test;

class BridgePatcherTest {

    public static class Target {
        public String name() {
            return "paper";
        }
    }

    @Test
    void aHookWithoutAMethodIsAnError() {
        BridgePatcher.register(Target.class, "One", builder -> builder
            .method(ElementMatchers.named("name")).intercept(FixedValue.value("bridge")));
        BridgePatcher.register(Target.class, "Two", builder -> builder
            .method(ElementMatchers.named("getName")).intercept(FixedValue.value("bridge")));

        String error = assertThrows(IllegalStateException.class, BridgePatcher::applyAll).getMessage();
        assertTrue(error.contains("Two") && error.contains("getName") && !error.contains("One"), error);
        assertEquals("bridge", new Target().name());
    }

    @Test
    void everyHookFitsThisVersionOfPaper() {
        WorldBridge.patch();
        EntityBridge.patch();
        PlayerBridge.patch();
        InventoryBridge.patch();
        ServerBridge.patch();
        EventBridge.patch();
        CommandBridge.patch();
        BridgePatcher.applyAll();
    }
}
