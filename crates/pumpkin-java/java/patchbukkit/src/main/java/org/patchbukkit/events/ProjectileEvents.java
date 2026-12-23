package org.patchbukkit.events;

import static org.patchbukkit.events.BlockEvents.block;
import static org.patchbukkit.events.BlockEvents.entity;
import static org.patchbukkit.events.BlockEvents.face;
import static org.patchbukkit.events.BlockEvents.hand;
import static org.patchbukkit.events.BlockEvents.item;

import com.destroystokyo.paper.event.entity.EntityZapEvent;
import io.papermc.paper.event.entity.EntityKnockbackEvent.Cause;
import io.papermc.paper.event.entity.EntityPushedByEntityAttackEvent;
import java.util.List;
import org.bukkit.Location;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LightningStrike;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Pig;
import org.bukkit.entity.PigZombie;
import org.bukkit.entity.Projectile;
import org.bukkit.entity.ThrownExpBottle;
import org.bukkit.entity.Vehicle;
import org.bukkit.event.entity.EntityKnockbackByEntityEvent;
import org.bukkit.event.entity.EntityKnockbackEvent;
import org.bukkit.event.entity.EntityKnockbackEvent.KnockbackCause;
import org.bukkit.event.entity.EntityShootBowEvent;
import org.bukkit.event.entity.EntityTransformEvent;
import org.bukkit.event.entity.EntityTransformEvent.TransformReason;
import org.bukkit.event.entity.ExpBottleEvent;
import org.bukkit.event.entity.ExplosionPrimeEvent;
import org.bukkit.event.entity.PigZapEvent;
import org.bukkit.event.entity.ProjectileHitEvent;
import org.bukkit.event.vehicle.VehicleMoveEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;
import org.patchbukkit.bridge.Convert;
import patchbukkit.common.Vec3;
import patchbukkit.events.Event;

/** Events of shots, pushes and transformations. src/events/projectile.rs is the other half. */
final class ProjectileEvents {

    private ProjectileEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case PROJECTILE_HIT -> hit(event.getProjectileHit());
            case EXP_BOTTLE -> bottle(event.getExpBottle());
            case EXPLOSION_PRIME -> prime(event.getExplosionPrime());
            case VEHICLE_MOVE -> new Fired(new VehicleMoveEvent(
                (Vehicle) entity(event.getVehicleMove().getVehicle()),
                location(event.getVehicleMove().getFrom()),
                location(event.getVehicleMove().getTo())));
            case ENTITY_SHOOT_BOW -> shoot(event.getEntityShootBow());
            case ENTITY_TRANSFORM -> transform(event.getEntityTransform());
            case ENTITY_ZAP -> new Fired(new EntityZapEvent(
                entity(event.getEntityZap().getEntity()),
                (LightningStrike) entity(event.getEntityZap().getLightning()),
                entity(event.getEntityZap().getInto())));
            case PIG_ZAP -> new Fired(new PigZapEvent(
                (Pig) entity(event.getPigZap().getPig()),
                (LightningStrike) entity(event.getPigZap().getLightning()),
                (PigZombie) entity(event.getPigZap().getInto())));
            case ENTITY_KNOCKBACK -> knockback(event.getEntityKnockback());
            case ENTITY_KNOCKBACK_BY_ENTITY -> pushed(event.getEntityKnockbackByEntity());
            default -> null;
        };
    }

    private static Fired hit(patchbukkit.events.ProjectileHitEvent data) {
        return new Fired(new ProjectileHitEvent(
            (Projectile) entity(data.getProjectile()),
            data.hasHitEntity() ? entity(data.getHitEntity()) : null,
            data.hasHitBlock() ? block(data.getHitBlock()) : null,
            data.hasHitBlock() ? face(data.getFace()) : null));
    }

    private static Fired bottle(patchbukkit.events.ExpBottleEvent data) {
        ExpBottleEvent event = new ExpBottleEvent(
            (ThrownExpBottle) entity(data.getBottle()),
            data.hasHitEntity() ? entity(data.getHitEntity()) : null,
            data.hasHitBlock() ? block(data.getHitBlock()) : null,
            data.hasHitBlock() ? face(data.getFace()) : null,
            data.getExperience());
        event.setShowEffect(data.getShowEffect());
        return new Fired(event, answer -> answer.setExpBottle(
            data.toBuilder().setExperience(event.getExperience()).setShowEffect(event.getShowEffect())));
    }

    private static Fired prime(patchbukkit.events.ExplosionPrimeEvent data) {
        ExplosionPrimeEvent event = new ExplosionPrimeEvent(entity(data.getEntity()), data.getRadius(), data.getFire());
        return new Fired(event, answer -> answer.setExplosionPrime(
            data.toBuilder().setRadius(event.getRadius()).setFire(event.getFire())));
    }

    private static Location location(patchbukkit.common.Location location) {
        return new Location(
            Convert.world(location.getWorld().getUuid()),
            location.getPosition().getX(), location.getPosition().getY(), location.getPosition().getZ(),
            location.getYaw(), location.getPitch());
    }

    private static Fired shoot(patchbukkit.events.EntityShootBowEvent data) {
        ItemStack weapon = item(data.getWeapon());
        return new Fired(new EntityShootBowEvent(
            (LivingEntity) entity(data.getShooter()),
            weapon.isEmpty() ? null : weapon,
            item(data.getAmmunition()),
            entity(data.getProjectile()),
            hand(data.getOffHand()),
            data.getForce(),
            true));
    }

    private static Fired transform(patchbukkit.events.EntityTransformEvent data) {
        List<Entity> into = data.getIntoList().stream().map(BlockEvents::entity).toList();
        return new Fired(new EntityTransformEvent(entity(data.getEntity()), into, TransformReason.valueOf(data.getReason())));
    }

    private static Fired knockback(patchbukkit.events.EntityKnockbackEvent data) {
        LivingEntity entity = (LivingEntity) entity(data.getEntity());
        KnockbackCause cause = KnockbackCause.valueOf(data.getCause());
        Vector raw = vector(data.getKnockback());
        Vector before = entity.getVelocity();
        Vector after = before.clone().add(raw);
        EntityKnockbackEvent event = data.hasBy()
            ? new EntityKnockbackByEntityEvent(entity, entity(data.getBy()), cause, data.getForce(), raw, after)
            : new EntityKnockbackEvent(entity, cause, data.getForce(), raw, after);
        return new Fired(event, answer -> answer.setEntityKnockback(
            data.toBuilder().setKnockback(message(event.getFinalKnockback().subtract(before)))));
    }

    private static Fired pushed(patchbukkit.events.EntityKnockbackByEntityEvent data) {
        Entity entity = entity(data.getEntity());
        Entity by = entity(data.getBy());
        Cause cause = Cause.valueOf(data.getCause());
        Vector knockback = vector(data.getKnockback());
        EntityPushedByEntityAttackEvent event = cause != Cause.PUSH && entity instanceof LivingEntity living
            ? new com.destroystokyo.paper.event.entity.EntityKnockbackByEntityEvent(
                living, by, cause, (float) data.getForce(), knockback)
            : new EntityPushedByEntityAttackEvent(entity, cause, by, knockback);
        return new Fired(event, answer -> answer.setEntityKnockbackByEntity(
            data.toBuilder().setKnockback(message(event.getKnockback()))));
    }

    private static Vector vector(Vec3 vector) {
        return new Vector(vector.getX(), vector.getY(), vector.getZ());
    }

    private static Vec3 message(Vector vector) {
        return Vec3.newBuilder().setX(vector.getX()).setY(vector.getY()).setZ(vector.getZ()).build();
    }
}
