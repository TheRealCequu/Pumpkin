package org.patchbukkit.events;

import static org.patchbukkit.events.BlockEvents.block;
import static org.patchbukkit.events.BlockEvents.entity;
import static org.patchbukkit.events.BlockEvents.id;
import static org.patchbukkit.events.BlockEvents.state;

import java.util.ArrayList;
import java.util.List;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.WorldlyContainerHolder;
import org.bukkit.Material;
import org.bukkit.Tag;
import org.bukkit.TreeType;
import org.bukkit.block.Block;
import org.bukkit.block.BlockState;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.data.Waterlogged;
import org.bukkit.craftbukkit.CraftTreeType;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.block.CraftBlock;
import org.bukkit.craftbukkit.inventory.CraftBlockInventoryHolder;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Item;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Vindicator;
import org.bukkit.entity.Zombie;
import org.bukkit.event.block.BlockFadeEvent;
import org.bukkit.event.block.BlockGrowEvent;
import org.bukkit.event.block.MoistureChangeEvent;
import org.bukkit.event.block.SpongeAbsorbEvent;
import org.bukkit.event.entity.EntityBreakDoorEvent;
import org.bukkit.event.entity.EntityChangeBlockEvent;
import org.bukkit.event.entity.EntityInteractEvent;
import org.bukkit.event.inventory.InventoryMoveItemEvent;
import org.bukkit.event.inventory.InventoryPickupItemEvent;
import org.bukkit.event.world.PortalCreateEvent;
import org.bukkit.event.world.StructureGrowEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.BlockAt;
import patchbukkit.events.Event;
import patchbukkit.events.ItemContainer;
import patchbukkit.events.NewBlock;

/** Events that plugins protect an area with. src/events/protection.rs is the other half. */
final class ProtectionEvents {

