package org.patchbukkit.bootstrap;

import com.google.common.net.InetAddresses;
import com.google.protobuf.ByteString;
import io.papermc.paper.configuration.GlobalConfiguration;
import java.io.File;
import java.util.Date;
import java.util.EnumMap;
import java.util.HashMap;
import java.util.Map;
import java.util.Optional;
import java.util.UUID;
import net.bytebuddy.asm.Advice;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.server.permissions.PermissionLevel;
import net.minecraft.server.players.BanListEntry;
import net.minecraft.server.players.CachedUserNameToIdResolver;
import net.minecraft.server.players.IpBanListEntry;
import net.minecraft.server.players.NameAndId;
import net.minecraft.server.players.ServerOpList;
import net.minecraft.server.players.ServerOpListEntry;
import net.minecraft.server.players.StoredUserEntry;
import net.minecraft.server.players.StoredUserList;
import net.minecraft.server.players.UserBanList;
import net.minecraft.server.players.UserBanListEntry;
import net.minecraft.server.players.UserWhiteList;
import net.minecraft.server.players.UserWhiteListEntry;
import net.minecraft.world.level.storage.PlayerDataStorage;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.world.ShadowBlockEntities;
import patchbukkit.common.EmptyRequest;
import patchbukkit.server.ChangeUserListRequest;
import patchbukkit.server.GetUserListRequest;
import patchbukkit.server.Profile;
import patchbukkit.server.ServerCalls;
import patchbukkit.server.UserList;
import patchbukkit.server.UserListEntry;
import patchbukkit.server.UserListKind;

import static net.bytebuddy.matcher.ElementMatchers.isPublic;
import static net.bytebuddy.matcher.ElementMatchers.named;
import static net.bytebuddy.matcher.ElementMatchers.namedOneOf;
import static net.bytebuddy.matcher.ElementMatchers.returns;
import static net.bytebuddy.matcher.ElementMatchers.takesArguments;

/**
 * Operators, whitelist, bans and known players. They and their files belong to the server; the
 * lists in Java are a copy that is renewed before anybody reads it.
 */
public final class UserListBridge {

    /** The revisions of the copies. Also the lock for changes of the copies. */
    private static final Map<UserListKind, Long> REVISIONS = new EnumMap<>(UserListKind.class);

    private UserListBridge() {}

    static void patch() {
        BridgePatcher.register(StoredUserList.class, "UserListBridge", builder -> builder
            .visit(Advice.to(Read.class).on(
                namedOneOf("get", "contains", "getUserList", "isEmpty", "getEntries")
            ))
            .visit(Advice.to(Add.class).on(named("add")))
            .visit(Advice.to(Remove.class).on(named("remove").and(takesArguments(Object.class))))
            .visit(Advice.to(Clear.class).on(named("clear")))
            .visit(Advice.to(Skip.class).on(namedOneOf("save", "load")))
            .visit(Advice.to(Key.class).on(named("getKeyForUser")))
        );
        BridgePatcher.register(CachedUserNameToIdResolver.class, "UserListBridge", builder -> builder
            .visit(Advice.to(Find.class).on(named("get").and(isPublic()).and(returns(Optional.class))))
            .visit(Advice.to(FindCached.class).on(named("getIfCached")))
        );
        BridgePatcher.register(GlobalConfiguration.Proxies.class, "UserListBridge", builder -> builder
            .visit(Advice.to(HasAccountIds.class).on(named("isProxyOnlineMode")))
        );
        BridgePatcher.register(PlayerDataStorage.class, "UserListBridge", builder -> builder
            .visit(Advice.to(LoadPlayer.class).on(named("load").and(takesArguments(NameAndId.class))))
            .visit(Advice.to(PlayerFolder.class).on(named("getPlayerDir")))
        );
    }

