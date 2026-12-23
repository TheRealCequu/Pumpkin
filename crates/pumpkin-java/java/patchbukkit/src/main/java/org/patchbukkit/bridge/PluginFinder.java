package org.patchbukkit.bridge;

import java.net.URLClassLoader;
import org.bukkit.Bukkit;
import org.bukkit.plugin.Plugin;

/** Finds the plugin a stack trace belongs to. */
final class PluginFinder {

    private PluginFinder() {}

    static String find(StackTraceElement[] stack) {
        if (Bukkit.getServer() == null) return null;
        Plugin[] plugins = Bukkit.getPluginManager().getPlugins();
        for (StackTraceElement element : stack) {
            String file = element.getClassName().replace('.', '/') + ".class";
            for (Plugin plugin : plugins) {
                if (plugin.getClass().getClassLoader() instanceof URLClassLoader loader && loader.findResource(file) != null) {
                    return plugin.getName();
                }
            }
        }
        return null;
    }
}
