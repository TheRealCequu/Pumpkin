package org.patchbukkit.events;

import static org.patchbukkit.events.BlockEvents.block;
import static org.patchbukkit.events.BlockEvents.entity;
import static org.patchbukkit.events.BlockEvents.face;
import static org.patchbukkit.events.BlockEvents.hand;
import static org.patchbukkit.events.BlockEvents.item;

import io.papermc.paper.event.player.PlayerItemFrameChangeEvent;
import io.papermc.paper.event.player.PlayerItemFrameChangeEvent.ItemFrameChangeAction;
import java.util.ArrayList;
import java.util.List;
import org.bukkit.craftbukkit.CraftEquipmentSlot;
import org.bukkit.craftbukkit.damage.CraftDamageSource;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.damage.DamageSource;
import org.bukkit.entity.ArmorStand;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Fish;
import org.bukkit.entity.Hanging;
import org.bukkit.entity.ItemFrame;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.entity.Vehicle;
import org.bukkit.event.entity.EntityPlaceEvent;
import org.bukkit.event.entity.EntityUnleashEvent;
import org.bukkit.event.entity.EntityUnleashEvent.UnleashReason;
import org.bukkit.event.entity.PlayerLeashEntityEvent;
import org.bukkit.event.hanging.HangingBreakByEntityEvent;
import org.bukkit.event.hanging.HangingBreakEvent;
import org.bukkit.event.hanging.HangingBreakEvent.RemoveCause;
import org.bukkit.event.hanging.HangingPlaceEvent;
import org.bukkit.event.player.PlayerArmorStandManipulateEvent;
import org.bukkit.event.player.PlayerBucketEntityEvent;
import org.bukkit.event.player.PlayerBucketFishEvent;
import org.bukkit.event.player.PlayerShearEntityEvent;
import org.bukkit.event.player.PlayerUnleashEntityEvent;
import org.bukkit.event.vehicle.VehicleCreateEvent;
import org.bukkit.event.vehicle.VehicleDamageEvent;
import org.bukkit.event.vehicle.VehicleDestroyEvent;
import org.bukkit.event.vehicle.VehicleEnterEvent;
import org.bukkit.event.vehicle.VehicleExitEvent;
import org.bukkit.inventory.ItemStack;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.Event;

/** Events of what players do with entities. src/events/interaction.rs is the other half. */
final class InteractionEvents {