    public static void refresh(StoredUserList<?, ?> list, Map<String, StoredUserEntry<?>> copy) {
        UserListKind kind = kind(list);
        synchronized (REVISIONS) {
            UserList answer = ServerCalls.getUserList(GetUserListRequest.newBuilder()
                .setKind(kind)
                .setRevision(REVISIONS.getOrDefault(kind, 0L))
                .build());
            if (!answer.getChanged()) return;
            Map<String, StoredUserEntry<?>> entries = new HashMap<>();
            for (UserListEntry entry : answer.getEntriesList()) {
                entries.put(entry.hasId() ? entry.getId().getValue() : entry.getName(), entry(kind, entry));
            }
            // Never empty in between, others read it without the lock.
            copy.putAll(entries);
            copy.keySet().retainAll(entries.keySet());
            REVISIONS.put(kind, answer.getRevision());
        }
    }

    public static void add(StoredUserList<?, ?> list, StoredUserEntry<?> entry) {
        UserListEntry.Builder data = user(entry.getUser());
        if (entry instanceof ServerOpListEntry op) {
            data.setLevel(op.permissions().level().id()).setBypassesPlayerLimit(op.getBypassesPlayerLimit());
        } else if (entry instanceof BanListEntry<?> ban) {
            data.setCreated(ban.getCreated().getTime()).setSource(ban.getSource());
            if (ban.getExpires() != null) data.setExpires(ban.getExpires().getTime());
            if (ban.getReason() != null) data.setReason(ban.getReason());
        }
        change(list, data, false);
    }

    public static void remove(StoredUserList<?, ?> list, Object user) {
        change(list, user(user), true);
    }

    private static void change(StoredUserList<?, ?> list, UserListEntry.Builder entry, boolean remove) {
        UserListKind kind = kind(list);
        try {
            ServerCalls.changeUserList(ChangeUserListRequest.newBuilder()
                .setKind(kind)
                .setEntry(entry)
                .setRemove(remove)
                .build());
        } catch (RuntimeException e) {
            // The copy has a change that the server does not have.
            synchronized (REVISIONS) {
                REVISIONS.remove(kind);
            }
            throw e;
        }
    }

    private static UserListEntry.Builder user(Object user) {
        if (user instanceof NameAndId player) {
            return UserListEntry.newBuilder()
                .setId(BridgeUtils.convertUuid(player.id()))
                .setName(player.name() == null ? "" : player.name());
        }
        return UserListEntry.newBuilder().setName((String) user);
    }

    private static StoredUserEntry<?> entry(UserListKind kind, UserListEntry entry) {
        Date created = new Date(entry.getCreated());
        Date expires = entry.hasExpires() ? new Date(entry.getExpires()) : null;
        if (kind == UserListKind.IP_BANS) {
            return new IpBanListEntry(entry.getName(), created, entry.getSource(), expires, entry.getReason());
        }
        NameAndId player = new NameAndId(BridgeUtils.convertUuid(entry.getId()), entry.getName());
        return switch (kind) {
            case OPERATORS -> new ServerOpListEntry(
                player,
                LevelBasedPermissionSet.forLevel(PermissionLevel.byId(entry.getLevel())),
                entry.getBypassesPlayerLimit()
            );
            case WHITELIST -> new UserWhiteListEntry(player);
            default -> new UserBanListEntry(player, created, entry.getSource(), expires, entry.getReason());
        };
    }

    public static String shortAddress(String text) {
        return InetAddresses.isInetAddress(text)
            ? InetAddresses.toAddrString(InetAddresses.forString(text))
            : text;
    }

    private static UserListKind kind(StoredUserList<?, ?> list) {
        if (list instanceof ServerOpList) return UserListKind.OPERATORS;
        if (list instanceof UserWhiteList) return UserListKind.WHITELIST;
        return list instanceof UserBanList ? UserListKind.PLAYER_BANS : UserListKind.IP_BANS;
    }

    /** A player the server knows, by name or id. */
    public static NameAndId find(Object nameOrId) {
        Profile.Builder request = Profile.newBuilder();
        if (nameOrId instanceof UUID id) {
            request.setId(BridgeUtils.convertUuid(id));
        } else {
            request.setName((String) nameOrId);
        }
        Profile found = ServerCalls.findProfile(request.build());
        return found.hasId() ? new NameAndId(BridgeUtils.convertUuid(found.getId()), found.getName()) : null;
    }

