package phynix.probe;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.UUID;
import net.kyori.adventure.text.Component;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.World;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.damage.DamageSource;
import org.bukkit.entity.ArmorStand;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Item;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Mob;
import org.bukkit.entity.Player;
import org.bukkit.entity.Sheep;
import org.bukkit.entity.TextDisplay;
import org.bukkit.entity.Villager;
import org.bukkit.entity.Zombie;
import org.bukkit.event.entity.EntityCombustEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityDeathEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.event.entity.EntityRegainHealthEvent;
import org.bukkit.event.entity.EntityTargetEvent;
import org.bukkit.event.entity.EntityUnleashEvent;
import org.bukkit.event.entity.LingeringPotionSplashEvent;
import org.bukkit.event.entity.PotionSplashEvent;
import org.bukkit.event.vehicle.VehicleDamageEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.util.Vector;

/** Entities that are not players. */
record EntityProbe(Probe probe) {
    /** They are random, change all the time or name an object of the server. */
    private static final Set<String> NOT_COMPARED = Set.of(
        "getClass", "getHandle", "getHandleRaw", "getScheduler", "getServer", "getUniqueId", "getEntityId", "getTicksLived",
        "getTrackedBy", "getTrackedPlayers", "getScoreboardEntryName", "getAsString", "getPathfinder", "getSoundPitch",
        "getNoActionTicks", "getOrigin", "getEntitySpawnReason", "getCombatTracker", "getLootTable", "getSeed", "hashCode",
        "getPersistentDataContainer", "getEffectivePermissions", "getAttackCooldown", "getChunk", "getLocation", "getX",
        "getY", "getZ", "getYaw", "getPitch", "getBodyYaw", "getEyeLocation", "getBoundingBox", "getFacing", "getVelocity",
        "getAdditionalAlliedRules", "isTicking", "getPortalCooldown", "getInventory", "getPickItemStack", "getOwnerUniqueId",
        "getPossibleExperienceReward", "getEggLayTime", "getAmbientSound", "getDeathSoundPitch", "isInDaylight", "getRecipes", "getRecipeCount"
    );

    private static final AttributeModifier BONUS = new AttributeModifier(
        new NamespacedKey("probe", "bonus"), 4, AttributeModifier.Operation.ADD_NUMBER);

