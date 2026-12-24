package org.patchbukkit.events;

import io.papermc.paper.event.player.PlayerOpenSignEvent;
import com.google.protobuf.ByteString;
import java.util.ArrayList;
import java.util.List;
import java.util.stream.Collectors;
import net.kyori.adventure.text.Component;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import org.bukkit.ExplosionResult;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.block.Sign;
import org.bukkit.block.sign.Side;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.block.CraftBlock;
import org.bukkit.craftbukkit.block.CraftBlockState;
import org.bukkit.craftbukkit.block.CraftBlockStates;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Item;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockBurnEvent;
import org.bukkit.event.block.BlockDamageEvent;
import org.bukkit.event.block.BlockDispenseArmorEvent;
import org.bukkit.event.block.BlockDispenseEvent;
import org.bukkit.event.block.BlockDropItemEvent;
import org.bukkit.event.block.BlockExpEvent;
import org.bukkit.event.block.BlockExplodeEvent;
import org.bukkit.event.block.BlockFertilizeEvent;
import org.bukkit.event.block.BlockFadeEvent;
import org.bukkit.event.block.BlockFormEvent;
import org.bukkit.event.block.BlockFromToEvent;
import org.bukkit.event.block.BlockIgniteEvent;
import org.bukkit.event.block.BlockIgniteEvent.IgniteCause;
import org.bukkit.event.block.BlockPhysicsEvent;
import org.bukkit.event.block.BlockPistonExtendEvent;
import org.bukkit.event.block.BlockPistonRetractEvent;
import org.bukkit.event.block.BlockMultiPlaceEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.block.BlockRedstoneEvent;
import org.bukkit.event.block.BlockSpreadEvent;
import org.bukkit.event.block.CauldronLevelChangeEvent;
import org.bukkit.event.block.CauldronLevelChangeEvent.ChangeReason;
import org.bukkit.event.block.EntityBlockFormEvent;
import org.bukkit.event.block.LeavesDecayEvent;
import org.bukkit.event.block.SignChangeEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.event.player.PlayerBucketEmptyEvent;
import org.bukkit.event.player.PlayerBucketFillEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;
import org.patchbukkit.bootstrap.ShadowEntities;
import org.patchbukkit.world.ShadowBlockEntities;
import org.patchbukkit.bridge.BridgeUtils;
import org.patchbukkit.bridge.Convert;
import patchbukkit.common.Vec3;
import patchbukkit.events.BlockAt;
import patchbukkit.events.EntityAt;
import patchbukkit.events.Event;

/** Events of blocks, and of what players and explosions do with them. src/events/block.rs is the other half. */
final class BlockEvents {

    private BlockEvents() {}

    static Fired build(Event event) {
        return switch (event.getDataCase()) {
            case BLOCK_BREAK -> blockBreak(event.getBlockBreak());
            case BLOCK_BURN -> new Fired(new BlockBurnEvent(
                block(event.getBlockBurn().getBlock()), block(event.getBlockBurn().getIgniting())));
            case BLOCK_DAMAGE -> damage(event.getBlockDamage());
            case BLOCK_DISPENSE -> dispense(event.getBlockDispense());
            case BLOCK_DISPENSE_ARMOR -> dispenseArmor(event.getBlockDispenseArmor());
            case BLOCK_DROP_ITEM -> dropItems(event.getBlockDropItem());
            case BLOCK_REDSTONE -> redstone(event.getBlockRedstone());
            case BLOCK_EXP -> experience(event.getBlockExp());
            case BLOCK_EXPLODE -> blockExplode(event.getBlockExplode());
            case BLOCK_FADE -> fade(event.getBlockFade());
            case BLOCK_FERTILIZE -> fertilize(event.getBlockFertilize());
            case BLOCK_FORM -> form(event.getBlockForm());
            case BLOCK_FROM_TO -> new Fired(new BlockFromToEvent(
                block(event.getBlockFromTo().getBlock()), block(event.getBlockFromTo().getTo())));
            case BLOCK_IGNITE -> ignite(event.getBlockIgnite());
            case BLOCK_PISTON_EXTEND -> new Fired(new BlockPistonExtendEvent(
                block(event.getBlockPistonExtend().getBlock()),
                blocks(event.getBlockPistonExtend().getBlocksList()),
                face(event.getBlockPistonExtend().getFacing())));
            case BLOCK_PISTON_RETRACT -> retract(event.getBlockPistonRetract());
            case BLOCK_PHYSICS -> physics(event.getBlockPhysics());
            case BLOCK_PLACE -> place(event.getBlockPlace());
            case BLOCK_SPREAD -> spread(event.getBlockSpread());
            case CAULDRON_LEVEL_CHANGE -> cauldron(event.getCauldronLevelChange());
            case ENTITY_BLOCK_FORM -> entityForm(event.getEntityBlockForm());
            case ENTITY_EXPLODE -> entityExplode(event.getEntityExplode());
            case LEAVES_DECAY -> new Fired(new LeavesDecayEvent(block(event.getLeavesDecay().getBlock())));
            case PLAYER_BUCKET_EMPTY -> bucketEmpty(event.getPlayerBucketEmpty());
            case PLAYER_BUCKET_FILL -> bucketFill(event.getPlayerBucketFill());
            case PLAYER_OPEN_SIGN -> openSign(event.getPlayerOpenSign());
            case SIGN_CHANGE -> signChange(event.getSignChange());
            default -> null;
        };
    }

