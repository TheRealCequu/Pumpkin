package org.patchbukkit.inventory;

import io.papermc.paper.inventory.PaperInventoryCustomHolderContainer;
import java.lang.ref.Cleaner;
import java.lang.ref.WeakReference;
import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Queue;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.atomic.AtomicLong;
import net.minecraft.core.NonNullList;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.Container;
import net.minecraft.world.SimpleContainer;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityEquipment;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.animal.equine.AbstractHorse;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.entity.vehicle.ContainerEntity;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.block.entity.BaseContainerBlockEntity;
import net.minecraft.world.level.block.entity.BlockEntity;
import org.bukkit.Bukkit;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.NativeCall;
import patchbukkit.inventory.BlockPlace;
import patchbukkit.inventory.ForgetRequest;
import patchbukkit.inventory.InventoryCalls;
import patchbukkit.inventory.Place;

/**
 * Puts the inventories of the server into the objects of Minecraft that plugins see.
 *
 * <p>While a plugin runs, a mirror is asked for once and then kept, until something can have
 * changed on the server: another job begins, or a plugin calls the server.
 */
public final class Mirrors {

    private static final Cleaner CLEANER = Cleaner.create();
    private static final AtomicLong NEXT_ID = new AtomicLong();
    private static final AtomicLong EPOCH = new AtomicLong();

    /** All that Java still uses. Two objects for the same chest must be one mirror. */
    private static final Map<Place, WeakReference<Mirror>> ALL = new ConcurrentHashMap<>();
    /** What the plugins of this job have read or changed. */
    private static final Queue<Mirror> USED = new ConcurrentLinkedQueue<>();
    /** The players whose open screen a plugin has changed. */
    private static final Queue<patchbukkit.common.UUID> CHANGED_SCREENS = new ConcurrentLinkedQueue<>();
    private static volatile boolean slotSet;
    private static volatile Thread hidingFrom;
    /** Only the main thread counts here. An event of a plugin is a job inside of another one. */
    private static int jobs;
    private static final Queue<Long> FORGOTTEN = new ConcurrentLinkedQueue<>();

    private Mirrors() {}

    static long epoch() {
        return EPOCH.get();
    }

    static void use(Mirror mirror) {
        USED.add(mirror);
    }

    static void changed(Mirror mirror) {
        // The main thread sends everything before it matters. Nobody does that for other threads.
        if (Bukkit.isPrimaryThread()) {
            slotSet = true;
        } else {
            mirror.flush();
        }
    }

    /** The slots of one inventory can be in another one too, so all have to look again. */
    static void wrote(Place place) {
        EPOCH.incrementAndGet();
        if (place.hasScreen()) CHANGED_SCREENS.add(place.getScreen().getPlayer());
    }

    /** Fires events, so it comes after all mirrors have told the server what is new. */
    private static void askAboutResults() {
        for (patchbukkit.common.UUID player; (player = CHANGED_SCREENS.poll()) != null; ) {
            InventoryCalls.askAboutResult(player);
        }
    }

    static void gone(Mirror mirror, Place place) {
        ALL.computeIfPresent(place, (key, kept) -> kept.refersTo(mirror) ? null : kept);
    }

    /** Before the server does something. It must know what plugins changed so far. */
    public static void flush() {
        if (USED.isEmpty() || !Bukkit.isPrimaryThread()) return;
        slotSet = false;
        for (Mirror mirror : USED) {
            mirror.flush();
        }
        askAboutResults();
    }

    /** Like {@link #flush}, but only if a plugin has set a slot. For calls that come in thousands. */
    public static void flushSlots() {
        if (slotSet) flush();
    }

    /** Before plugins run. */
    public static void begin() {
        flush();
        expire();
        NativeCall.changed();
        if (Bukkit.isPrimaryThread()) jobs++;
    }

    /** After plugins ran. The server goes on with what they left behind. */
    public static void end() {
        flush();
        if (!Bukkit.isPrimaryThread() || --jobs > 0) return;
        for (Mirror mirror; (mirror = USED.poll()) != null; ) {
            mirror.unused();
        }
    }

    /** After the server did something. */
    public static void expire() {
        EPOCH.incrementAndGet();
    }

    /** At the end of every tick: a plugin can keep an item and change it long after it got it. */
    public static void flushAll() {
        for (WeakReference<Mirror> kept : ALL.values()) {
            Mirror mirror = kept.get();
            if (mirror != null) mirror.flush();
        }
        askAboutResults();
        List<Long> forgotten = new ArrayList<>();
        for (Long id; (id = FORGOTTEN.poll()) != null; ) {
            forgotten.add(id);
        }
        if (!forgotten.isEmpty()) {
            InventoryCalls.forget(ForgetRequest.newBuilder().addAllMirrors(forgotten).build());
        }
    }

    static Mirror create(Place place, int size, Mirror.Selection selection) {
        long id = NEXT_ID.incrementAndGet();
        Mirror mirror = new Mirror(id, place, size, selection);
        WeakReference<Mirror> kept = new WeakReference<>(mirror);
        ALL.put(place, kept);
        CLEANER.register(mirror, () -> {
            ALL.remove(place, kept);
            FORGOTTEN.add(id);
        });
        return mirror;
    }