    private ProtectionEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case BLOCK_FADE -> fade(event.getBlockFade());
            case BLOCK_GROW -> grow(event.getBlockGrow());
            case ENTITY_CHANGE_BLOCK -> changeBlock(event.getEntityChangeBlock());
            case ENTITY_INTERACT -> new Fired(new EntityInteractEvent(
                entity(event.getEntityInteract().getEntity()), block(event.getEntityInteract().getBlock())));
            case INVENTORY_MOVE_ITEM -> moveItem(event.getInventoryMoveItem());
            case INVENTORY_PICKUP_ITEM -> new Fired(new InventoryPickupItemEvent(
                inventory(event.getInventoryPickupItem().getContainer()),
                (Item) entity(event.getInventoryPickupItem().getItem())));
            case MOISTURE_CHANGE -> new Fired(new MoistureChangeEvent(
                block(event.getMoistureChange().getChanged().getBlock()),
                state(event.getMoistureChange().getChanged())));
            case PORTAL_CREATE -> portal(event.getPortalCreate());
            case SPONGE_ABSORB -> sponge(event.getSpongeAbsorb());
            case STRUCTURE_GROW -> structure(event.getStructureGrow());
            default -> null;
        };
    }

    private static BlockState state(NewBlock changed) {
        return BlockEvents.state(block(changed.getBlock()), changed.getState());
    }

    private static List<BlockState> states(List<NewBlock> blocks) {
        List<BlockState> states = new ArrayList<>();
        for (NewBlock changed : blocks) states.add(state(changed));
        return states;
    }

    private static Fired fade(patchbukkit.events.BlockFadeEvent data) {
        BlockState faded = state(data.getFaded());
        return new Fired(new BlockFadeEvent(block(data.getFaded().getBlock()), faded),
            answer -> answer.setBlockFade(data.toBuilder().setFaded(data.getFaded().toBuilder().setState(id(faded)))));
    }

    private static Fired grow(patchbukkit.events.BlockGrowEvent data) {
        BlockState grown = state(data.getGrown());
        return new Fired(new BlockGrowEvent(block(data.getGrown().getBlock()), grown),
            answer -> answer.setBlockGrow(data.toBuilder().setGrown(data.getGrown().toBuilder().setState(id(grown)))));
    }

    private static Fired changeBlock(patchbukkit.events.EntityChangeBlockEvent data) {
        Entity entity = entity(data.getEntity());
        Block block = block(data.getChanged().getBlock());
        BlockData changed = state(data.getChanged()).getBlockData();
        // The only thing that these do to a door is to break it.
        boolean door = Tag.DOORS.isTagged(block.getType()) && (entity instanceof Zombie || entity instanceof Vindicator);
        return new Fired(door
            ? new EntityBreakDoorEvent((LivingEntity) entity, block, changed)
            : new EntityChangeBlockEvent(entity, block, changed));
    }

    private static Fired moveItem(patchbukkit.events.InventoryMoveItemEvent data) {
        InventoryMoveItemEvent event = new InventoryMoveItemEvent(
            inventory(data.getSource()), BlockEvents.item(data.getItem()), inventory(data.getDestination()), data.getSourceInitiates());
        return new Fired(event, answer -> answer.setInventoryMoveItem(
            data.toBuilder().setItem(Convert.item(CraftItemStack.asNMSCopy(event.getItem())))));
    }

    private static Inventory inventory(ItemContainer container) {
        if (container.hasEntity()) return ((InventoryHolder) entity(container.getEntity())).getInventory();
        Block block = block(container.getBlock());
        if (block.getState(false) instanceof InventoryHolder holder) return holder.getInventory();
        // A composter holds items without a block entity.
        ServerLevel level = ((CraftWorld) block.getWorld()).getHandle();
        BlockPos position = ((CraftBlock) block).getPosition();
        var state = level.getBlockState(position);
        if (state.getBlock() instanceof WorldlyContainerHolder holder) {
            return new CraftBlockInventoryHolder(level, position, holder.getContainer(state, level, position)).getInventory();
        }
        throw new IllegalArgumentException(block + " holds no items");
    }

    private static Fired sponge(patchbukkit.events.SpongeAbsorbEvent data) {
        List<BlockState> dried = new ArrayList<>();
        for (BlockAt water : data.getWaterList()) {
            BlockState state = block(water).getState();
            if (state.getBlockData() instanceof Waterlogged waterlogged) {
                waterlogged.setWaterlogged(false);
                state.setBlockData(waterlogged);
            } else {
                state.setType(Material.AIR);
            }
            dried.add(state);
        }
        List<BlockState> shown = List.copyOf(dried);
        return new Fired(new SpongeAbsorbEvent(block(data.getBlock()), dried), answer -> {
            patchbukkit.events.SpongeAbsorbEvent.Builder left = data.toBuilder().clearWater();
            for (int index = 0; index < shown.size(); index++) {
                if (dried.contains(shown.get(index))) left.addWater(data.getWater(index));
            }
            answer.setSpongeAbsorb(left);
        });
    }

    private static Fired portal(patchbukkit.events.PortalCreateEvent data) {
        return new Fired(new PortalCreateEvent(
            states(data.getBlocksList()),
            Convert.world(data.getWorldUuid()),
            data.hasEntity() ? entity(data.getEntity()) : null,
            PortalCreateEvent.CreateReason.valueOf(data.getReason())));
    }

    private static Fired structure(patchbukkit.events.StructureGrowEvent data) {
        TreeType species = CraftTreeType.fromFeature(
            ResourceKey.create(Registries.FEATURE, Identifier.parse(data.getFeature())));
        List<BlockState> grown = states(data.getBlocksList());
        List<BlockState> shown = List.copyOf(grown);
        StructureGrowEvent event = new StructureGrowEvent(
            block(data.getBlock()).getLocation(),
            species,
            data.getBoneMeal(),
            data.hasPlayerUuid() ? Convert.player(data.getPlayerUuid()) : null,
            grown);
        return new Fired(event, answer -> {
            patchbukkit.events.StructureGrowEvent.Builder left = data.toBuilder().clearBlocks();
            for (int index = 0; index < shown.size(); index++) {
                BlockState state = shown.get(index);
                if (grown.contains(state)) left.addBlocks(data.getBlocks(index).toBuilder().setState(id(state)));
            }
            answer.setStructureGrow(left);
        });
    }
}
