use super::BlockEntity;
use crate::containment::IgnorePoison;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_util::math::position::BlockPos;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

const REWARDED_PLAYERS_TAG: &str = "rewarded_players";
/// Vanilla `VaultServerData.MAX_REWARD_PLAYERS`
const MAX_REWARD_PLAYERS: usize = 128;

pub struct VaultBlockEntity {
    pub position: BlockPos,
    pub config: Mutex<Option<NbtCompound>>,
    pub server_data: Mutex<Option<NbtCompound>>,
    pub shared_data: Mutex<Option<NbtCompound>>,
    /// The oldest first.
    pub rewarded_players: Mutex<Vec<Uuid>>,
    dirty: AtomicBool,
}

impl BlockEntity for VaultBlockEntity {
    fn resource_location(&self) -> &'static str {
        Self::ID
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn from_nbt(nbt: &pumpkin_nbt::compound::NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized,
    {
        Self {
            position,
            config: Mutex::new(nbt.get_compound("config").cloned()),
            server_data: Mutex::new(nbt.get_compound("server_data").cloned()),
            shared_data: Mutex::new(nbt.get_compound("shared_data").cloned()),
            rewarded_players: Mutex::new(
                nbt.get_compound("server_data")
                    .and_then(|data| data.get_list(REWARDED_PLAYERS_TAG))
                    .unwrap_or_default()
                    .iter()
                    .filter_map(NbtTag::extract_uuid)
                    .collect(),
            ),
            dirty: AtomicBool::new(false),
        }
    }

    fn write_nbt(&self, nbt: &mut NbtCompound) {
        if let Ok(cfg) = self.config.lock().ignore_poison()
            && let Some(cfg) = cfg.as_ref()
        {
            nbt.put_compound("config", cfg.clone());
        }
        let server_data = self.server_data.lock().ignore_poison();
        let mut server_data = server_data.ok().and_then(|data| data.clone());
        if let Ok(players) = self.rewarded_players.lock().ignore_poison()
            && !players.is_empty()
        {
            server_data.get_or_insert_default().put_list(
                REWARDED_PLAYERS_TAG,
                players.iter().copied().map(NbtTag::uuid).collect(),
            );
        }
        if let Some(data) = server_data {
            nbt.put_compound("server_data", data);
        }
        if let Ok(shared) = self.shared_data.lock().ignore_poison()
            && let Some(shared) = shared.as_ref()
        {
            nbt.put_compound("shared_data", shared.clone());
        }
    }

    fn chunk_data_nbt(&self) -> Option<NbtCompound> {
        let mut nbt = NbtCompound::new();
        if let Ok(shared) = self.shared_data.try_lock().ignore_poison()
            && let Some(ref shared) = *shared
        {
            nbt.put_compound("shared_data", shared.clone());
        }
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

impl VaultBlockEntity {
    pub const ID: &'static str = "minecraft:vault";

    #[must_use]
    pub const fn new(position: BlockPos) -> Self {
        Self {
            position,
            config: Mutex::new(None),
            server_data: Mutex::new(None),
            shared_data: Mutex::new(None),
            rewarded_players: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn has_rewarded(&self, player_id: &Uuid) -> bool {
        self.rewarded_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(player_id)
    }

    /// Vanilla `VaultServerData.addToRewardedPlayers`
    pub fn mark_rewarded(&self, player_id: Uuid) {
        let mut players = self
            .rewarded_players
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if players.contains(&player_id) {
            return;
        }
        players.push(player_id);
        if players.len() > MAX_REWARD_PLAYERS {
            players.remove(0);
        }
        self.dirty.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vault_remembers_who_opened_it() {
        let player = Uuid::from_u128;
        let mut data = NbtCompound::new();
        data.put_long("state_updating_resumes_at", 7);
        data.put_list(REWARDED_PLAYERS_TAG, vec![NbtTag::uuid(player(1))]);
        let mut nbt = NbtCompound::new();
        nbt.put_compound("server_data", data);
        let pos = BlockPos::new(0, 64, 0);

        let vault = VaultBlockEntity::from_nbt(&nbt, pos);
        assert!(vault.has_rewarded(&player(1)));
        assert!(!vault.is_dirty());
        for id in 2..=MAX_REWARD_PLAYERS as u128 + 1 {
            vault.mark_rewarded(player(id));
        }
        assert!(vault.is_dirty());

        let mut saved = NbtCompound::new();
        vault.write_nbt(&mut saved);
        let data = saved.get_compound("server_data").unwrap();
        assert_eq!(data.get_long("state_updating_resumes_at"), Some(7));
        let vault = VaultBlockEntity::from_nbt(&saved, pos);
        assert!(!vault.has_rewarded(&player(1)));
        assert!(vault.has_rewarded(&player(2)));
        assert!(vault.has_rewarded(&player(MAX_REWARD_PLAYERS as u128 + 1)));
    }
}