    /** A player that joins again is a new one, also for the server. */
    public static void attach(ServerPlayer player) {
        Inventory inventory = player.getInventory();
        patchbukkit.common.UUID id = BridgeUtils.convertUuid(player.getUUID());
        Mirror mirror = create(Place.newBuilder().setPlayer(id).build(), Inventory.SLOT_OFFHAND + 1, new Mirror.Selection() {
            @Override
            public int get() {
                return (int) read(SELECTED, inventory);
            }

            @Override
            public void set(int slot) {
                write(SELECTED, inventory, slot);
            }
        });
        write(INVENTORY_ITEMS, inventory, new MirrorList(mirror, Inventory.INVENTORY_SIZE));
        write(EQUIPMENT_ITEMS, inventory.equipment, MirrorEquipment.ofPlayer(mirror));

        SimpleContainer chest = player.getEnderChestInventory();
        Mirror chestMirror = create(Place.newBuilder().setEnderChest(id).build(), chest.getContainerSize(), null);
        write(CONTAINER_ITEMS, chest, new MirrorList(chestMirror, chest.getContainerSize()));
        Screens.attach(player, player.inventoryMenu);
    }

    /** The list that a container of Minecraft or Bukkit keeps its items in, or {@code null}. */
    @SuppressWarnings("unchecked")
    static List<ItemStack> items(Container container) {
        if (container instanceof Inventory inventory) return inventory.getNonEquipmentItems();
        if (container instanceof BaseContainerBlockEntity entity) return entity.getContents();
        if (container instanceof PaperInventoryCustomHolderContainer holder) return items((Container) read(HOLDER_DELEGATE, holder));
        Field items = itemsField(container);
        return items == null ? null : (List<ItemStack>) read(items, container);
    }

    static void setItems(Container container, MirrorList items) {
        switch (container) {
            case BaseContainerBlockEntity entity -> SetItems.set(entity, items);
            case PaperInventoryCustomHolderContainer holder -> setItems((Container) read(HOLDER_DELEGATE, holder), items);
            default -> write(itemsField(container), container, items);
        }
    }

    private static Field itemsField(Container container) {
        for (Class<?> in = container.getClass(); in != null; in = in.getSuperclass()) {
            for (Field field : in.getDeclaredFields()) {
                if (field.getType() == NonNullList.class && (field.getName().equals("items") || field.getName().equals("itemStacks"))) {
                    field.setAccessible(true);
                    return field;
                }
            }
        }
        return null;
    }

    /** For an entity that the server has too. */
    public static void attach(Entity entity) {
        patchbukkit.common.UUID id = BridgeUtils.convertUuid(entity.getUUID());
        if (entity instanceof LivingEntity living) {
            Mirror mirror = create(Place.newBuilder().setEquipment(id).build(), MirrorEquipment.SIZE, null);
            write(EQUIPMENT_ITEMS, read(LIVING_EQUIPMENT, living), MirrorEquipment.ofEntity(mirror));
        }
        if (entity instanceof ContainerEntity container) {
            int size = container.getContainerSize();
            Mirror mirror = create(Place.newBuilder().setEntity(id).build(), size, null);
            Field items = field(declaring(entity.getClass(), "itemStacks"), "itemStacks");
            write(items, entity, new MirrorList(mirror, size));
        }
        attachMount(entity);
    }

    private static void attachMount(Entity entity) {
        // The others carry nothing but what they wear.
        if (!(entity instanceof AbstractHorse horse) || horse.inventory.getContainerSize() == 0) return;
        int size = horse.inventory.getContainerSize();
        Place place = Place.newBuilder().setEntity(BridgeUtils.convertUuid(entity.getUUID())).build();
        write(CONTAINER_ITEMS, horse.inventory, new MirrorList(create(place, size, null), size));
    }

    /**
     * Loads or saves an entity without the items that are mirrored. Loading would write them to the
     * server, and saving would read them from there.
     */
    public static void withoutItems(Entity entity, Runnable work) {
        Object equipment = entity instanceof LivingEntity living ? read(LIVING_EQUIPMENT, living) : null;
        boolean isMirrored = equipment != null && read(EQUIPMENT_ITEMS, equipment) instanceof MirrorEquipment;
        Object worn = isMirrored ? read(EQUIPMENT_ITEMS, equipment) : null;
        Field list = entity instanceof ContainerEntity ? field(declaring(entity.getClass(), "itemStacks"), "itemStacks") : null;
        Object stored = list == null ? null : read(list, entity);
        SimpleContainer carried = entity instanceof AbstractHorse horse ? horse.inventory : null;
        Object bags = carried == null ? null : read(CONTAINER_ITEMS, carried);
        if (isMirrored) write(EQUIPMENT_ITEMS, equipment, new EnumMap<>(EquipmentSlot.class));
        if (stored instanceof MirrorList items) write(list, entity, NonNullList.withSize(items.size(), ItemStack.EMPTY));
        if (bags instanceof MirrorList items) write(CONTAINER_ITEMS, carried, NonNullList.withSize(items.size(), ItemStack.EMPTY));
        try {
            work.run();
        } finally {
            if (isMirrored) write(EQUIPMENT_ITEMS, equipment, worn);
            if (stored instanceof MirrorList) write(list, entity, stored);
            if (bags instanceof MirrorList) write(CONTAINER_ITEMS, carried, bags);
            // Loading makes a new one. Plugins and menus go on with the one that they have.
            if (entity instanceof AbstractHorse horse && horse.inventory != carried) {
                if (carried.getContainerSize() == horse.inventory.getContainerSize()) {
                    horse.inventory = carried;
                }
                if (!(read(CONTAINER_ITEMS, horse.inventory) instanceof MirrorList)) attachMount(horse);
            }
        }
    }