    private static Fired blockBreak(patchbukkit.events.BlockBreakEvent data) {
        BlockBreakEvent event = new BlockBreakEvent(
            Convert.world(data.getWorldUuid()).getBlockAt(data.getX(), data.getY(), data.getZ()),
            Convert.player(data.getPlayerUuid())
        );
        event.setExpToDrop(data.getExp());
        event.setDropItems(data.getDrop());
        return new Fired(event, answer -> answer.setBlockBreak(data.toBuilder()
            .setExp(event.getExpToDrop())
            .setDrop(event.isDropItems())));
    }

    private static Fired place(patchbukkit.events.BlockPlaceEvent data) {
        Block placed = block(data.getBlock());
        BlockState replaced = state(placed, data.getReplacedState());
        BlockPlaceEvent event = data.hasSecond()
            ? new BlockMultiPlaceEvent(
                List.of(replaced, state(block(data.getSecond()), data.getSecondReplacedState())),
                block(data.getAgainst()),
                item(data.getItem()),
                Convert.player(data.getPlayerUuid()),
                data.getCanBuild(),
                hand(data.getOffHand()))
            : new BlockPlaceEvent(
                placed,
                replaced,
                block(data.getAgainst()),
                item(data.getItem()),
                Convert.player(data.getPlayerUuid()),
                data.getCanBuild(),
                hand(data.getOffHand()));
        return new Fired(event, answer -> answer.setBlockPlace(data.toBuilder().setCanBuild(event.canBuild())));
    }

    private static Fired damage(patchbukkit.events.BlockDamageEvent data) {
        BlockDamageEvent event = new BlockDamageEvent(
            Convert.player(data.getPlayerUuid()),
            block(data.getBlock()),
            face(data.getFace()),
            item(data.getItem()),
            data.getInstaBreak()
        );
        return new Fired(event, answer -> answer.setBlockDamage(data.toBuilder().setInstaBreak(event.getInstaBreak())));
    }

    private static Fired dropItems(patchbukkit.events.BlockDropItemEvent data) {
        Block block = block(data.getBlock());
        ServerLevel level = ((CraftWorld) block.getWorld()).getHandle();
        List<Item> drops = new ArrayList<>(data.getItemsCount());
        for (int i = 0; i < data.getItemsCount(); i++) {
            // Another plugin of the server may have added items without a place.
            Vec3 at = i < data.getPositionsCount() ? data.getPositions(i) : Vec3.newBuilder()
                .setX(block.getX() + 0.5).setY(block.getY() + 0.5).setZ(block.getZ() + 0.5).build();
            ItemEntity drop = new ItemEntity(level, at.getX(), at.getY(), at.getZ(), Convert.item(data.getItems(i)));
            drop.setDefaultPickUpDelay();
            drops.add((Item) drop.getBukkitEntity());
        }
        List<Item> changed = new ArrayList<>(drops);
        BlockDropItemEvent event = new BlockDropItemEvent(
            block, state(block, data.getBrokenState(), data.getBrokenEntity()), Convert.player(data.getPlayerUuid()), changed);
        return new Fired(event, answer -> {
            // A plugin may have put items in that lie there already.
            List<Item> added = changed.stream().filter(item -> !drops.contains(item)).toList();
            if (event.isCancelled()) {
                added.stream().filter(Item::isValid).forEach(Item::remove);
                return;
            }
            patchbukkit.events.BlockDropItemEvent.Builder left = data.toBuilder().clearItems();
            for (Item drop : drops) {
                left.addItems(Convert.item(changed.contains(drop) && !drop.isDead()
                    ? CraftItemStack.asNMSCopy(drop.getItemStack()) : net.minecraft.world.item.ItemStack.EMPTY));
            }
            for (Item item : added) {
                if (!item.isValid() && !item.isDead()) left.addItems(Convert.item(CraftItemStack.asNMSCopy(item.getItemStack())));
            }
            answer.setBlockDropItem(left);
        });
    }

