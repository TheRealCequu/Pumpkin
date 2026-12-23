package phynix.probe;

import me.clip.placeholderapi.expansion.PlaceholderExpansion;
import org.bukkit.OfflinePlayer;

/** {@code %phynix_name%} of PlaceholderAPI. */
final class NameExpansion extends PlaceholderExpansion {
    @Override
    public String getIdentifier() {
        return "phynix";
    }

    @Override
    public String getAuthor() {
        return "Phynix";
    }

    @Override
    public String getVersion() {
        return "1";
    }

    @Override
    public String onRequest(OfflinePlayer player, String parameters) {
        return parameters.equals("name") && player != null ? player.getName() : null;
    }
}
