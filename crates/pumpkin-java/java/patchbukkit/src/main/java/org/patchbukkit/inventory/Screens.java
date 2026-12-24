package org.patchbukkit.inventory;

import com.google.common.collect.MapMaker;
import io.papermc.paper.adventure.PaperAdventure;
import io.papermc.paper.configuration.GlobalConfiguration;
import it.unimi.dsi.fastutil.ints.Int2ObjectMaps;
import java.lang.reflect.Field;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Deque;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.OptionalInt;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.legacy.LegacyComponentSerializer;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.HashedStack;
import net.minecraft.network.protocol.game.ServerboundContainerClickPacket;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.CompoundContainer;
import net.minecraft.world.Container;
import net.minecraft.world.MenuProvider;
import net.minecraft.world.entity.animal.equine.AbstractHorse;
import net.minecraft.world.entity.animal.nautilus.AbstractNautilus;
import net.minecraft.world.entity.npc.villager.AbstractVillager;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.inventory.AbstractContainerMenu;
import net.minecraft.world.inventory.AbstractMountInventoryMenu;
import net.minecraft.world.inventory.AnvilMenu;
import net.minecraft.world.inventory.CartographyTableMenu;
import net.minecraft.world.inventory.ChestMenu;
import net.minecraft.world.inventory.ContainerInput;
import net.minecraft.world.inventory.ContainerLevelAccess;
import net.minecraft.world.inventory.ContainerSynchronizer;
import net.minecraft.world.inventory.CraftingContainer;
import net.minecraft.world.inventory.CraftingMenu;
import net.minecraft.world.inventory.EnchantmentMenu;
import net.minecraft.world.inventory.FurnaceResultSlot;
import net.minecraft.world.inventory.GrindstoneMenu;
import net.minecraft.world.inventory.HorseInventoryMenu;
import net.minecraft.world.inventory.LoomMenu;
import net.minecraft.world.inventory.MenuType;
import net.minecraft.world.inventory.MerchantMenu;
import net.minecraft.world.inventory.NautilusInventoryMenu;
import net.minecraft.world.inventory.RemoteSlot;
import net.minecraft.world.inventory.Slot;
import net.minecraft.world.inventory.SmithingMenu;
import net.minecraft.world.inventory.StonecutterMenu;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.crafting.CraftingRecipe;
import net.minecraft.world.item.crafting.RecipeType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.BaseContainerBlockEntity;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockStateProperties;
import net.minecraft.world.level.block.state.properties.ChestType;
import org.bukkit.Bukkit;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.inventory.CraftContainer;
import org.bukkit.craftbukkit.inventory.CraftInventoryView;
import org.bukkit.event.inventory.InventoryCloseEvent.Reason;
import org.bukkit.inventory.InventoryView;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import patchbukkit.events.Window;
import patchbukkit.inventory.BlockPlace;
import patchbukkit.inventory.BlockScreen;
import patchbukkit.inventory.CloseScreenRequest;
import patchbukkit.inventory.InventoryCalls;
import patchbukkit.inventory.OpenScreenRequest;
import patchbukkit.inventory.Place;
import patchbukkit.inventory.PluginPlace;
import patchbukkit.inventory.ScreenPlace;
import patchbukkit.inventory.ScreenSlot;
import patchbukkit.inventory.SlotsScreen;

/**
 * What the players have open. src/calls/screen.rs is the other half.
 *
 * <p>The server opens and closes every screen and moves the items. Java has a menu of Minecraft for
 * each, so that plugins get the view they know, and the code of that menu tells them what a
 * click is about to do. Only the main thread works here.
 */
public final class Screens {

    private static final int CURSOR = -1;
    private static final int PLAYER_SLOTS = 36;

    /** The slots of a menu that only this menu has, and where the cursor is in them. */
    private record Own(Mirror mirror, int cursor) {}

    private static final Map<AbstractContainerMenu, Own> OWN = new MapMaker().weakKeys().makeMap();
    /** By number. A plugin can open another one while the server still tells of the first. */
    private static final Map<ServerPlayer, Map<Integer, AbstractContainerMenu>> OPEN = new MapMaker().weakKeys().makeMap();

    /** What a plugin wants to open, until the server has given it a number. */
    private record Pending(ServerPlayer player, AbstractContainerMenu menu) {}

    private static final Deque<Pending> PENDING = new ArrayDeque<>();

    private static boolean clicked;
    private static long pluginInventories;