    private static Fired redstone(patchbukkit.events.BlockRedstoneEvent data) {
        BlockRedstoneEvent event = new BlockRedstoneEvent(block(data.getBlock()), data.getOldCurrent(), data.getNewCurrent());
        return new Fired(event, answer -> answer.setBlockRedstone(data.toBuilder().setNewCurrent(event.getNewCurrent())));
    }

    private static Fired experience(patchbukkit.events.BlockExpEvent data) {
        BlockExpEvent event = new BlockExpEvent(block(data.getBlock()), data.getExp());
        return new Fired(event, answer -> answer.setBlockExp(data.toBuilder().setExp(event.getExpToDrop())));
    }

    private static Fired dispenseArmor(patchbukkit.events.BlockDispenseArmorEvent data) {
        BlockDispenseArmorEvent event = new BlockDispenseArmorEvent(
            block(data.getBlock()), item(data.getItem()), (org.bukkit.entity.LivingEntity) entity(data.getTarget()));
        ItemStack before = event.getItem();
        return new Fired(event, answer -> {
            patchbukkit.events.BlockDispenseArmorEvent.Builder changed = data.toBuilder();
            if (!event.getItem().equals(before)) {
                changed.setItem(Convert.item(CraftItemStack.asNMSCopy(event.getItem())));
            }
            answer.setBlockDispenseArmor(changed);
        });
    }

    private static Fired dispense(patchbukkit.events.BlockDispenseEvent data) {
        Vec3 velocity = data.getVelocity();
        BlockDispenseEvent event = new BlockDispenseEvent(
            block(data.getBlock()),
            item(data.getItem()),
            new Vector(velocity.getX(), velocity.getY(), velocity.getZ())
        );
        ItemStack before = event.getItem();
        return new Fired(event, answer -> {
            patchbukkit.events.BlockDispenseEvent.Builder changed = data.toBuilder();
            if (!event.getItem().equals(before)) {
                changed.setItem(Convert.item(CraftItemStack.asNMSCopy(event.getItem())));
            }
            Vector after = event.getVelocity();
            changed.setVelocity(Vec3.newBuilder().setX(after.getX()).setY(after.getY()).setZ(after.getZ()));
            answer.setBlockDispense(changed);
        });
    }

    /** A piston that takes blocks along pulls them the other way, and one that takes none has the way it faces. */
    private static Fired retract(patchbukkit.events.BlockPistonRetractEvent data) {
        BlockFace facing = face(data.getFacing());
        return new Fired(new BlockPistonRetractEvent(
            block(data.getBlock()),
            blocks(data.getBlocksList()),
            data.getBlocksCount() == 0 ? facing : facing.getOppositeFace()
        ));
    }

    private static Fired blockExplode(patchbukkit.events.BlockExplodeEvent data) {
        Block center = block(data.getBlock());
        BlockExplodeEvent event = new BlockExplodeEvent(
            center,
            data.hasExplodedState() ? state(center, data.getExplodedState()) : center.getState(),
            blocks(data.getBlocksList()),
            data.getYieldRate(),
            ExplosionResult.valueOf(data.getResult().name())
        );
        return new Fired(event, answer -> answer.setBlockExplode(data.toBuilder()
            .setYieldRate(event.getYield())
            .clearBlocks()
            .addAllBlocks(positions(event.blockList()))));
    }

    private static Fired entityExplode(patchbukkit.events.EntityExplodeEvent data) {
        Vec3 position = data.getPosition();
        EntityExplodeEvent event = new EntityExplodeEvent(
            data.hasEntity() ? entity(data.getEntity()) : entity(EntityAt.newBuilder()
            .setId(data.getEntityId())
            .setUuid(data.getEntityUuid())
            .setType(data.getEntityType())
            .setWorldUuid(data.getWorldUuid())
            .setPosition(data.getPosition())
            .build()),
            new Location(Convert.world(data.getWorldUuid()), position.getX(), position.getY(), position.getZ()),
            blocks(data.getBlocksList()),
            data.getYieldRate(),
            ExplosionResult.valueOf(data.getResult().name())
        );
        return new Fired(event, answer -> answer.setEntityExplode(data.toBuilder()
            .setYieldRate(event.getYield())
            .clearBlocks()
            .addAllBlocks(positions(event.blockList()))));
    }

