use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use pumpkin_data::BlockId;
use pumpkin_data::attributes::Attributes;
use pumpkin_data::block_properties::{VaultLikeProperties, VaultState};
use pumpkin_data::entity::EntityType;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::sound::{Sound, SoundCategory};
use pumpkin_data::statistic::StatisticCategory;
use pumpkin_data::world::WorldEvent;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_util::GameMode;
use pumpkin_util::math::{position::BlockPos, vector3::Vector3};
use pumpkin_world::world::BlockFlags;
use rand::RngExt;
use rand::seq::IndexedRandom;
use uuid::Uuid;

use super::BlockEntity;
use crate::entity::{Entity, EntityBase, item::ItemEntity, player::Player};
use crate::plugin::api::events::block::block_dispense_loot::BlockDispenseLootEvent;
use crate::plugin::api::events::block::vault_display_item::VaultDisplayItemEvent;
use crate::world::World;
use crate::world::entities::entity_limits::{Exemption, ExemptionScope};
use crate::world::loot::{LootContextParameters, generate_loot_from_handle};

const CONFIG_TAG: &str = "config";
const SERVER_DATA_TAG: &str = "server_data";
const SHARED_DATA_TAG: &str = "shared_data";
const REWARDED_PLAYERS_TAG: &str = "rewarded_players";
const RESUMES_AT_TAG: &str = "state_updating_resumes_at";
const ITEMS_TO_EJECT_TAG: &str = "items_to_eject";
const TOTAL_EJECTIONS_TAG: &str = "total_ejections_needed";
const DISPLAY_ITEM_TAG: &str = "display_item";
const CONNECTED_PLAYERS_TAG: &str = "connected_players";
const PARTICLES_RANGE_TAG: &str = "connected_particles_range";

/// Vanilla `VaultServerData.MAX_REWARD_PLAYERS`
const MAX_REWARD_PLAYERS: usize = 128;
const DEFAULT_LOOT_TABLE: &str = "minecraft:chests/trial_chambers/reward";
const DEFAULT_ACTIVATION_RANGE: f64 = 4.0;
const DEFAULT_DEACTIVATION_RANGE: f64 = 4.5;

const UNLOCKING_DELAY_TICKS: i64 = 14;
const DISPLAY_CYCLE_TICK_RATE: i64 = 20;
const INSERT_FAIL_SOUND_BUFFER_TICKS: i64 = 15;
const UPDATE_CONNECTED_PLAYERS_TICK_RATE: i64 = 20;
/// Vanilla has three delays around the ejected items, all of the same length.
const EJECTION_DELAY_TICKS: i64 = 20;

/// Vanilla `VaultConfig`
struct VaultConfig {
    loot_table: String,
    override_loot_table_to_display: Option<String>,
    activation_range: f64,
    deactivation_range: f64,
    key_item: ItemStack,
}

impl VaultConfig {
    fn from_nbt(nbt: Option<&NbtCompound>) -> Self {
        let range = |name, default| {
            let range = nbt.and_then(|nbt| nbt.get(name)?.as_numeric_double());
            range.unwrap_or(default)
        };
        let activation_range = range("activation_range", DEFAULT_ACTIVATION_RANGE);
        let deactivation_range = range("deactivation_range", DEFAULT_DEACTIVATION_RANGE);
        if nbt.is_some() && activation_range > deactivation_range {
            return Self::from_nbt(None);
        }
        let text = |name| nbt.and_then(|nbt| nbt.get_string(name)).map(str::to_owned);
        // Only a vault without any config takes trial keys by itself.
        let key_item = nbt.map_or_else(
            || Some(ItemStack::new(1, &Item::TRIAL_KEY)),
            |nbt| ItemStack::read_item_stack(nbt.get_compound("key_item")?),
        );
        Self {
            loot_table: text("loot_table").unwrap_or_else(|| DEFAULT_LOOT_TABLE.to_owned()),
            override_loot_table_to_display: text("override_loot_table_to_display"),
            activation_range,
            deactivation_range,
            key_item: key_item.unwrap_or_else(|| ItemStack::EMPTY.clone()),
        }
    }
}

/// Vanilla `VaultServerData` and `VaultSharedData`
struct VaultData {
    /// The oldest first.
    rewarded_players: Vec<Uuid>,
    state_updating_resumes_at: i64,
    /// The last one leaves first.
    items_to_eject: Vec<ItemStack>,
    total_ejections_needed: i32,
    last_insert_fail: i64,
    display_item: ItemStack,
    connected_players: Vec<Uuid>,
    connected_particles_range: f64,
    /// Whether the clients have to hear of the shared part.
    shared_changed: bool,
}