    /** The menus that are more than slots, without a block entity. Phynix makes them from the block. */
    private static final Map<Class<? extends AbstractContainerMenu>, Block> TABLES = Map.of(
        CraftingMenu.class, Blocks.CRAFTING_TABLE,
        AnvilMenu.class, Blocks.ANVIL,
        EnchantmentMenu.class, Blocks.ENCHANTING_TABLE,
        GrindstoneMenu.class, Blocks.GRINDSTONE,
        LoomMenu.class, Blocks.LOOM,
        CartographyTableMenu.class, Blocks.CARTOGRAPHY_TABLE,
        SmithingMenu.class, Blocks.SMITHING_TABLE,
        StonecutterMenu.class, Blocks.STONECUTTER
    );

    private Screens() {}

    // What the hooks in InventoryBridge call.

    public static OptionalInt open(ServerPlayer player, MenuProvider provider) {
        if (provider == null) return OptionalInt.empty();
        AbstractContainerMenu menu = provider.createMenu(0, player.getInventory(), player);
        if (menu == null) return OptionalInt.empty();
        menu.setTitle(provider.getDisplayName());
        boolean opened = open(player, menu, PaperAdventure.asAdventure(provider.getDisplayName()));
        return opened ? OptionalInt.of(menu.containerId) : OptionalInt.empty();
    }

    public static void open(ServerPlayer player, org.bukkit.inventory.Inventory inventory) {
        AbstractContainerMenu menu = new CraftContainer(inventory, player, 0);
        open(player, menu, title(menu.getBukkitView()));
    }

    public static void open(ServerPlayer player, InventoryView view) {
        if (!player.getBukkitEntity().equals(view.getPlayer())) {
            throw new IllegalArgumentException("InventoryView must belong to the opening player");
        }
        AbstractContainerMenu menu = view instanceof CraftInventoryView<?, ?> known
            ? known.getHandle()
            : new CraftContainer(view, player, 0);
        if (menu == player.inventoryMenu) throw new IllegalArgumentException("Can not open player's InventoryView");
        open(player, menu, title(view));
    }

    public static void openMount(ServerPlayer player, net.minecraft.world.entity.Entity mount) {
        InventoryCalls.openScreen(OpenScreenRequest.newBuilder()
            .setPlayer(BridgeUtils.convertUuid(player.getUUID()))
            .setTitle(Convert.json(Component.empty()))
            .setMount(BridgeUtils.convertUuid(mount.getUUID()))
            .build());
    }

    public static void close(ServerPlayer player, Reason reason) {
        InventoryCalls.closeScreen(CloseScreenRequest.newBuilder()
            .setPlayer(BridgeUtils.convertUuid(player.getUUID()))
            .setReason(reason.name())
            .build());
    }

    private static Component title(InventoryView view) {
        Component title = view.title();
        return title == null ? LegacyComponentSerializer.legacySection().deserialize(view.getTitle()) : title;
    }

    private static boolean open(ServerPlayer player, AbstractContainerMenu menu, Component title) {
        if (!Bukkit.isPrimaryThread()) throw new IllegalStateException("Asynchronous opening of an inventory");
        // Plugins open one a tick later without looking who is still there.
        if (player.hasDisconnected()) return false;
        OpenScreenRequest.Builder request = OpenScreenRequest.newBuilder()
            .setPlayer(BridgeUtils.convertUuid(player.getUUID()))
            .setTitle(Convert.json(title));
        describe(request, player, menu);
        Pending pending = new Pending(player, menu);
        PENDING.push(pending);
        try {
            return InventoryCalls.openScreen(request.build()).getOpened();
        } finally {
            PENDING.remove(pending);
        }
    }