    /** The server has the file, it is only read here. */
    public static final class LoadPlayer {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            return true;
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Argument(0) NameAndId player,
            @Advice.Return(readOnly = false) Optional<CompoundTag> data
        ) {
            data = savedPlayer(player.id());
        }
    }

    public static Optional<CompoundTag> savedPlayer(UUID id) {
        ByteString nbt = ServerCalls.getSavedPlayer(BridgeUtils.convertUuid(id)).getNbt();
        return nbt.isEmpty() ? Optional.empty() : Optional.of(ShadowBlockEntities.read(nbt));
    }

    /** That of the server, for those who look which players there are. */
    public static final class PlayerFolder {
        @Advice.OnMethodExit
        public static void onExit(@Advice.Return(readOnly = false) File folder) {
            folder = playerFolder();
        }
    }

    public static File playerFolder() {
        return new File(ServerCalls.getServerInfo(EmptyRequest.getDefaultInstance()).getPlayerDataFolder());
    }

    public static final class Read {
        @Advice.OnMethodEnter
        public static void onEnter(
            @Advice.This StoredUserList<?, ?> list,
            @Advice.FieldValue("map") Map<String, StoredUserEntry<?>> copy
        ) {
            refresh(list, copy);
        }
    }

    public static final class Add {
        @Advice.OnMethodEnter
        public static void onEnter(
            @Advice.This StoredUserList<?, ?> list,
            @Advice.FieldValue("map") Map<String, StoredUserEntry<?>> copy
        ) {
            refresh(list, copy);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.This StoredUserList<?, ?> list,
            @Advice.Argument(0) StoredUserEntry<?> entry,
            @Advice.Return boolean added
        ) {
            if (added) add(list, entry);
        }
    }

    public static final class Remove {
        @Advice.OnMethodEnter
        public static void onEnter(
            @Advice.This StoredUserList<?, ?> list,
            @Advice.FieldValue("map") Map<String, StoredUserEntry<?>> copy
        ) {
            refresh(list, copy);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.This StoredUserList<?, ?> list,
            @Advice.Argument(0) Object user,
            @Advice.Return boolean removed
        ) {
            if (removed) remove(list, user);
        }
    }

    public static final class Clear {
        @Advice.OnMethodEnter
        public static void onEnter(
            @Advice.This StoredUserList<?, ?> list,
            @Advice.FieldValue("map") Map<String, StoredUserEntry<?>> copy
        ) {
            refresh(list, copy);
            for (StoredUserEntry<?> entry : copy.values()) {
                remove(list, entry.getUser());
            }
        }
    }

    public static final class Key {
        /** The server has one way to write an address, Java's own is another. */
        @Advice.OnMethodExit
        public static void onExit(@Advice.Return(readOnly = false) String key) {
            if (key.indexOf(':') >= 0) key = shortAddress(key);
        }
    }

    public static final class Skip {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static boolean onEnter() {
            return true;
        }
    }

    public static final class Find {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static NameAndId onEnter(@Advice.Argument(0) Object nameOrId) {
            return find(nameOrId);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter NameAndId found,
            @Advice.Return(readOnly = false) Optional<NameAndId> answer
        ) {
            if (found != null) answer = Optional.of(found);
        }
    }

    /** The settings of a proxy are in the server's own file. */
    public static final class HasAccountIds {
        @Advice.OnMethodExit
        public static void onExit(@Advice.Return(readOnly = false) boolean answer) {
            answer = ServerBridge.info().getHasAccountIds();
        }
    }

    public static final class FindCached {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        public static NameAndId onEnter(@Advice.Argument(0) String name) {
            return find(name);
        }

        @Advice.OnMethodExit
        public static void onExit(
            @Advice.Enter NameAndId found,
            @Advice.Return(readOnly = false) NameAndId answer
        ) {
            if (found != null) answer = found;
        }
    }
}