impl VaultData {
    fn from_nbt(nbt: &NbtCompound) -> Self {
        fn uuids(nbt: Option<&NbtCompound>, name: &str) -> Vec<Uuid> {
            let list = nbt.and_then(|nbt| nbt.get_list(name)).unwrap_or_default();
            list.iter().filter_map(NbtTag::extract_uuid).collect()
        }

        let server = nbt.get_compound(SERVER_DATA_TAG);
        let shared = nbt.get_compound(SHARED_DATA_TAG);
        let items = server.and_then(|data| data.get_list(ITEMS_TO_EJECT_TAG));
        Self {
            rewarded_players: uuids(server, REWARDED_PLAYERS_TAG),
            state_updating_resumes_at: server
                .and_then(|data| data.get_long(RESUMES_AT_TAG))
                .unwrap_or(0),
            items_to_eject: items
                .unwrap_or_default()
                .iter()
                .filter_map(|item| ItemStack::read_item_stack(item.extract_compound()?))
                .collect(),
            total_ejections_needed: server
                .and_then(|data| data.get_int(TOTAL_EJECTIONS_TAG))
                .unwrap_or(0),
            last_insert_fail: 0,
            display_item: shared
                .and_then(|data| data.get_compound(DISPLAY_ITEM_TAG))
                .and_then(ItemStack::read_item_stack)
                .unwrap_or_else(|| ItemStack::EMPTY.clone()),
            connected_players: uuids(shared, CONNECTED_PLAYERS_TAG),
            connected_particles_range: shared
                .and_then(|data| data.get(PARTICLES_RANGE_TAG)?.as_numeric_double())
                .unwrap_or(DEFAULT_DEACTIVATION_RANGE),
            shared_changed: false,
        }
    }

    fn server_nbt(&self) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        if !self.rewarded_players.is_empty() {
            nbt.put_list(REWARDED_PLAYERS_TAG, uuid_list(&self.rewarded_players));
        }
        if self.state_updating_resumes_at != 0 {
            nbt.put_long(RESUMES_AT_TAG, self.state_updating_resumes_at);
        }
        if !self.items_to_eject.is_empty() {
            let items = self.items_to_eject.iter().map(item_nbt);
            nbt.put_list(ITEMS_TO_EJECT_TAG, items.map(NbtTag::Compound).collect());
        }
        if self.total_ejections_needed != 0 {
            nbt.put_int(TOTAL_EJECTIONS_TAG, self.total_ejections_needed);
        }
        nbt
    }

    fn shared_nbt(&self) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        if !self.display_item.is_empty() {
            nbt.put_compound(DISPLAY_ITEM_TAG, item_nbt(&self.display_item));
        }
        if !self.connected_players.is_empty() {
            nbt.put_list(CONNECTED_PLAYERS_TAG, uuid_list(&self.connected_players));
        }
        nbt.put_double(PARTICLES_RANGE_TAG, self.connected_particles_range);
        nbt
    }

    fn set_display_item(&mut self, item: ItemStack) {
        if !self.display_item.are_equal(&item) {
            self.display_item = item;
            self.shared_changed = true;
        }
    }

    fn next_item_to_eject(&self) -> ItemStack {
        let next = self.items_to_eject.last().cloned();
        next.unwrap_or_else(|| ItemStack::EMPTY.clone())
    }

    fn ejection_progress(&self) -> f32 {
        if self.total_ejections_needed == 1 {
            return 1.0;
        }
        let left = self.items_to_eject.len() as f32 - 1.0;
        1.0 - left / (self.total_ejections_needed as f32 - 1.0)
    }

    /// Vanilla `VaultServerData.addToRewardedPlayers`
    fn mark_rewarded(&mut self, player_id: Uuid) {
        if self.rewarded_players.contains(&player_id) {
            return;
        }
        self.rewarded_players.push(player_id);
        if self.rewarded_players.len() > MAX_REWARD_PLAYERS {
            self.rewarded_players.remove(0);
        }
    }
}

fn uuid_list(uuids: &[Uuid]) -> Vec<NbtTag> {
    uuids.iter().copied().map(NbtTag::uuid).collect()
}

fn item_nbt(item: &ItemStack) -> NbtCompound {
    item.to_nbt().unwrap_or_default()
}