    private static Fired physics(patchbukkit.events.BlockPhysicsEvent data) {
        return new Fired(new BlockPhysicsEvent(
            block(data.getBlock()),
            net.minecraft.world.level.block.Block.stateById(data.getState()).asBlockData(),
            block(data.getSource())));
    }

    private static Fired fertilize(patchbukkit.events.BlockFertilizeEvent data) {
        List<BlockState> grown = new ArrayList<>();
        for (int index = 0; index < data.getChangedCount(); index++) {
            grown.add(state(block(data.getChanged(index)), data.getStates(index)));
        }
        List<BlockState> shown = List.copyOf(grown);
        return new Fired(new BlockFertilizeEvent(
            block(data.getBlock()), data.hasPlayerUuid() ? Convert.player(data.getPlayerUuid()) : null, grown),
            answer -> {
                patchbukkit.events.BlockFertilizeEvent.Builder left = data.toBuilder().clearChanged().clearStates();
                for (int index = 0; index < data.getChangedCount(); index++) {
                    BlockState state = shown.get(index);
                    if (grown.contains(state)) left.addChanged(data.getChanged(index)).addStates(id(state));
                }
                answer.setBlockFertilize(left);
            });
    }

    private static Fired form(patchbukkit.events.BlockFormEvent data) {
        Block block = block(data.getBlock());
        BlockState formed = state(block, data.getNewState());
        return new Fired(new BlockFormEvent(block, formed),
            answer -> answer.setBlockForm(data.toBuilder().setNewState(id(formed))));
    }

    private static Fired spread(patchbukkit.events.BlockSpreadEvent data) {
        Block block = block(data.getBlock());
        BlockState formed = state(block, data.getNewState());
        return new Fired(new BlockSpreadEvent(block, block(data.getSource()), formed),
            answer -> answer.setBlockSpread(data.toBuilder().setNewState(id(formed))));
    }

    private static Fired fade(patchbukkit.events.BlockFadeEvent data) {
        Block block = block(data.getBlock());
        return new Fired(new BlockFadeEvent(block, state(block, data.getNewState())));
    }

    private static Fired ignite(patchbukkit.events.BlockIgniteEvent data) {
        IgniteCause cause = IgniteCause.valueOf(data.getCause());
        if (data.hasIgnitingBlock()) {
            return new Fired(new BlockIgniteEvent(block(data.getBlock()), cause, block(data.getIgnitingBlock())));
        }
        Entity entity = data.hasIgnitingEntity() ? entity(data.getIgnitingEntity()) : null;
        return new Fired(new BlockIgniteEvent(block(data.getBlock()), cause, entity));
    }

    private static Fired entityForm(patchbukkit.events.EntityBlockFormEvent data) {
        Block block = block(data.getBlock());
        BlockState formed = state(block, data.getNewState());
        return new Fired(new EntityBlockFormEvent(entity(data.getEntity()), block, formed),
            answer -> answer.setEntityBlockForm(data.toBuilder().setNewState(id(formed))));
    }

    private static Fired cauldron(patchbukkit.events.CauldronLevelChangeEvent data) {
        Block block = block(data.getBlock());
        BlockState changed = state(block, data.getNewState());
        return new Fired(
            new CauldronLevelChangeEvent(
                block,
                data.hasEntity() ? entity(data.getEntity()) : null,
                ChangeReason.valueOf(data.getReason()),
                changed
            ),
            answer -> answer.setCauldronLevelChange(data.toBuilder().setNewState(id(changed)))
        );
    }

    private static Fired bucketEmpty(patchbukkit.events.PlayerBucketEmptyEvent data) {
        return new Fired(new PlayerBucketEmptyEvent(
            Convert.player(data.getPlayerUuid()),
            block(data.getBlock()),
            block(data.getClicked()),
            face(data.getFace()),
            material(data.getBucket()),
            ItemStack.of(Material.BUCKET),
            hand(data.getOffHand())
        ));
    }

    private static Fired bucketFill(patchbukkit.events.PlayerBucketFillEvent data) {
        return new Fired(new PlayerBucketFillEvent(
            Convert.player(data.getPlayerUuid()),
            block(data.getBlock()),
            block(data.getClicked()),
            face(data.getFace()),
            Material.BUCKET,
            ItemStack.of(material(data.getFilledBucket())),
            hand(data.getOffHand())
        ));
    }

