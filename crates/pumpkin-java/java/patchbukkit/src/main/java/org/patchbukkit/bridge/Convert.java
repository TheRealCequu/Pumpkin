package org.patchbukkit.bridge;

import com.google.protobuf.ByteString;
import com.mojang.serialization.DynamicOps;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.item.ItemStack;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.entity.Player;
import org.patchbukkit.bootstrap.HeadlessPaperServer;
import org.patchbukkit.network.VirtualChannelManager;
import patchbukkit.player.PlayerCalls;
import patchbukkit.player.PlayerProfile;

/** What the messages of the server stand for in Bukkit. Nothing here makes up a value. */
public final class Convert {

    private Convert() {}

    public static World world(patchbukkit.common.UUID id) {
        World world = Bukkit.getWorld(BridgeUtils.convertUuid(id));
        if (world == null) throw new IllegalArgumentException("Java has no world " + id.getValue());
        return world;
    }

    public static Location location(patchbukkit.common.Location location) {
        patchbukkit.common.Vec3 position = location.getPosition();
        return new Location(world(location.getWorld().getUuid()),
            position.getX(), position.getY(), position.getZ(), location.getYaw(), location.getPitch());
    }

    public static Player player(patchbukkit.common.UUID id) {
        UUID uuid = BridgeUtils.convertUuid(id);
        Player online = Bukkit.getPlayer(uuid);
        if (online != null) return online;
        PlayerProfile profile = PlayerCalls.getPlayerProfile(id);
        ServerPlayer player = VirtualChannelManager.getInstance()
            .getOrCreateServerPlayer(uuid, profile.getName(), profile.getEntityId());
        if (player == null) throw new IllegalStateException("Java has no player " + profile.getName());
        return player.getBukkitEntity();
    }

    public static Component text(String json) {
        return GsonComponentSerializer.gson().deserialize(json);
    }

    public static String json(Component text) {
        return GsonComponentSerializer.gson().serialize(text);
    }

    /** The item with everything that is stored on it. An unknown item is an error, not an empty slot. */
    public static ItemStack item(patchbukkit.itemstack.ItemStack item) {
        if (item.getItemNbt().isEmpty()) return ItemStack.EMPTY;
        try {
            CompoundTag tag = NbtIo.read(new DataInputStream(new ByteArrayInputStream(item.getItemNbt().toByteArray())));
            ItemStack stack = ItemStack.CODEC.parse(itemOps(), tag).getOrThrow();
            stack.setCount(item.getAmount());
            return stack;
        } catch (IOException e) {
            throw new IllegalArgumentException("The item " + item.getType() + " can't be read", e);
        }
    }

    public static patchbukkit.itemstack.ItemStack item(ItemStack item) {
        if (item.isEmpty()) return patchbukkit.itemstack.ItemStack.getDefaultInstance();
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try {
            // The codec takes up to 99. The count is `amount`, on both sides.
            NbtIo.write((CompoundTag) ItemStack.CODEC.encodeStart(itemOps(), item.copyWithCount(1)).getOrThrow(), new DataOutputStream(bytes));
        } catch (IOException e) {
            throw new IllegalStateException(e);
        }
        return patchbukkit.itemstack.ItemStack.newBuilder()
            .setType(BuiltInRegistries.ITEM.getKey(item.getItem()).toString())
            .setAmount(item.getCount())
            .setItemNbt(ByteString.copyFrom(bytes.toByteArray()))
            .build();
    }

    private static DynamicOps<Tag> itemOps() {
        return HeadlessPaperServer.get().registryAccess().createSerializationContext(NbtOps.INSTANCE);
    }
}