    private static void describe(OpenScreenRequest.Builder request, ServerPlayer player, AbstractContainerMenu menu) {
        if (menu instanceof MerchantMenu) {
            throw new UnsupportedOperationException("Phynix can't open trades for a plugin yet");
        }
        if (menu instanceof AbstractMountInventoryMenu mount) {
            request.setMount(BridgeUtils.convertUuid(mount.mount.getUUID()));
            return;
        }
        Block table = TABLES.get(menu.getClass());
        if (table != null) {
            Position position = position(menu, player);
            request.setBlock(block(table, position.level(), position.pos()));
            return;
        }
        BlockEntity entity = shownBlock(menu);
        if (entity != null) {
            request.setBlock(block(entity.getBlockState().getBlock(), (ServerLevel) entity.getLevel(), entity.getBlockPos()));
            return;
        }
        SlotsScreen.Builder screen = SlotsScreen.newBuilder().setWindowType(BuiltInRegistries.MENU.getId(menu.getType()));
        int top = menu.slots.size() > PLAYER_SLOTS ? menu.slots.size() - PLAYER_SLOTS : menu.slots.size();
        // The crafter shows its result behind the slots of the player.
        if (menu.getType() == MenuType.CRAFTER_3x3) top = 9;
        for (int i = 0; i < top; i++) {
            Slot slot = menu.slots.get(i);
            screen.addSlots(mirrored(slot.container, slot.getContainerSlot()).setTakeOnly(slot instanceof FurnaceResultSlot));
        }
        request.setSlots(screen);
    }

    private static BlockScreen block(Block block, ServerLevel level, BlockPos pos) {
        return BlockScreen.newBuilder()
            .setBlock(BuiltInRegistries.BLOCK.getKey(block).toString())
            .setPlace(BlockPlace.newBuilder()
                .setWorld(BridgeUtils.convertUuid(level.uuid))
                .setX(pos.getX())
                .setY(pos.getY())
                .setZ(pos.getZ()))
            .build();
    }

    private record Position(ServerLevel level, BlockPos pos) {}

    private static Position position(AbstractContainerMenu menu, ServerPlayer player) {
        ContainerLevelAccess access = (ContainerLevelAccess) Mirrors.read(
            Mirrors.field(Mirrors.declaring(menu.getClass(), "access"), "access"), menu);
        return access.evaluate((level, pos) -> new Position((ServerLevel) level, pos))
            .orElseGet(() -> new Position(player.level(), player.blockPosition()));
    }

    /** The block that Phynix opens for this menu, if it is one of the world. */
    private static BlockEntity shownBlock(AbstractContainerMenu menu) {
        Container container = menu.slots.isEmpty() ? null : menu.slots.getFirst().container;
        if (container instanceof CompoundContainer both) {
            container = both.container1;
        } else if (container instanceof BlockEntity half
            && half.getBlockState().hasProperty(BlockStateProperties.CHEST_TYPE)
            && half.getBlockState().getValue(BlockStateProperties.CHEST_TYPE) != ChestType.SINGLE) {
            // The block would open both halves.
            return null;
        }
        return container instanceof BaseContainerBlockEntity entity
            && entity.getLevel() instanceof ServerLevel
            && entity.getContents() instanceof MirrorList
            ? entity
            : null;
    }

    /** Where the server has this slot. An inventory that only Java has goes to the server now. */
    private static ScreenSlot.Builder mirrored(Container container, int slot) {
        if (container instanceof CompoundContainer both) {
            int first = both.container1.getContainerSize();
            return slot < first ? mirrored(both.container1, slot) : mirrored(both.container2, slot - first);
        }
        MirrorList items = Mirrors.items(container) instanceof MirrorList known ? known : adopt(container);
        // The server has to know the mirror before it can use it.
        items.mirror().refresh();
        return ScreenSlot.newBuilder().setMirror(items.mirror().id).setSlot(slot);
    }

    private static MirrorList adopt(Container container) {
        List<ItemStack> items = Mirrors.items(container);
        if (items == null) {
            throw new UnsupportedOperationException("Phynix can't show the inventory " + container.getClass().getName());
        }
        Place place = Place.newBuilder()
            .setPlugin(PluginPlace.newBuilder().setId(++pluginInventories).setSize(items.size()))
            .build();
        Mirror mirror = Mirrors.create(place, items.size(), null);
        mirror.start(items);
        MirrorList mirrored = new MirrorList(mirror, items.size());
        Mirrors.setItems(container, mirrored);
        return mirrored;
    }

    // What the server tells.

    /** The menu for a screen that is about to open. */
    public static AbstractContainerMenu opening(ServerPlayer player, Window window, Component title) {
        AbstractContainerMenu menu = null;
        for (Pending pending : PENDING) {
            if (pending.player() == player) {
                menu = pending.menu();
                break;
            }
        }
        if (menu == null) {
            menu = create(player, window);
            if (menu.getTitle().getString().isEmpty()) menu.setTitle(PaperAdventure.asVanilla(title));
        }
        // Phynix checks that, and it knows when a plugin has opened it.
        menu.checkReachable = false;
        Mirrors.write(CONTAINER_ID, menu, window.getId());
        player.containerMenu.transferTo(menu, player.getBukkitEntity());
        return menu;
    }