pub struct VaultBlockEntity {
    pub position: BlockPos,
    /// As it was read, `config` is what counts.
    saved_config: Option<NbtCompound>,
    config: VaultConfig,
    data: Mutex<VaultData>,
    dirty: AtomicBool,
}

impl BlockEntity for VaultBlockEntity {
    fn resource_location(&self) -> &'static str {
        Self::ID
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn is_ticking(&self) -> bool {
        true
    }

    /// Vanilla `VaultBlockEntity.Server.tick`
    fn tick(&self, world: &Arc<World>) {
        let game_time = world.get_world_age();
        let cycles = world.world_age_passed(DISPLAY_CYCLE_TICK_RATE);
        let updates = game_time >= self.lock_data().state_updating_resumes_at;
        if !cycles && !updates {
            return;
        }
        let state_id = world.get_block_state_id(&self.position);
        if state_id.to_block().id != BlockId::VAULT {
            return;
        }
        let mut props = VaultLikeProperties::from_state_id(state_id);
        let state = props.vault_state;
        if cycles && state == VaultState::Active {
            self.cycle_display_item(world);
        }
        if updates {
            let next = self.next_state(world, state, game_time);
            if next != state {
                props.vault_state = next;
                self.set_state(world, state, props);
            }
        }
        self.send_changes(world);
    }

    fn from_nbt(nbt: &NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized,
    {
        let saved_config = nbt.get_compound(CONFIG_TAG).cloned();
        Self {
            position,
            config: VaultConfig::from_nbt(saved_config.as_ref()),
            saved_config,
            data: Mutex::new(VaultData::from_nbt(nbt)),
            dirty: AtomicBool::new(false),
        }
    }

    fn write_nbt(&self, nbt: &mut NbtCompound) {
        if let Some(config) = &self.saved_config {
            nbt.put_compound(CONFIG_TAG, config.clone());
        }
        let data = self.lock_data();
        nbt.put_compound(SERVER_DATA_TAG, data.server_nbt());
        nbt.put_compound(SHARED_DATA_TAG, data.shared_nbt());
    }

    fn chunk_data_nbt(&self) -> Option<NbtCompound> {
        let mut nbt = NbtCompound::new();
        nbt.put_compound(SHARED_DATA_TAG, self.lock_data().shared_nbt());
        Some(nbt)
    }

    fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Relaxed)
    }

    fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Relaxed);
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

// World calls run without the lock, because they fire events whose listeners may need the vault.
impl VaultBlockEntity {
    pub const ID: &'static str = "minecraft:vault";

    #[must_use]
    pub fn new(position: BlockPos) -> Self {
        Self::from_nbt(&NbtCompound::new(), position)
    }