    private static Fired openSign(patchbukkit.events.PlayerOpenSignEvent data) {
        if (!(block(data.getBlock()).getState(false) instanceof Sign sign)) {
            throw new IllegalStateException("There is no sign");
        }
        return new Fired(new PlayerOpenSignEvent(
            Convert.player(data.getPlayerUuid()),
            sign,
            data.getFront() ? Side.FRONT : Side.BACK,
            PlayerOpenSignEvent.Cause.valueOf(data.getCause())
        ));
    }

    private static Fired signChange(patchbukkit.events.SignChangeEvent data) {
        List<Component> lines = data.getLinesList().stream()
            .<Component>map(Component::text)
            .collect(Collectors.toList());
        SignChangeEvent event = new SignChangeEvent(
            block(data.getBlock()),
            Convert.player(data.getPlayerUuid()),
            new ArrayList<>(lines),
            data.getFront() ? Side.FRONT : Side.BACK
        );
        return new Fired(event, answer -> {
            patchbukkit.events.SignChangeEvent.Builder changed = data.toBuilder();
            for (int line = 0; line < lines.size(); line++) {
                Component text = event.line(line);
                if (!lines.get(line).equals(text)) {
                    changed.putFormatted(line, Convert.json(text == null ? Component.empty() : text));
                }
            }
            answer.setSignChange(changed);
        });
    }

    static Block block(BlockAt at) {
        return Convert.world(at.getWorld()).getBlockAt(at.getX(), at.getY(), at.getZ());
    }

    private static List<Block> blocks(List<BlockAt> list) {
        return list.stream().map(BlockEvents::block).collect(Collectors.toCollection(ArrayList::new));
    }

    private static List<BlockAt> positions(List<Block> blocks) {
        return blocks.stream()
            .map(block -> BlockAt.newBuilder()
                .setWorld(BridgeUtils.convertUuid(block.getWorld().getUID()))
                .setX(block.getX())
                .setY(block.getY())
                .setZ(block.getZ())
                .build())
            .toList();
    }

    /** The state that {@code id} stands for, at this block. The block itself can be another one. */
    static BlockState state(Block block, int id) {
        return state(block, id, ByteString.EMPTY);
    }

    private static BlockState state(Block block, int id, ByteString saved) {
        CraftWorld world = (CraftWorld) block.getWorld();
        BlockPos pos = new BlockPos(block.getX(), block.getY(), block.getZ());
        var state = net.minecraft.world.level.block.Block.stateById(id);
        BlockEntity entity = null;
        if (state.getBlock() instanceof EntityBlock kind) {
            if (!saved.isEmpty()) {
                entity = BlockEntity.loadStatic(pos, state, ShadowBlockEntities.read(saved), world.getHandle().registryAccess());
            }
            if (entity == null && (entity = kind.newBlockEntity(pos, state)) != null) entity.setLevel(world.getHandle());
        }
        return CraftBlockStates.getBlockState(world, pos, state, entity);
    }

    static int id(BlockState state) {
        return net.minecraft.world.level.block.Block.getId(((CraftBlockState) state).getHandle());
    }

    static BlockFace face(int side) {
        return CraftBlock.notchToBlockFace(Direction.from3DDataValue(side));
    }

    static EquipmentSlot hand(boolean offHand) {
        return offHand ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
    }

    static ItemStack item(patchbukkit.itemstack.ItemStack item) {
        return CraftItemStack.asBukkitMirror(Convert.item(item));
    }

    private static Material material(String key) {
        Material material = Material.matchMaterial(key);
        if (material == null) throw new IllegalArgumentException("Java has no item " + key);
        return material;
    }

    static Entity entity(patchbukkit.entity.EntityState state) {
        return ShadowEntities.of(state).getBukkitEntity();
    }

    /** The entity, or one that is like it: it may be gone already, or not in Java's world yet. */
    private static Entity entity(EntityAt data) {
        if (data.getType().equals("player")) return Convert.player(data.getUuid());
        Entity known = ShadowEntities.named(data.getId());
        if (known != null) return known;
        ServerLevel level = ((CraftWorld) Convert.world(data.getWorldUuid())).getHandle();
        net.minecraft.world.entity.Entity mirrored = level.getEntity(data.getId());
        if (mirrored != null) return mirrored.getBukkitEntity();
        net.minecraft.world.entity.Entity entity = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(data.getType()))
            .create(level, EntitySpawnReason.LOAD);
        if (entity == null) throw new IllegalStateException("Java can't create a " + data.getType());
        entity.setId(data.getId());
        entity.setUUID(BridgeUtils.convertUuid(data.getUuid()));
        entity.setPos(data.getPosition().getX(), data.getPosition().getY(), data.getPosition().getZ());
        return entity.getBukkitEntity();
    }
}
