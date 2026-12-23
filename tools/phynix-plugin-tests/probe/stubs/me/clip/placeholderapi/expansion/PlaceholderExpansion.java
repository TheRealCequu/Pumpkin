package me.clip.placeholderapi.expansion;

public abstract class PlaceholderExpansion extends me.clip.placeholderapi.PlaceholderHook {
    public abstract String getIdentifier();

    public abstract String getAuthor();

    public abstract String getVersion();

    public boolean register() {
        return false;
    }
}