    /** Lets all inventories look empty to this thread. Others may be using the same ones. */
    public static void withoutItems(Runnable work) {
        hidingFrom = Thread.currentThread();
        try {
            work.run();
        } finally {
            hidingFrom = null;
        }
    }

    static boolean areHidden() {
        return hidingFrom == Thread.currentThread();
    }

    /** Whether the items of the block entity are those of the server. */
    public static boolean isAttached(BlockEntity entity) {
        return entity instanceof BaseContainerBlockEntity;
    }

    /** Whether nothing in there waits for {@link #adopt}. */
    public static boolean isMirrored(BlockEntity entity) {
        return !(entity instanceof BaseContainerBlockEntity container) || container.getContents() instanceof MirrorList;
    }

    /** For a block entity that the server has too. */
    public static void attach(BlockEntity entity, UUID world) {
        if (!(entity instanceof BaseContainerBlockEntity container)) return;
        Place place = Place.newBuilder()
            .setBlock(BlockPlace.newBuilder()
                .setWorld(BridgeUtils.convertUuid(world))
                .setX(entity.getBlockPos().getX())
                .setY(entity.getBlockPos().getY())
                .setZ(entity.getBlockPos().getZ()))
            .build();
        int size = container.getContainerSize();
        WeakReference<Mirror> kept = ALL.get(place);
        Mirror mirror = kept == null ? null : kept.get();
        if (mirror == null || mirror.size() != size) mirror = create(place, size, null);
        SetItems.set(container, new MirrorList(mirror, size));
    }

    /**
     * A plugin has loaded data into a block entity, and its items are in a list of their own now.
     * They go to the server, as if the plugin had set each slot.
     */
    public static void adopt(BlockEntity entity, UUID world) {
        if (!(entity instanceof BaseContainerBlockEntity container)) return;
        List<ItemStack> loaded = container.getContents();
        if (loaded instanceof MirrorList) return;
        attach(entity, world);
        List<ItemStack> items = container.getContents();
        for (int slot = 0; slot < Math.min(items.size(), loaded.size()); slot++) {
            if (!Mirror.same(items.get(slot), loaded.get(slot))) items.set(slot, loaded.get(slot));
        }
    }

    /** Before something reads or changes the held slot, which is a plain number. */
    public static void refresh(Inventory inventory) {
        if (inventory.getNonEquipmentItems() instanceof MirrorList items) items.mirror().refresh();
    }

    private static final Field HOLDER_DELEGATE = field(PaperInventoryCustomHolderContainer.class, "delegate");
    private static final Field SELECTED = field(Inventory.class, "selected");
    private static final Field INVENTORY_ITEMS = field(Inventory.class, "items");
    private static final Field EQUIPMENT_ITEMS = field(EntityEquipment.class, "items");
    private static final Field LIVING_EQUIPMENT = field(LivingEntity.class, "equipment");
    private static final Field CONTAINER_ITEMS = field(SimpleContainer.class, "items");

    private static final class SetItems {
        private static final java.lang.reflect.Method METHOD;

        static {
            try {
                METHOD = BaseContainerBlockEntity.class.getDeclaredMethod("setItems", NonNullList.class);
                METHOD.setAccessible(true);
            } catch (NoSuchMethodException e) {
                throw new ExceptionInInitializerError(e);
            }
        }

        static void set(BaseContainerBlockEntity container, MirrorList items) {
            try {
                METHOD.invoke(container, items);
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(e);
            }
        }
    }

    static Class<?> declaring(Class<?> type, String name) {
        for (Class<?> in = type; in != null; in = in.getSuperclass()) {
            for (Field field : in.getDeclaredFields()) {
                if (field.getName().equals(name)) return in;
            }
        }
        throw new IllegalStateException(type + " has no field " + name);
    }

    static Field field(Class<?> type, String name) {
        try {
            Field field = type.getDeclaredField(name);
            field.setAccessible(true);
            return field;
        } catch (NoSuchFieldException e) {
            throw new IllegalStateException(e);
        }
    }

    static Object read(Field field, Object object) {
        try {
            return field.get(object);
        } catch (IllegalAccessException e) {
            throw new IllegalStateException(e);
        }
    }

    static void write(Field field, Object object, Object value) {
        try {
            field.set(object, value);
        } catch (IllegalAccessException e) {
            throw new IllegalStateException(e);
        }
    }
}
