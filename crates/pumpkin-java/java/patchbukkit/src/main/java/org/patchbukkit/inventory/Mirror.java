package org.patchbukkit.inventory;

import java.util.Arrays;
import java.util.List;
import java.util.logging.Level;
import java.util.logging.Logger;
import net.minecraft.world.item.ItemStack;
import org.patchbukkit.bridge.Convert;
import org.patchbukkit.bridge.NativeCallException;
import patchbukkit.inventory.ExchangeRequest;
import patchbukkit.inventory.ExchangeResponse;
import patchbukkit.inventory.InventoryCalls;
import patchbukkit.inventory.Place;
import patchbukkit.inventory.Slot;

/**
 * An inventory of the server as Java sees it. src/calls/inventory.rs is the other half.
 *
 * <p>Plugins get the stacks themselves and change them in place, so nobody tells when that happens.
 * A copy of what the server has shows it. The server takes a change only if the slot still has what
 * Java knew. Otherwise its item comes back and replaces the one of the plugin.
 */
final class Mirror {

    private static final Logger LOGGER = Logger.getLogger("PatchBukkit");
    private static final int NO_SLOT = -1;

    /** Only in the first message, the server remembers it. */
    private final Place place;
    final long id;
    /** What the plugins see and change. */
    private final ItemStack[] live;
    /** What the server has, as far as Java knows. */
    private final ItemStack[] known;
    private final Selection selection;
    private int knownSelected = NO_SLOT;
    private boolean used;
    private boolean open;
    private boolean gone;
    private boolean failed;
    private long epoch = -1;

    /** The held slot of a player is a plain number in Minecraft's inventory. */
    interface Selection {
        int get();

        void set(int slot);
    }

    Mirror(long id, Place place, int size, Selection selection) {
        this.id = id;
        this.place = place;
        this.selection = selection;
        live = new ItemStack[size];
        known = new ItemStack[size];
        Arrays.fill(live, ItemStack.EMPTY);
        Arrays.fill(known, ItemStack.EMPTY);
    }

    /** For an inventory that only Java had so far. Its items go to the server with the first message. */
    synchronized void start(List<ItemStack> items) {
        for (int slot = 0; slot < live.length; slot++) {
            live[slot] = items.get(slot);
        }
    }

    /** The server takes the items away from here. */
    synchronized void finish() {
        flush();
        gone = true;
        Arrays.fill(live, ItemStack.EMPTY);
        Arrays.fill(known, ItemStack.EMPTY);
    }

    int size() {
        return live.length;
    }

    synchronized ItemStack get(int slot) {
        refresh();
        return live[slot];
    }

    synchronized ItemStack set(int slot, ItemStack stack) {
        refresh();
        ItemStack old = live[slot];
        live[slot] = stack;
        Mirrors.changed(this);
        return old;
    }

    /** Asks the server if anything can have changed since the last time. */
    synchronized void refresh() {
        if (!used) {
            used = true;
            Mirrors.use(this);
        }
        long now = Mirrors.epoch();
        if (epoch != now && !gone) {
            exchange();
            // The answer is from before anything that begins from now on.
            epoch = now;
        }
    }

    synchronized void unused() {
        used = false;
    }

    /** Tells the server what plugins changed. */
    synchronized void flush() {
        if (open && !gone && isChanged()) exchange();
    }

    private boolean isChanged() {
        if (selection != null && selection.get() != knownSelected) return true;
        for (int slot = 0; slot < live.length; slot++) {
            if (!same(live[slot], known[slot])) return true;
        }
        return false;
    }

    private void exchange() {
        ExchangeRequest.Builder request = ExchangeRequest.newBuilder().setMirror(id);
        if (!open) request.setOpen(place);
        for (int slot = 0; slot < live.length; slot++) {
            if (!same(live[slot], known[slot])) {
                try {
                    request.addChanged(Slot.newBuilder().setSlot(slot).setItem(Convert.item(live[slot])));
                } catch (RuntimeException e) {
                    LOGGER.log(Level.WARNING, "A plugin made an item that Minecraft can't save. The slot stays as it was", e);
                    live[slot] = known[slot].copy();
                }
            }
        }
        if (open && selection != null && selection.get() != knownSelected) request.setSelected(selection.get());

        ExchangeResponse answer;
        try {
            answer = InventoryCalls.exchange(request.build());
        } catch (NativeCallException e) {
            // What the plugins changed stays here and is sent with the next try.
            if (!failed) LOGGER.log(Level.WARNING, "An inventory could not be read. This is logged once for each", e);
            failed = true;
            return;
        }
        failed = false;
        if (answer.getGone()) {
            gone = true;
            Mirrors.gone(this, place);
            return;
        }
        open = true;
        for (Slot sent : request.getChangedList()) {
            known[sent.getSlot()] = live[sent.getSlot()].copy();
        }
        for (Slot changed : answer.getChangedList()) {
            if (changed.getSlot() < live.length) receive(changed.getSlot(), Convert.item(changed.getItem()));
        }
        if (selection != null) {
            knownSelected = answer.getSelected();
            selection.set(knownSelected);
        }
        if (request.getChangedCount() > 0) Mirrors.wrote(place);
    }

    private void receive(int slot, ItemStack stack) {
        ItemStack old = live[slot];
        // A plugin that still has the stack sees it shrink or wear off, as in Paper.
        if (!old.isEmpty() && !stack.isEmpty() && old.is(stack.getItem())) {
            old.restorePatch(stack.getComponentsPatch());
            old.setCount(stack.getCount());
        } else {
            live[slot] = stack;
        }
        known[slot] = stack.copy();
    }

    static boolean same(ItemStack a, ItemStack b) {
        return a == b || (a.isEmpty() && b.isEmpty()) || ItemStack.matches(a, b);
    }
}