    public static void opened(ServerPlayer player, AbstractContainerMenu menu) {
        player.containerMenu = menu;
        OPEN.computeIfAbsent(player, key -> new HashMap<>()).put(menu.containerId, menu);
        attach(player, menu);
    }

    public static void refused(ServerPlayer player, AbstractContainerMenu menu) {
        menu.transferTo(player.containerMenu, player.getBukkitEntity());
    }

    /** The menu for a screen that is open. */
    public static AbstractContainerMenu current(ServerPlayer player, Window window) {
        if (window.getId() == 0) {
            player.containerMenu = player.inventoryMenu;
            return player.inventoryMenu;
        }
        AbstractContainerMenu menu = OPEN.getOrDefault(player, Map.of()).get(window.getId());
        if (menu == null) {
            // It opened before Java knew the player, or without an event.
            menu = create(player, window);
            menu.checkReachable = false;
            Mirrors.write(CONTAINER_ID, menu, window.getId());
            opened(player, menu);
        }
        player.containerMenu = menu;
        return menu;
    }

    public static void closed(ServerPlayer player, AbstractContainerMenu menu) {
        CraftPlayer bukkit = player.getBukkitEntity();
        menu.transferTo(player.inventoryMenu, bukkit);
        if (menu == player.inventoryMenu) return;
        // A plugin has opened another one if this is different.
        if (player.containerMenu == menu) player.containerMenu = player.inventoryMenu;
        Map<Integer, AbstractContainerMenu> open = OPEN.get(player);
        if (open != null) open.remove(menu.containerId, menu);
        Own own = OWN.remove(menu);
        if (own != null) own.mirror().finish();
    }

    /**
     * Lets the menu work out what a click does and tell the plugins. It would move the items then, but
     * the server does that.
     *
     * @return whether the click may happen
     */
    public static boolean click(ServerPlayer player, Window window, int slot, int button, int mode) {
        AbstractContainerMenu menu = current(player, window);
        if (slot == 0 && menu.slots.size() > 1 && menu.getSlot(1).container instanceof CraftingContainer grid) {
            findRecipe(player.level(), grid);
        }
        GlobalConfiguration.get().unsupportedSettings.updateEquipmentOnPlayerActions = false;
        boolean before = clicked;
        clicked = false;
        try {
            player.connection.handleContainerClick(new ServerboundContainerClickPacket(
                window.getId(),
                menu.getStateId(),
                (short) slot,
                (byte) button,
                ContainerInput.values()[mode],
                Int2ObjectMaps.emptyMap(),
                HashedStack.EMPTY
            ));
            return clicked;
        } finally {
            clicked = before;
        }
    }

    /** Tells the grid its recipe, because plugins ask for it. */
    public static CraftingRecipe findRecipe(ServerLevel level, CraftingContainer grid) {
        var recipe = level.getServer().getRecipeManager()
            .getRecipeFor(RecipeType.CRAFTING, grid.asCraftInput(), level)
            .orElse(null);
        grid.setCurrentRecipe(recipe);
        return recipe == null ? null : recipe.value();
    }

    /** The plugins were asked, and none was against the click. */
    public static void clicked() {
        clicked = true;
    }

    private static AbstractContainerMenu create(ServerPlayer player, Window window) {
        Inventory inventory = player.getInventory();
        if (window.hasEntity()) return entityMenu(window, inventory);
        if (!window.hasType()) throw new IllegalStateException("The entity of an open menu is gone");
        MenuType<?> type = BuiltInRegistries.MENU.byId(window.getType());
        if (window.hasPlace()) {
            BlockPlace place = window.getPlace();
            BlockPos pos = new BlockPos(place.getX(), place.getY(), place.getZ());
            ServerLevel level = player.level();
            BlockState state = level.getBlockState(pos);
            if (state.is(Blocks.ENDER_CHEST)) return ChestMenu.threeRows(window.getId(), inventory, player.getEnderChestInventory());
            MenuProvider provider = state.getMenuProvider(level, pos);
            AbstractContainerMenu menu = provider == null ? null : provider.createMenu(window.getId(), inventory, player);
            if (menu != null && menu.getType() == type) return menu;
        }
        return type.create(window.getId(), inventory);
    }