    void register(Map<String, Action> actions) {
        actions.put("spawn", call -> {
            EntityType type = Registry.ENTITY_TYPE.get(NamespacedKey.minecraft(call.word(4)));
            Entity entity = call.world(0).spawnEntity(call.location(0), type);
            entity.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, 7);
            entity.setPersistent(true);
            return Map.of("type", entity, "valid", entity.isValid(), "at", entity.getLocation());
        });
        // Those that carry the mark of "spawn", so the persistent data is tested with them.
        actions.put("entities", call -> {
            Map<String, Integer> found = new TreeMap<>();
            for (Entity entity : call.world(0).getEntities()) {
                if (entity.getPersistentDataContainer().has(Journal.MARK)) {
                    found.merge(entity.getType().getKey().toString(), 1, Integer::sum);
                }
            }
            return found;
        });
        // TAG: everything the entity says of itself
        actions.put("entity-values", call -> values(tagged(call.word(0))));
        actions.put("entity-find", call -> find(tagged(call.word(0))));
        actions.put("entity-change", call -> {
            change((Mob) tagged(call.word(0)));
            return "done";
        });
        actions.put("entity-changed", call -> changed((Mob) tagged(call.word(0))));
        actions.put("entity-ride", call -> ride(tagged(call.word(0)), tagged(call.word(1))));
        actions.put("entity-teleport", call -> {
            Entity entity = tagged(call.word(0));
            Location to = call.location(1);
            boolean done = entity.teleport(to);
            return Map.of("done", done, "there", entity.getLocation().distance(to) < 0.01, "valid", entity.isValid());
        });
        // TAG AMOUNT TYPE [DAMAGER [CAUSING]]
        actions.put("entity-damage", call -> {
            LivingEntity entity = (LivingEntity) tagged(call.word(0));
            var type = io.papermc.paper.registry.RegistryAccess.registryAccess()
                .getRegistry(io.papermc.paper.registry.RegistryKey.DAMAGE_TYPE).getOrThrow(NamespacedKey.minecraft(call.word(2)));
            DamageSource.Builder source = DamageSource.builder(type);
            if (call.has(3)) {
                source.withDirectEntity(tagged(call.word(3))).withCausingEntity(tagged(call.word(call.has(4) ? 4 : 3)));
            }
            double before = entity.getHealth();
            entity.setNoDamageTicks(0);
            entity.damage(Double.parseDouble(call.word(1)), source.build());
            EntityDamageEvent cause = entity.getLastDamageCause();
            return Map.of(
                "lost", rounded(before - entity.getHealth()), "dead", entity.isDead(),
                "cause", cause == null ? "none" : cause.getCause().name(), "ticks", entity.getNoDamageTicks());
        });
        actions.put("entity-kill", call -> {
            LivingEntity entity = (LivingEntity) tagged(call.word(0));
            entity.setHealth(0);
            return Map.of("dead", entity.isDead(), "health", entity.getHealth());
        });
        actions.put("entity-remove", call -> {
            Entity entity = tagged(call.word(0));
            entity.remove();
            return Map.of(
                "valid", entity.isValid(), "dead", entity.isDead(), "found", Bukkit.getEntity(entity.getUniqueId()) != null);
        });
        // TAG X Y Z: many kinds in the ways that plugins use
        actions.put("entity-spawn", call -> spawn(call.word(0), call.location(1)));
        actions.put("entity-spawned", call -> spawned(call.word(0), call.location(1)));
        actions.put("entity-shoot", call -> {
            Player player = call.player(0);
            return shoot(player);
        });
        actions.put("entity-teleport-async", call -> {
            Entity entity = tagged(call.word(0));
            boolean[] back = new boolean[1];
            var done = entity.teleportAsync(call.location(1));
            done.thenAccept(good -> entity.addScoreboardTag(
                "teleported" + good + Bukkit.isPrimaryThread() + back[0] + (entity.getLocation().distance(call.location(1)) < 0.01)));
            back[0] = true;
            return "done";
        });
        actions.put("mark-player", call -> {
            var data = call.player(0).getPersistentDataContainer();
            if (call.has(1)) data.set(Journal.MARK, PersistentDataType.INTEGER, call.number(1));
            return String.valueOf(data.get(Journal.MARK, PersistentDataType.INTEGER));
        });
        // In the events of spawning
        actions.put("name-spawned", call -> {
            LivingEntity entity = ((org.bukkit.event.entity.CreatureSpawnEvent) call.event()).getEntity();
            entity.customName(Component.text("Named"));
            entity.getEquipment().setHelmet(new ItemStack(Material.GOLDEN_HELMET));
            return Map.of("name", String.valueOf(entity.getCustomName()), "helmet", entity.getEquipment().getHelmet());
        });
        // Halves the health, the time or the damage of the event.
        actions.put("event-half", call -> switch (call.event()) {
            case EntityRegainHealthEvent it -> {
                it.setAmount(it.getAmount() / 2);
                yield it.getAmount();
            }
            case EntityCombustEvent it -> {
                it.setDuration(it.getDuration() / 2);
                yield it.getDuration();
            }
            case VehicleDamageEvent it -> {
                it.setDamage(it.getDamage() / 2);
                yield it.getDamage();
            }
            default -> throw new IllegalArgumentException(call.event().getEventName());
        });
        actions.put("entity-target", call -> ((Mob) tagged(call.word(0))).getTarget());
        // TAG: another target
        actions.put("event-target", call -> {
            EntityTargetEvent event = (EntityTargetEvent) call.event();
            if (event.getTarget() != null) event.setTarget(tagged(call.word(0)));
            return "done";
        });
        actions.put("event-split", call -> {
            ((org.bukkit.event.entity.SlimeSplitEvent) call.event()).setCount(call.number(0));
            return "done";
        });
        // Only the block below the explosion breaks.
        actions.put("event-spare-below", call -> {
            EntityExplodeEvent event = (EntityExplodeEvent) call.event();
            var below = event.getLocation().getBlock().getRelative(org.bukkit.block.BlockFace.DOWN);
            boolean hit = event.blockList().contains(below);
            event.blockList().removeIf(block -> !block.equals(below));
            event.setYield(0);
            return hit;
        });
        actions.put("event-no-splash", call -> {
            PotionSplashEvent event = (PotionSplashEvent) call.event();
            for (LivingEntity entity : event.getAffectedEntities()) event.setIntensity(entity, 0);
            return event.getAffectedEntities().size();
        });
        actions.put("event-cloud", call -> {
            var cloud = ((LingeringPotionSplashEvent) call.event()).getAreaEffectCloud();
            cloud.setRadius(1.5F);
            cloud.addScoreboardTag(call.word(0));
            return rounded(cloud.getRadius());
        });
        actions.put("event-keep-lead", call -> {
            ((EntityUnleashEvent) call.event()).setDropLeash(false);
            return call.event().getClass().getSimpleName();
        });
        // In the events of damage and death
        actions.put("damage-set", call -> {
            EntityDamageEvent event = (EntityDamageEvent) call.event();
            event.setDamage(Double.parseDouble(call.word(0)));
            return rounded(event.getFinalDamage());
        });
        actions.put("damage-parts", call -> {
            EntityDamageEvent event = (EntityDamageEvent) call.event();
            Map<String, Object> parts = new TreeMap<>();
            for (var part : EntityDamageEvent.DamageModifier.values()) {
                if (event.isApplicable(part)) parts.put(part.name(), rounded(event.getDamage(part)));
            }
            return Map.of("type", event.getClass().getSimpleName(), "cause", event.getCause().name(), "parts", parts);
        });
        actions.put("death-drop", call -> {
            EntityDeathEvent event = (EntityDeathEvent) call.event();
            event.getDrops().clear();
            event.getDrops().add(new ItemStack(Material.matchMaterial(call.word(0)), call.number(1)));
            event.setDroppedExp(call.number(2));
            return "done";
        });
        // It lives on with the name that it only got here.
        actions.put("death-save", call -> {
            EntityDeathEvent event = (EntityDeathEvent) call.event();
            event.getEntity().customName(Component.text("Saved"));
            event.setReviveHealth(7);
            event.setCancelled(true);
            return event.getDrops().stream().map(drop -> drop.getType().name()).sorted().toList();
        });
        // TAG X Y Z: what plugins do with entities that is easy to get wrong
        actions.put("entity-care", call -> care(call.word(0), call.location(1)));
        actions.put("entity-gone", call -> gone(tagged(call.word(0))));
        actions.put("entity-attack", call -> {
            LivingEntity victim = (LivingEntity) tagged(call.word(1));
            double before = victim.getHealth();
            ((LivingEntity) tagged(call.word(0))).attack(victim);
            var cause = victim.getLastDamageCause();
            return Map.of("lost", rounded(before - victim.getHealth()), "cause", cause == null ? "none" : cause.getCause().name());
        });
        // TAG X Y Z: settings that the server once dropped or cut
        actions.put("entity-settings", call -> settings(call.word(0), call.location(1)));
        actions.put("entity-settings-later", call -> settingsLater(call.word(0)));
        // AMOUNT: hurts it again from the event of the first damage.
        actions.put("damage-again", call -> {
            LivingEntity entity = (LivingEntity) ((EntityDamageEvent) call.event()).getEntity();
            if (entity.hasMetadata("again")) return "inner";
            entity.setMetadata("again", new org.bukkit.metadata.FixedMetadataValue(probe, true));
            entity.damage(Double.parseDouble(call.word(0)));
            entity.removeMetadata("again", probe);
            return "outer";
        });
        // Another thread reads the data while this one writes.
        actions.put("entity-data-race", call -> {
            Entity entity = tagged(call.word(0));
            var data = entity.getPersistentDataContainer();
            Thread other = new Thread(() -> {
                for (int i = 0; i < 200; i++) entity.getPersistentDataContainer().has(Journal.MARK);
            });
            other.start();
            for (int i = 0; i < 100; i++) data.set(new NamespacedKey("probe", "race" + i), PersistentDataType.INTEGER, i);
            other.join(200);
            return data.getKeys().size();
        });
        // Sets a value and reads it back many times, as plugins with many mobs do.
        actions.put("entity-speed", call -> {
            LivingEntity entity = (LivingEntity) tagged(call.word(0));
            int rounds = call.number(1);
            Map<String, Object> micros = new TreeMap<>();
            measure(micros, "getLocation", rounds, () -> entity.getLocation());
            measure(micros, "setFireTicks, getLocation", rounds, () -> {
                entity.setFireTicks(0);
                entity.getLocation();
            });
            measure(micros, "setFireTicks, getHealth", rounds, () -> {
                entity.setFireTicks(0);
                entity.getHealth();
            });
            measure(micros, "world.getEntities", rounds / 10, () -> entity.getWorld().getEntities());
            return micros;
        });
    }

    private static void measure(Map<String, Object> micros, String name, int rounds, Runnable work) {
        for (int i = 0; i < rounds; i++) work.run();
        long start = System.nanoTime();
        for (int i = 0; i < rounds; i++) work.run();
        micros.put(name, rounded((System.nanoTime() - start) / 1000.0 / rounds));
    }

    private static double rounded(double value) {
        return Math.round(value * 1000.0) / 1000.0;
    }

    private static Entity tagged(String tag) {
        if (Bukkit.getPlayerExact(tag) instanceof Player player) return player;
        return Bukkit.getWorlds().stream()
            .flatMap(world -> world.getEntities().stream())
            .filter(entity -> entity.getScoreboardTags().contains(tag))
            .findFirst()
            .orElseThrow(() -> new IllegalArgumentException("There is no entity " + tag));
    }

    private static Map<String, Object> values(Entity entity) {
        Map<String, Object> values = new TreeMap<>();
        for (Method method : entity.getClass().getMethods()) {
            String name = method.getName();
            if (method.getParameterCount() != 0 || Modifier.isStatic(method.getModifiers()) || method.isBridge()
                || !name.matches("(get|is|has|can|custom)[A-Z].*") || NOT_COMPARED.contains(name)
                || method.getReturnType().getName().startsWith("net.minecraft")) {
                continue;
            }
            try {
                Object value = method.invoke(entity);
                values.put(name, switch (value) {
                    case Double number -> rounded(number);
                    case Float number -> rounded(number);
                    case Set<?> set -> set.stream().map(String::valueOf).sorted().toList();
                    case null, default -> value;
                });
            } catch (InvocationTargetException error) {
                values.put(name, "threw " + error.getCause().getClass().getSimpleName());
            } catch (IllegalAccessException error) {
                // Not for plugins.
            }
        }
        return values;
    }

    private static Map<String, Object> find(Entity entity) {
        Map<String, Object> found = new LinkedHashMap<>();
        Location at = entity.getLocation();
        UUID id = entity.getUniqueId();
        found.put("Bukkit.getEntity", entity.equals(Bukkit.getEntity(id)));
        found.put("World.getEntity", entity.equals(at.getWorld().getEntity(id)));
        found.put("World.getEntities", at.getWorld().getEntities().contains(entity));
        found.put("World.getEntitiesByClass", at.getWorld().getEntitiesByClass(entity.getType().getEntityClass()).contains(entity));
        found.put("getNearbyEntities", at.getWorld().getNearbyEntities(at, 1, 1, 1).contains(entity));
        found.put("getNearbyEntities far", at.getWorld().getNearbyEntities(at.clone().add(20, 0, 0), 1, 1, 1).contains(entity));
        found.put("Entity.getNearbyEntities", entity.getNearbyEntities(2, 2, 2).contains(entity));
        found.put("Chunk.getEntities", List.of(at.getChunk().getEntities()).contains(entity));
        var ray = at.getWorld().rayTraceEntities(at.clone().add(0, 0.2, -3), new Vector(0, 0, 1), 6);
        found.put("rayTraceEntities", ray == null ? "nothing" : entity.equals(ray.getHitEntity()));
        found.put("same object", entity == Bukkit.getEntity(id));
        return found;
    }

    private static String attempt(java.util.concurrent.Callable<?> work) {
        try {
            return String.valueOf(work.call());
        } catch (Exception error) {
            return "threw " + error.getClass().getSimpleName();
        }
    }

    private static String attempt(Runnable work) {
        return attempt(() -> {
            work.run();
            return "done";
        });
    }

    private static Map<String, Object> gone(Entity entity) {
        LivingEntity living = (LivingEntity) entity;
        Map<String, Object> said = new LinkedHashMap<>();
        said.put("remove", attempt(entity::remove));
        said.put("remove again", attempt(entity::remove));
        said.put("setVelocity", attempt(() -> entity.setVelocity(new Vector(0, 1, 0))));
        said.put("setCustomName", attempt(() -> entity.customName(Component.text("Gone"))));
        said.put("teleport", attempt(() -> entity.teleport(entity.getLocation().add(1, 0, 0))));
        said.put("data", attempt(() ->
            entity.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, 1)));
        said.put("damage", attempt(() -> living.damage(1)));
        said.put("isDead", attempt(entity::isDead));
        said.put("isValid", attempt(entity::isValid));
        return said;
    }

    private static Object settings(String tag, Location at) {
        World world = at.getWorld();
        var stone = world.spawn(at, org.bukkit.entity.FallingBlock.class, block -> {
            block.setBlockData(Material.STONE.createBlockData());
            block.setGravity(false);
        });
        stone.addScoreboardTag(tag + "stone");
        var anvil = world.spawn(at.clone().add(1, 0, 0), org.bukkit.entity.BlockDisplay.class);
        anvil.setBlock(Material.ANVIL.createBlockData("[facing=east]"));
        anvil.addScoreboardTag(tag + "anvil");
        var tnt = world.spawn(at.clone().add(2, 0, 0), org.bukkit.entity.TNTPrimed.class);
        tnt.setBlockData(Material.GOLD_BLOCK.createBlockData());
        tnt.setFuseTicks(100000);
        tnt.addScoreboardTag(tag + "tnt");
        var cow = world.spawn(at.clone().add(0, 0, 2), org.bukkit.entity.Cow.class, it -> it.setAI(false));
        cow.addScoreboardTag(tag + "cow");
        cow.setFireTicks(100000);
        cow.setMaximumNoDamageTicks(60);
        cow.setFreezeTicks(1000);
        cow.addPotionEffect(new PotionEffect(PotionEffectType.FIRE_RESISTANCE, 100000, 0));
        var wolf = world.spawn(at.clone().add(2, 0, 2), org.bukkit.entity.Wolf.class, it -> it.setAI(false));
        wolf.addScoreboardTag(tag + "wolf");
        wolf.setTamed(true);
        wolf.setLeashHolder(cow);
        var rocket = world.spawn(at.clone().add(4, 0, 0), org.bukkit.entity.Firework.class);
        rocket.addScoreboardTag(tag + "rocket");
        var meta = rocket.getFireworkMeta();
        meta.addEffect(org.bukkit.FireworkEffect.builder().withColor(org.bukkit.Color.RED).build());
        meta.setPower(100);
        rocket.setFireworkMeta(meta);
        rocket.setTicksToDetonate(5000);
        var item = world.dropItem(at.clone().add(0, 0, 4), new ItemStack(Material.DIAMOND));
        item.addScoreboardTag(tag + "item");
        item.setOwner(new UUID(1, 2));
        return "done";
    }

    private static Map<String, Object> settingsLater(String tag) {
        Map<String, Object> found = new LinkedHashMap<>();
        found.put("falling block", ((org.bukkit.entity.FallingBlock) tagged(tag + "stone")).getBlockData().getAsString());
        found.put("block display", ((org.bukkit.entity.BlockDisplay) tagged(tag + "anvil")).getBlock().getAsString());
        var tnt = (org.bukkit.entity.TNTPrimed) tagged(tag + "tnt");
        found.put("tnt", List.of(tnt.getBlockData().getAsString(), tnt.getFuseTicks() > 90000));
        LivingEntity cow = (LivingEntity) tagged(tag + "cow");
        found.put("cow", List.of(cow.getFireTicks() > 90000, cow.getMaximumNoDamageTicks(), cow.getFreezeTicks() > 140));
        var wolf = (org.bukkit.entity.Wolf) tagged(tag + "wolf");
        found.put("wolf", List.of(wolf.isTamed(), wolf.getOwner() == null, wolf.isLeashed() && wolf.getLeashHolder().equals(cow)));
        wolf.setLeashHolder(null);
        found.put("free wolf", !wolf.isLeashed());
        var rocket = (org.bukkit.entity.Firework) tagged(tag + "rocket");
        found.put("rocket", List.of(rocket.getFireworkMeta().getEffects().size(), rocket.getTicksToDetonate() > 4000));
        rocket.detonate();
        found.put("item", String.valueOf(((Item) tagged(tag + "item")).getOwner()));
        return found;
    }

    private static Map<String, Object> care(String tag, Location at) {
        World world = at.getWorld();
        Map<String, Object> said = new LinkedHashMap<>();
        var kept = new org.bukkit.persistence.PersistentDataContainer[1];
        world.spawn(at, org.bukkit.entity.Cow.class, cow -> {
            cow.setAI(false);
            cow.addScoreboardTag(tag + "cow");
            kept[0] = cow.getPersistentDataContainer();
        });
        kept[0].set(Journal.MARK, PersistentDataType.INTEGER, 41);

        Item many = world.dropItem(at.clone().add(2, 0, 0), new ItemStack(Material.DIAMOND, 250), item -> {
            item.setPickupDelay(32767);
            item.setCanMobPickup(false);
            item.addScoreboardTag(tag + "many");
        });
        said.put("dropped", world.getNearbyEntities(many.getLocation(), 1, 1, 1, Item.class::isInstance).stream()
            .mapToInt(item -> ((Item) item).getItemStack().getAmount()).sum());

        Item one = world.dropItem(at.clone().add(-2, 0, 0), new ItemStack(Material.EMERALD, 30));
        one.setPickupDelay(32767);
        one.addScoreboardTag(tag + "one");
        ItemStack held = one.getItemStack();
        held.setAmount(20);
        one.setCustomNameVisible(false);
        one.getPickupDelay();
        held.setAmount(4);
        said.put("item", one.getItemStack().getAmount());

        var cart = world.spawn(at.clone().add(0, 0, 3), org.bukkit.entity.minecart.StorageMinecart.class);
        cart.addScoreboardTag(tag + "cart");
        cart.getInventory().addItem(new ItemStack(Material.EMERALD, 5));
        said.put("cart", cart.getInventory().contains(Material.EMERALD, 5));

        var donkey = world.spawn(at.clone().add(3, 0, 3), org.bukkit.entity.Donkey.class);
        donkey.addScoreboardTag(tag + "donkey");
        donkey.setAI(false);
        donkey.setCarryingChest(true);
        var bags = donkey.getInventory();
        bags.setItem(2, new ItemStack(Material.EMERALD, 6));
        donkey.setTamed(true);
        donkey.isTamed();
        bags.setItem(3, new ItemStack(Material.DIAMOND, 7));
        said.put("bags", bags.contains(Material.EMERALD, 6) && donkey.getInventory().contains(Material.DIAMOND, 7));

        List<Object> speeds = new ArrayList<>();
        for (Entity entity : List.of(cart, donkey, one)) {
            entity.customName(Component.text("Fast"));
            entity.setVelocity(new Vector(0, 0.25, 0));
            speeds.add(rounded(entity.getVelocity().getY()));
        }
        said.put("speeds", speeds);
        said.put("no value", attempt(() ->
            donkey.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, null)));
        donkey.customName(Component.text("Slow"));

        Zombie zombie = world.spawn(at.clone().add(0, 0, -3), Zombie.class);
        zombie.addScoreboardTag(tag + "zombie");
        zombie.setAware(false);
        zombie.setVisualFire(true);
        zombie.setSilent(true);
        zombie.getEquipment().setItemInMainHand(new ItemStack(Material.STICK, 9));
        zombie.getEquipment().getItemInMainHand().setAmount(2);
        said.put("hand", zombie.getEquipment().getItemInMainHand().getAmount());
        zombie.setTicksLived(5000);
        said.put("ticks", zombie.getTicksLived());
        said.put("high", attempt(() -> zombie.teleport(at.clone().add(0, 600, 0))));
        said.put("back", attempt(() -> zombie.teleport(at.clone().add(0, 0, -3))));
        zombie.playHurtAnimation(0);
        zombie.playEffect(org.bukkit.EntityEffect.HURT);
        return said;
    }

    private static void change(Mob mob) {
        mob.customName(Component.text("Probe"));
        mob.setCustomNameVisible(true);
        mob.setGlowing(true);
        mob.setSilent(true);
        mob.setGravity(false);
        mob.setInvulnerable(true);
        mob.setFireTicks(200);
        mob.setFreezeTicks(130);
        mob.setPortalCooldown(400);
        mob.setFallDistance(2.5F);
        mob.addScoreboardTag("second");
        mob.setPersistent(true);
        mob.setRemoveWhenFarAway(false);
        mob.setRemainingAir(100);
        mob.setRotation(90, 10);
        mob.setCanPickupItems(true);
        mob.setLeftHanded(true);
        mob.setAware(false);
        mob.setArrowsInBody(3);
        mob.setBeeStingersInBody(2);
        mob.getAttribute(Attribute.MAX_HEALTH).setBaseValue(30);
        mob.getAttribute(Attribute.MAX_HEALTH).addModifier(BONUS);
        mob.setHealth(33);
        mob.setAbsorptionAmount(0);
        mob.setNoDamageTicks(100);
        mob.setLastDamage(3);
        mob.addPotionEffect(new PotionEffect(PotionEffectType.SPEED, 6000, 1, false, false));
        mob.addPotionEffect(new PotionEffect(PotionEffectType.INVISIBILITY, 6000, 0));
        mob.removePotionEffect(PotionEffectType.INVISIBILITY);
        mob.getEquipment().setHelmet(new ItemStack(Material.IRON_HELMET));
        mob.getEquipment().setItemInMainHand(new ItemStack(Material.STONE_SWORD));
        mob.getEquipment().setHelmetDropChance(1);
        mob.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, 9);
        switch (mob) {
            case Sheep sheep -> {
                sheep.setColor(org.bukkit.DyeColor.LIME);
                sheep.setSheared(true);
                sheep.setBaby();
                sheep.setAgeLock(true);
            }
            case Zombie zombie -> {
                zombie.setBaby();
                zombie.setCanBreakDoors(true);
            }
            case Villager villager -> {
                villager.setProfession(Villager.Profession.LIBRARIAN);
                villager.setVillagerLevel(3);
                villager.setVillagerExperience(80);
            }
            default -> { }
        }
    }

    private static Map<String, Object> changed(Mob mob) {
        Map<String, Object> values = values(mob);
        values.put("mark", mob.getPersistentDataContainer().get(Journal.MARK, PersistentDataType.INTEGER));
        values.put("yaw", rounded(mob.getYaw()));
        values.put("pitch", rounded(mob.getPitch()));
        values.put("helmet", mob.getEquipment().getHelmet());
        values.put("hand", mob.getEquipment().getItemInMainHand());
        values.put("helmet chance", rounded(mob.getEquipment().getHelmetDropChance()));
        values.put("max health", mob.getAttribute(Attribute.MAX_HEALTH).getValue());
        // Phynix has no such timer, it lets the arrows fall out one by one.
        for (String timer : new String[] {
            "getArrowCooldown", "getBeeStingerCooldown", "getNextArrowRemoval", "getNextBeeStingerRemoval"}) {
            values.remove(timer);
        }
        List<String> effects = new ArrayList<>();
        // Their time runs.
        mob.getActivePotionEffects().stream().sorted(Comparator.comparing(effect -> effect.getType().getKey().toString()))
            .forEach(effect -> effects.add(effect.getType().getKey() + " " + effect.getAmplifier() + " " + effect.hasParticles()));
        values.put("getActivePotionEffects", effects);
        for (String runs : new String[] {"getFireTicks", "getFreezeTicks", "getNoDamageTicks", "getInvulnerableTime", "getRemainingAir"}) {
            values.computeIfPresent(runs, (key, ticks) -> ((Number) ticks).intValue() > 0);
        }
        return values;
    }

    private static Map<String, Object> ride(Entity vehicle, Entity passenger) {
        Map<String, Object> steps = new LinkedHashMap<>();
        steps.put("add", vehicle.addPassenger(passenger));
        steps.put("passengers", vehicle.getPassengers().equals(List.of(passenger)));
        steps.put("vehicle", vehicle.equals(passenger.getVehicle()));
        steps.put("inside", passenger.isInsideVehicle() && !vehicle.isEmpty());
        steps.put("leave", passenger.leaveVehicle());
        steps.put("left", !passenger.isInsideVehicle() && vehicle.isEmpty());
        steps.put("again", vehicle.addPassenger(passenger));
        steps.put("eject", vehicle.eject());
        steps.put("ejected", vehicle.getPassengers().isEmpty() && passenger.getVehicle() == null);
        return steps;
    }

    private static Map<String, Object> spawn(String tag, Location at) {
        World world = at.getWorld();
        Map<String, Object> steps = new LinkedHashMap<>();
        Zombie zombie = world.spawn(at, Zombie.class, it -> {
            it.addScoreboardTag(tag + "zombie");
            it.customName(Component.text("Guard"));
            it.setAI(false);
            it.setPersistent(true);
            it.setAdult();
            it.getEquipment().clear();
            it.getEquipment().setHelmet(new ItemStack(Material.IRON_HELMET));
            it.getAttribute(Attribute.MAX_HEALTH).setBaseValue(40);
            it.setHealth(35);
            it.addPotionEffect(new PotionEffect(PotionEffectType.SPEED, 6000, 1));
            it.getPersistentDataContainer().set(Journal.MARK, PersistentDataType.INTEGER, 5);
        });
        steps.put("zombie", Map.of(
            "valid", zombie.isValid(), "found", zombie == Bukkit.getEntity(zombie.getUniqueId()), "health", zombie.getHealth(),
            "reason", zombie.getEntitySpawnReason(), "world", zombie.isInWorld()));
        Item item = world.dropItem(at.clone().add(2, 0, 0), new ItemStack(Material.DIAMOND, 3), it -> it.setPickupDelay(32767));
        item.addScoreboardTag(tag + "item");
        item.setVelocity(new Vector());
        world.spawn(at.clone().add(3, 0, 0), ArmorStand.class, it -> {
            it.addScoreboardTag(tag + "stand");
            it.setMarker(true);
            it.setInvisible(true);
            it.setGravity(false);
        });
        world.spawn(at.clone().add(4, 0, 0), TextDisplay.class, it -> {
            it.addScoreboardTag(tag + "text");
            it.text(Component.text("hello"));
            it.setBillboard(org.bukkit.entity.Display.Billboard.CENTER);
        });
        world.spawn(at.clone().add(5, 0, 0), org.bukkit.entity.ExperienceOrb.class, it -> {
            it.addScoreboardTag(tag + "orb");
            it.setExperience(17);
        });
        world.spawn(at.clone().add(6, 0, 0), org.bukkit.entity.minecart.StorageMinecart.class, it -> {
            it.addScoreboardTag(tag + "cart");
            it.getInventory().setItem(3, new ItemStack(Material.EMERALD, 5));
        });
        // The rider is put on it before any world has the two.
        world.spawn(at.clone().add(8, 0, 0), org.bukkit.entity.Pig.class, it -> {
            it.addScoreboardTag(tag + "pig");
            it.setAI(false);
            Zombie rider = world.createEntity(at, Zombie.class);
            rider.addScoreboardTag(tag + "rider");
            rider.setAdult();
            rider.setAI(false);
            it.addPassenger(rider);
        });
        var bolt = world.strikeLightningEffect(at.clone().add(0, 0, 8));
        steps.put("lightning", Map.of("valid", bolt.isValid(), "effect", bolt.isEffect()));
        return steps;
    }

    private static Map<String, Object> spawned(String tag, Location at) {
        Map<String, Object> found = new LinkedHashMap<>();
        Zombie zombie = (Zombie) tagged(tag + "zombie");
        found.put("zombie", Map.of(
            "name", zombie.getCustomName(), "ai", zombie.hasAI(), "helmet", zombie.getEquipment().getHelmet(),
            "hand", zombie.getEquipment().getItemInMainHand(), "max", zombie.getAttribute(Attribute.MAX_HEALTH).getBaseValue(),
            "health", zombie.getHealth(), "speed", zombie.hasPotionEffect(PotionEffectType.SPEED),
            "mark", zombie.getPersistentDataContainer().getOrDefault(Journal.MARK, PersistentDataType.INTEGER, -1),
            "there", zombie.getLocation().distance(at) < 0.01, "adult", zombie.isAdult()));
        Item item = (Item) tagged(tag + "item");
        found.put("item", Map.of("stack", item.getItemStack(), "delay", item.getPickupDelay() > 1000));
        ArmorStand stand = (ArmorStand) tagged(tag + "stand");
        found.put("stand", Map.of("marker", stand.isMarker(), "invisible", stand.isInvisible(), "gravity", stand.hasGravity()));
        TextDisplay text = (TextDisplay) tagged(tag + "text");
        found.put("text", Map.of("text", text.getText(), "billboard", text.getBillboard()));
        found.put("orb", ((org.bukkit.entity.ExperienceOrb) tagged(tag + "orb")).getExperience());
        Entity pig = tagged(tag + "pig");
        found.put("rider", pig.getPassengers().equals(List.of(tagged(tag + "rider"))));
        return found;
    }

    private static Map<String, Object> shoot(Player player) {
        Map<String, Object> shot = new LinkedHashMap<>();
        for (var kind : List.of(
            org.bukkit.entity.Snowball.class, org.bukkit.entity.Arrow.class, org.bukkit.entity.Egg.class,
            org.bukkit.entity.SmallFireball.class, org.bukkit.entity.Trident.class, org.bukkit.entity.WindCharge.class)) {
            org.bukkit.entity.Projectile projectile = player.launchProjectile(kind);
            shot.put(kind.getSimpleName(), List.of(
                projectile.isValid(), projectile.getShooter() == player, projectile.getVelocity().length() > 0.05));
            projectile.remove();
        }
        return shot;
    }
}