    fn lock_data(&self) -> MutexGuard<'_, VaultData> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Relaxed);
    }

    fn send_changes(&self, world: &World) {
        if std::mem::take(&mut self.lock_data().shared_changed) {
            self.mark_dirty();
            if let Some(entity) = world.get_block_entity(&self.position) {
                world.update_block_entity(&entity);
            }
        }
    }

    /// Vanilla `VaultState.tickAndGetNext`
    fn next_state(&self, world: &Arc<World>, state: VaultState, game_time: i64) -> VaultState {
        match state {
            VaultState::Inactive => {
                self.state_for_players(world, self.config.activation_range, game_time)
            }
            VaultState::Active => {
                self.state_for_players(world, self.config.deactivation_range, game_time)
            }
            VaultState::Unlocking => {
                self.lock_data().state_updating_resumes_at = game_time + EJECTION_DELAY_TICKS;
                self.mark_dirty();
                VaultState::Ejecting
            }
            VaultState::Ejecting => {
                self.mark_dirty();
                let (item, progress) = {
                    let mut data = self.lock_data();
                    let progress = data.ejection_progress();
                    let item = data.items_to_eject.pop();
                    if item.is_some() {
                        let next = data.next_item_to_eject();
                        data.set_display_item(next);
                        data.state_updating_resumes_at = game_time + EJECTION_DELAY_TICKS;
                    } else {
                        data.total_ejections_needed = 0;
                    }
                    (item, progress)
                };
                let Some(item) = item else {
                    let range = self.config.deactivation_range;
                    return self.state_for_players(world, range, game_time);
                };
                self.eject_item(world, item, progress);
                VaultState::Ejecting
            }
        }
    }

    /// Vanilla `VaultState.updateStateForConnectedPlayers`
    fn state_for_players(&self, world: &World, range: f64, game_time: i64) -> VaultState {
        self.update_connected_players(world, range);
        let mut data = self.lock_data();
        // Not worth a save, unlike the delays around the items.
        data.state_updating_resumes_at = game_time + UPDATE_CONNECTED_PLAYERS_TICK_RATE;
        if data.connected_players.is_empty() {
            VaultState::Inactive
        } else {
            VaultState::Active
        }
    }

    /// Vanilla `VaultSharedData.updateConnectedPlayersWithinRange`
    fn update_connected_players(&self, world: &World, range: f64) {
        let position = self.position.to_f64();
        let in_range = |player: &Player| {
            let block = player.get_entity().block_pos.load().to_f64();
            player.gamemode.load() != GameMode::Spectator
                && block.squared_distance_to_vec(&position) < range * range
        };
        let players = world.players.load();
        let mut data = self.lock_data();
        let mut connected: Vec<Uuid> = players
            .iter()
            .filter(|player| in_range(player))
            .map(|player| player.gameprofile.id)
            .filter(|id| !data.rewarded_players.contains(id))
            .collect();
        connected.sort_unstable();
        data.connected_players.sort_unstable();
        if data.connected_players != connected {
            data.connected_players = connected;
            data.shared_changed = true;
        }
    }

    /// Vanilla `VaultBlockEntity.Server.setVaultState` with `VaultState.onTransition`
    fn set_state(&self, world: &Arc<World>, previous: VaultState, props: VaultLikeProperties) {
        let position = &self.position;
        let state_id = props.to_state_id(&pumpkin_data::Block::VAULT);
        world.set_block_state(position, state_id, BlockFlags::NOTIFY_ALL);

        let sound = |sound| world.play_block_sound(sound, SoundCategory::Blocks, *position);
        if previous == VaultState::Ejecting {
            sound(Sound::BlockVaultCloseShutter);
        }
        let ominous = i32::from(props.ominous);
        match props.vault_state {
            VaultState::Inactive => {
                let empty = ItemStack::EMPTY.clone();
                self.lock_data().set_display_item(empty);
                world.sync_world_event(WorldEvent::AnimationVaultDeactivate, *position, ominous);
            }
            VaultState::Active => {
                let shows_none = self.lock_data().display_item.is_empty();
                if shows_none {
                    self.cycle_display_item(world);
                }
                world.sync_world_event(WorldEvent::AnimationVaultActivate, *position, ominous);
            }
            VaultState::Unlocking => sound(Sound::BlockVaultInsertItem),
            VaultState::Ejecting => sound(Sound::BlockVaultOpenShutter),
        }
    }

    /// Vanilla `VaultBlockEntity.Server.cycleDisplayItemFromLootTable`
    fn cycle_display_item(&self, world: &Arc<World>) {
        let mut item = ItemStack::EMPTY.clone();
        if !self.config.key_item.is_empty() {
            let table = self.config.override_loot_table_to_display.as_ref();
            let table = table.unwrap_or(&self.config.loot_table);
            let items = self.generate_loot(world, table, LootContextParameters::default());
            if let Some(random) = items.choose(&mut rand::rng()) {
                item = random.clone();
            }
        }
        if let Some(server) = world.server.upgrade() {
            let event = VaultDisplayItemEvent::new(self.position, world.clone(), item);
            let event = server.plugin_manager.fire_blocking(&server, event);
            if event.cancelled {
                return;
            }
            item = event.item;
        }
        self.lock_data().set_display_item(item);
    }

    fn generate_loot(
        &self,
        world: &Arc<World>,
        table: &str,
        params: LootContextParameters<'_>,
    ) -> Vec<ItemStack> {
        let Some(table) = world.get_loot_table(table) else {
            return Vec::new();
        };
        let params = LootContextParameters {
            world: Some(world),
            position: Some(self.position.to_centered_f64()),
            ..params
        };
        generate_loot_from_handle(&table, rand::random(), &params)
    }

    /// Vanilla `VaultState.ejectResultItem`
    fn eject_item(&self, world: &Arc<World>, item: ItemStack, progress: f32) {
        // `Vec3.atBottomCenterOf` 1.2 above the vault, less what `spawnItem` takes for upwards
        let height = 1.2 - 0.125;
        let position = self.position.to_f64().add_raw(0.5, height, 0.5);
        let mut rng = rand::rng();
        let mut triangle = |middle: f64| {
            let spread: f64 = 0.017_227_5 * 2.0;
            spread.mul_add(rng.random::<f64>() - rng.random::<f64>(), middle)
        };
        let velocity = Vector3::new(triangle(0.0), triangle(0.2), triangle(0.0));
        let entity = Entity::new(world.clone(), position, &EntityType::ITEM);
        let item = ItemEntity::new_with_velocity(entity, item, velocity, 0);
        {
            let _exempt = ExemptionScope::enter(Exemption::Items);
            world.spawn_entity(Arc::new(item))
        };
        world.sync_world_event(WorldEvent::AnimationVaultEjectItem, self.position, 0);
        world.play_sound_fine(
            Sound::BlockVaultEjectItem,
            SoundCategory::Blocks,
            &self.position.to_centered_f64(),
            1.0,
            0.4f32.mul_add(progress, 0.8),
        );
    }

    /// Vanilla `VaultBlockEntity.Server.tryInsertKey` for an active vault
    pub fn try_insert_key(
        &self,
        world: &Arc<World>,
        mut props: VaultLikeProperties,
        player: &Arc<Player>,
        stack: &mut ItemStack,
    ) {
        let key = &self.config.key_item;
        if key.is_empty() {
            return;
        }
        if !stack.are_items_and_components_equal(key) || stack.item_count < key.item_count {
            self.play_insert_fail_sound(world, Sound::BlockVaultInsertItemFail);
            return;
        }
        let player_id = player.gameprofile.id;
        if self.has_rewarded(&player_id) {
            self.play_insert_fail_sound(world, Sound::BlockVaultRejectRewardedPlayer);
            return;
        }
        let luck = player.living_entity.get_attribute_value(&Attributes::LUCK) as f32;
        let params = LootContextParameters {
            this_entity: Some(player.as_ref() as &dyn EntityBase),
            tool: Some(stack.clone()),
            luck,
            ..Default::default()
        };
        let mut items = self.generate_loot(world, &self.config.loot_table, params);
        if let Some(server) = world.server.upgrade() {
            let event = BlockDispenseLootEvent::new(self.position, world.clone(), items);
            let event = server.plugin_manager.fire_blocking(&server, event);
            if event.cancelled {
                return;
            }
            items = event.items;
        }
        items.retain(|item| !item.is_empty());
        if items.is_empty() {
            return;
        }

        player.increment_stat(StatisticCategory::Used, i32::from(stack.item.id), 1);
        stack.decrement_unless_creative(player.gamemode.load(), key.item_count);
        let mut data = self.lock_data();
        data.total_ejections_needed = items.len() as i32;
        data.items_to_eject = items;
        let first = data.next_item_to_eject();
        data.set_display_item(first);
        data.state_updating_resumes_at = world.get_world_age() + UNLOCKING_DELAY_TICKS;
        data.mark_rewarded(player_id);
        drop(data);
        self.mark_dirty();
        let previous = props.vault_state;
        props.vault_state = VaultState::Unlocking;
        self.set_state(world, previous, props);
        self.update_connected_players(world, self.config.deactivation_range);
        self.send_changes(world);
    }

    fn play_insert_fail_sound(&self, world: &World, sound: Sound) {
        let game_time = world.get_world_age();
        let mut data = self.lock_data();
        if game_time < data.last_insert_fail + INSERT_FAIL_SOUND_BUFFER_TICKS {
            return;
        }
        data.last_insert_fail = game_time;
        drop(data);
        world.play_block_sound(sound, SoundCategory::Blocks, self.position);
    }

    pub fn has_rewarded(&self, player_id: &Uuid) -> bool {
        self.lock_data().rewarded_players.contains(player_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use pumpkin_world::chunk::ChunkData;

    const POS: BlockPos = BlockPos::new(8, 64, 8);

    fn vault(server_data: NbtCompound) -> VaultBlockEntity {
        let mut nbt = NbtCompound::new();
        nbt.put_compound(SERVER_DATA_TAG, server_data);
        VaultBlockEntity::from_nbt(&nbt, POS)
    }

    #[test]
    fn a_vault_remembers_who_opened_it() {
        let player = Uuid::from_u128;
        let mut data = NbtCompound::new();
        data.put_long(RESUMES_AT_TAG, 7);
        data.put_list(REWARDED_PLAYERS_TAG, uuid_list(&[player(1)]));
        let vault = vault(data);
        assert!(vault.has_rewarded(&player(1)));
        for id in 2..=MAX_REWARD_PLAYERS as u128 + 1 {
            vault.lock_data().mark_rewarded(player(id));
        }

        let mut saved = NbtCompound::new();
        vault.write_nbt(&mut saved);
        let data = saved.get_compound(SERVER_DATA_TAG).unwrap();
        assert_eq!(data.get_long(RESUMES_AT_TAG), Some(7));
        let vault = VaultBlockEntity::from_nbt(&saved, POS);
        assert!(!vault.has_rewarded(&player(1)));
        assert!(vault.has_rewarded(&player(2)));
        assert!(vault.has_rewarded(&player(MAX_REWARD_PLAYERS as u128 + 1)));
    }

    #[tokio::test]
    async fn a_saved_vault_goes_on_ejecting() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = test_support::world(&folder);
        let chunk = POS.chunk_position();
        let chunks = &world.level.loaded_chunks;
        chunks.insert(chunk, ChunkData::empty_sync(chunk.x, chunk.y));
        test_support::load_entities(&world, chunk);
        let block = &pumpkin_data::Block::VAULT;
        let mut props = VaultLikeProperties::default(block);
        props.vault_state = VaultState::Ejecting;
        world.set_block_state(&POS, props.to_state_id(block), BlockFlags::empty());

        let items = [&Item::DIAMOND, &Item::EMERALD].map(|item| ItemStack::new(1, item));
        let items = items.iter().map(item_nbt).map(NbtTag::Compound).collect();
        let mut data = NbtCompound::new();
        data.put_long(RESUMES_AT_TAG, 100);
        data.put_list(ITEMS_TO_EJECT_TAG, items);
        data.put_int(TOTAL_EJECTIONS_TAG, 2);
        let vault = vault(data);

        let mut left = Vec::new();
        for time in 99..=140 {
            let mut clock = world.level_time.lock().unwrap();
            clock.load_from(0, time);
            drop(clock);
            vault.tick(&world);
            left.push(vault.lock_data().items_to_eject.len());
            if time == 100 {
                let next = vault.lock_data().display_item.item.id;
                assert_eq!(next, Item::DIAMOND.id);
            }
        }
        assert_eq!(left[0], 2);
        assert_eq!(left[1..=20], [1; 20]);
        assert_eq!(left[21..], [0; 21]);
        let state = VaultLikeProperties::from_state_id(world.get_block_state_id(&POS));
        assert_eq!(state.vault_state, VaultState::Inactive);
        let entities = world.entities.load();
        let items = entities
            .iter()
            .filter_map(|entity| entity.get_item_entity());
        let dropped: Vec<_> = items.map(|item| item.stack().item.id).collect();
        assert_eq!(dropped, [Item::EMERALD.id, Item::DIAMOND.id]);
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_player_opens_a_vault_once() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&pumpkin_data::dimension::Dimension::OVERWORLD);
        let chunks = &world.level.loaded_chunks;
        chunks.insert(POS.chunk_position(), ChunkData::empty_sync(0, 0));
        let block = &pumpkin_data::Block::VAULT;
        world.set_block_state(&POS, block.default_state.id, BlockFlags::empty());
        let beside = Vector3::new(10.5, 64.0, 8.5);
        let player = server
            .spawn_simulated_player(&world, "VaultTest", beside, GameMode::Survival)
            .await?;
        let player = player.player();
        let vault = VaultBlockEntity::new(POS);
        let props = || VaultLikeProperties::from_state_id(world.get_block_state_id(&POS));
        let tick_at = |time| {
            world.level_time.lock().unwrap().load_from(0, time);
            vault.tick(&world);
            props().vault_state
        };

        assert_eq!(tick_at(1), VaultState::Active);
        assert!(!vault.lock_data().display_item.is_empty());
        let mut stack = ItemStack::new(1, &Item::STICK);
        vault.try_insert_key(&world, props(), player, &mut stack);
        assert_eq!(props().vault_state, VaultState::Active);
        let mut keys = ItemStack::new(3, &Item::TRIAL_KEY);
        vault.try_insert_key(&world, props(), player, &mut keys);
        assert_eq!((stack.item_count, keys.item_count), (1, 2));
        assert_eq!(props().vault_state, VaultState::Unlocking);
        assert_eq!(tick_at(14), VaultState::Unlocking);
        assert_eq!(tick_at(15), VaultState::Ejecting);
        for time in 16..2000 {
            tick_at(time);
        }
        assert!(vault.lock_data().items_to_eject.is_empty());
        // Nobody else is there.
        assert_eq!(props().vault_state, VaultState::Inactive);
        assert!(vault.has_rewarded(&player.gameprofile.id));
        server.shutdown().await;
        Ok(())
    }
}