    /** As in ServerPlayer.openHorseInventory, openNautilusInventory and Merchant.openTradingScreen. */
    private static AbstractContainerMenu entityMenu(Window window, Inventory inventory) {
        var shown = (CraftEntity) ShadowEntities.named(BridgeUtils.convertUuid(window.getEntity()));
        AbstractContainerMenu menu = switch (shown == null ? null : shown.getHandle()) {
            case AbstractHorse horse ->
                new HorseInventoryMenu(window.getId(), inventory, horse.inventory, horse, horse.getInventoryColumns());
            case AbstractNautilus nautilus ->
                new NautilusInventoryMenu(window.getId(), inventory, nautilus.inventory, nautilus, nautilus.getInventoryColumns());
            case AbstractVillager merchant -> new MerchantMenu(window.getId(), inventory, merchant);
            case null, default -> throw new IllegalStateException("The entity of an open menu is gone");
        };
        menu.setTitle(shown.getHandle().getDisplayName());
        return menu;
    }

    /** Lets a menu show the slots that no other inventory has: a grid, a result, the cursor. */
    static void attach(ServerPlayer player, AbstractContainerMenu menu) {
        // A click in the menu would send what Java has in the off hand.
        Mirrors.write(SYNCHRONIZER, player, SILENT);
        ScreenPlace.Builder place = ScreenPlace.newBuilder()
            .setPlayer(BridgeUtils.convertUuid(player.getUUID()))
            .setWindow(menu.containerId);
        Map<Container, int[]> own = new LinkedHashMap<>();
        for (int i = 0; i < menu.slots.size(); i++) {
            Slot slot = menu.slots.get(i);
            List<ItemStack> items = Mirrors.items(slot.container);
            if (items == null || items instanceof MirrorList) continue;
            int[] slots = own.computeIfAbsent(slot.container, key -> {
                int[] none = new int[items.size()];
                Arrays.fill(none, MirrorList.NOWHERE);
                return none;
            });
            // A container for one result has that at every number.
            slots[items.size() == 1 ? 0 : slot.getContainerSlot()] = place.getSlotsCount();
            place.addSlots(i);
        }
        int cursor = place.getSlotsCount();
        place.addSlots(CURSOR);
        Mirror mirror = Mirrors.create(Place.newBuilder().setScreen(place).build(), cursor + 1, null);
        own.forEach((container, slots) -> Mirrors.setItems(container, new MirrorList(mirror, slots)));
        OWN.put(menu, new Own(mirror, cursor));
    }

    /** @return {@code null} if the server has no cursor for this menu */
    public static ItemStack cursor(AbstractContainerMenu menu) {
        Own own = OWN.get(menu);
        return own == null ? null : own.mirror().get(own.cursor());
    }

    public static boolean setCursor(AbstractContainerMenu menu, ItemStack stack) {
        Own own = OWN.get(menu);
        if (own == null) return false;
        own.mirror().set(own.cursor(), stack);
        return true;
    }

    /** Before a player goes. Nobody may put something into an inventory that is saved already. */
    public static void leave(ServerPlayer player) {
        for (var viewer : new ArrayList<>(player.getBukkitEntity().getInventory().getViewers())) {
            if (viewer != player.getBukkitEntity()) viewer.closeInventory(Reason.DISCONNECT);
        }
        for (var viewer : new ArrayList<>(player.getBukkitEntity().getEnderChest().getViewers())) {
            if (viewer != player.getBukkitEntity()) viewer.closeInventory(Reason.DISCONNECT);
        }
    }

    private static final Field CONTAINER_ID = Mirrors.field(AbstractContainerMenu.class, "containerId");
    private static final Field SYNCHRONIZER = Mirrors.field(ServerPlayer.class, "containerSynchronizer");

    /** The server sends the slots. */
    private static final ContainerSynchronizer SILENT = new ContainerSynchronizer() {
        @Override
        public void sendInitialData(AbstractContainerMenu menu, List<ItemStack> items, ItemStack cursor, int[] data) {}

        @Override
        public void sendSlotChange(AbstractContainerMenu menu, int slot, ItemStack item) {}

        @Override
        public void sendCarriedChange(AbstractContainerMenu menu, ItemStack item) {}

        @Override
        public void sendDataChange(AbstractContainerMenu menu, int id, int value) {}

        @Override
        public RemoteSlot createSlot() {
            return RemoteSlot.PLACEHOLDER;
        }
    };
}