    private InteractionEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case ENTITY_PLACE -> place(event.getEntityPlace());
            case ENTITY_UNLEASH -> unleash(event.getEntityUnleash());
            case HANGING_BREAK -> hangingBreak(event.getHangingBreak());
            case HANGING_PLACE -> hangingPlace(event.getHangingPlace());
            case PLAYER_ARMOR_STAND_MANIPULATE -> armorStand(event.getPlayerArmorStandManipulate());
            case PLAYER_BUCKET_ENTITY -> bucket(event.getPlayerBucketEntity());
            case PLAYER_ITEM_FRAME_CHANGE -> itemFrame(event.getPlayerItemFrameChange());
            case PLAYER_LEASH_ENTITY -> new Fired(new PlayerLeashEntityEvent(
                entity(event.getPlayerLeashEntity().getEntity()),
                entity(event.getPlayerLeashEntity().getHolder()),
                Convert.player(event.getPlayerLeashEntity().getPlayerUuid()),
                hand(event.getPlayerLeashEntity().getOffHand())));
            case PLAYER_SHEAR_ENTITY -> shear(event.getPlayerShearEntity());
            case PLAYER_UNLEASH_ENTITY -> playerUnleash(event.getPlayerUnleashEntity());
            case VEHICLE_CREATE -> entity(event.getVehicleCreate().getVehicle()) instanceof Vehicle vehicle
                ? new Fired(new VehicleCreateEvent(vehicle)) : Fired.NOTHING;
            case VEHICLE_DAMAGE -> vehicleDamage(event.getVehicleDamage());
            case VEHICLE_DESTROY -> vehicleDestroy(event.getVehicleDestroy());
            // Not everything that carries somebody is a vehicle, a chicken with a zombie isn't.
            case VEHICLE_ENTER -> entity(event.getVehicleEnter().getVehicle()) instanceof Vehicle vehicle
                ? new Fired(new VehicleEnterEvent(vehicle, entity(event.getVehicleEnter().getEntered()))) : Fired.NOTHING;
            case VEHICLE_EXIT -> entity(event.getVehicleExit().getVehicle()) instanceof Vehicle vehicle
                ? new Fired(new VehicleExitEvent(vehicle, (LivingEntity) entity(event.getVehicleExit().getExited())))
                : Fired.NOTHING;
            default -> null;
        };
    }

    private static DamageSource source(Entity victim, patchbukkit.events.DamageSource source) {
        return new CraftDamageSource(EntityEvents.source(((CraftEntity) victim).getHandle(), source));
    }

    private static Entity attacker(patchbukkit.events.DamageSource source) {
        return source.hasDirectEntity() ? entity(source.getDirectEntity()) : null;
    }

    private static Fired hangingBreak(patchbukkit.events.HangingBreakEvent data) {
        Hanging hanging = (Hanging) entity(data.getEntity());
        RemoveCause cause = RemoveCause.valueOf(data.getCause());
        Entity remover = data.hasSource() ? attacker(data.getSource()) : null;
        return new Fired(remover == null
            ? new HangingBreakEvent(hanging, cause)
            : new HangingBreakByEntityEvent(hanging, remover, source(hanging, data.getSource()), cause));
    }

    private static Fired hangingPlace(patchbukkit.events.HangingPlaceEvent data) {
        return new Fired(new HangingPlaceEvent(
            (Hanging) entity(data.getEntity()),
            data.hasPlayerUuid() ? Convert.player(data.getPlayerUuid()) : null,
            block(data.getBlock()),
            data.hasFace() ? face(data.getFace()) : org.bukkit.block.BlockFace.SELF,
            hand(data.getOffHand()),
            data.hasItem() ? item(data.getItem()) : null));
    }

    private static Fired place(patchbukkit.events.EntityPlaceEvent data) {
        return new Fired(new EntityPlaceEvent(
            entity(data.getEntity()),
            data.hasPlayerUuid() ? Convert.player(data.getPlayerUuid()) : null,
            block(data.getBlock()),
            face(data.getFace()),
            hand(data.getOffHand())));
    }

    private static Fired armorStand(patchbukkit.events.PlayerArmorStandManipulateEvent data) {
        return new Fired(new PlayerArmorStandManipulateEvent(
            Convert.player(data.getPlayerUuid()),
            (ArmorStand) entity(data.getArmorStand()),
            item(data.getPlayerItem()),
            item(data.getArmorStandItem()),
            CraftEquipmentSlot.getSlot(net.minecraft.world.entity.EquipmentSlot.byName(data.getSlot())),
            hand(data.getOffHand())));
    }

    private static Fired itemFrame(patchbukkit.events.PlayerItemFrameChangeEvent data) {
        PlayerItemFrameChangeEvent event = new PlayerItemFrameChangeEvent(
            Convert.player(data.getPlayerUuid()),
            (ItemFrame) entity(data.getFrame()),
            item(data.getItem()),
            ItemFrameChangeAction.valueOf(data.getAction()));
        return new Fired(event, answer -> answer.setPlayerItemFrameChange(data.toBuilder().setItem(message(event.getItemStack()))));
    }

    private static patchbukkit.itemstack.ItemStack message(ItemStack item) {
        return Convert.item(CraftItemStack.asNMSCopy(item));
    }

    private static Fired unleash(patchbukkit.events.EntityUnleashEvent data) {
        EntityUnleashEvent event = new EntityUnleashEvent(
            entity(data.getEntity()), UnleashReason.valueOf(data.getReason()), data.getDropLeash());
        return new Fired(event, answer -> answer.setEntityUnleash(data.toBuilder().setDropLeash(event.isDropLeash())));
    }

    private static Fired playerUnleash(patchbukkit.events.PlayerUnleashEntityEvent data) {
        PlayerUnleashEntityEvent event = new PlayerUnleashEntityEvent(
            entity(data.getEntity()), Convert.player(data.getPlayerUuid()), hand(data.getOffHand()), data.getDropLeash());
        return new Fired(event, answer -> answer.setPlayerUnleashEntity(data.toBuilder().setDropLeash(event.isDropLeash())));
    }

    private static Fired shear(patchbukkit.events.PlayerShearEntityEvent data) {
        List<ItemStack> drops = new ArrayList<>();
        data.getDropsList().forEach(drop -> drops.add(item(drop)));
        PlayerShearEntityEvent event = new PlayerShearEntityEvent(
            Convert.player(data.getPlayerUuid()), entity(data.getEntity()), item(data.getItem()), hand(data.getOffHand()), drops);
        return new Fired(event, answer -> {
            patchbukkit.events.PlayerShearEntityEvent.Builder left = data.toBuilder().clearDrops();
            event.getDrops().forEach(drop -> left.addDrops(message(drop)));
            answer.setPlayerShearEntity(left);
        });
    }

    private static Fired bucket(patchbukkit.events.PlayerBucketEntityEvent data) {
        Player player = Convert.player(data.getPlayerUuid());
        Entity caught = entity(data.getEntity());
        ItemStack before = item(data.getOriginalBucket());
        ItemStack after = item(data.getEntityBucket());
        PlayerBucketEntityEvent event = caught instanceof Fish fish
            ? new PlayerBucketFishEvent(player, fish, before, after, hand(data.getOffHand()))
            : new PlayerBucketEntityEvent(player, caught, before, after, hand(data.getOffHand()));
        return new Fired(event, answer -> answer.setPlayerBucketEntity(
            data.toBuilder().setEntityBucket(message(event.getEntityBucket()))));
    }

    private static Fired vehicleDamage(patchbukkit.events.VehicleDamageEvent data) {
        Vehicle vehicle = (Vehicle) entity(data.getVehicle());
        VehicleDamageEvent event = new VehicleDamageEvent(
            vehicle, source(vehicle, data.getSource()), attacker(data.getSource()), data.getDamage());
        return new Fired(event, answer -> answer.setVehicleDamage(data.toBuilder().setDamage((float) event.getDamage())));
    }

    private static Fired vehicleDestroy(patchbukkit.events.VehicleDestroyEvent data) {
        Vehicle vehicle = (Vehicle) entity(data.getVehicle());
        return new Fired(new VehicleDestroyEvent(vehicle, source(vehicle, data.getSource()), attacker(data.getSource())));
    }
}
