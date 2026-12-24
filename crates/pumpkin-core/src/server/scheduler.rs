use crate::server::Server;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_world::world_info::data_files::take_saved_data;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tracing::warn;

pub const SAVE_FILE: &str = "scheduled_events.dat";
const FUNCTION: &str = "minecraft:function";
const FUNCTION_TAG: &str = "minecraft:function_tag";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledFunctionEvent {
    pub id: String,
    /// In game time, which goes on after a restart.
    pub trigger_tick: u64,
    pub function_name: String,
    pub is_tag: bool,
}

/// Vanilla `TimerQueue`
fn read_events(data: &NbtCompound) -> Option<Vec<ScheduledFunctionEvent>> {
    let events = data.get_list("events")?;
    let read = |tag: &NbtTag| {
        let event = tag.extract_compound()?;
        let callback = event.get_compound("callback")?;
        let function = callback.get_string("id")?;
        let is_tag = match callback.get_string("type")? {
            FUNCTION => false,
            FUNCTION_TAG => true,
            _ => return None,
        };
        Some(ScheduledFunctionEvent {
            id: event.get_string("id")?.to_owned(),
            trigger_tick: event.get_long("trigger_time")?.max(0) as u64,
            function_name: format!("{}{function}", if is_tag { "#" } else { "" }),
            is_tag,
        })
    };
    let mut read: Vec<_> = events.iter().filter_map(read).collect();
    if read.len() < events.len() {
        let lost = events.len() - read.len();
        warn!("{lost} entries of {SAVE_FILE} can't be read and were dropped");
    }
    read.sort_by_key(|event| event.trigger_tick);
    Some(read)
}

fn write_event(event: &ScheduledFunctionEvent) -> NbtTag {
    let function = event.function_name.trim_start_matches('#');
    let kind = if event.is_tag { FUNCTION_TAG } else { FUNCTION };
    let mut callback = NbtCompound::new();
    callback.put_string("type", kind.to_owned());
    callback.put_string("id", function.to_owned());
    let mut tag = NbtCompound::new();
    tag.put_string("id", event.id.clone());
    tag.put_long("trigger_time", event.trigger_tick as i64);
    tag.put_compound("callback", callback);
    NbtTag::Compound(tag)
}

#[derive(Default)]
pub struct ScheduledFunctionQueue {
    /// By time, and those of one tick in the order in which they came.
    queue: Mutex<Vec<ScheduledFunctionEvent>>,
    /// The game time for the functions that this queue runs now, else 0.
    running_at: AtomicU64,
}

impl ScheduledFunctionQueue {
    #[must_use]
    pub fn load(world_folder: &Path) -> Self {
        let load = |folder: &Path| take_saved_data(folder, SAVE_FILE, read_events);
        // Some servers have the file in the folder of the Overworld.
        let events = load(world_folder)
            .or_else(|| load(&world_folder.join("dimensions/minecraft/overworld")));
        Self {
            queue: Mutex::new(events.unwrap_or_default()),
            running_at: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<ScheduledFunctionEvent>> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[must_use]
    pub fn running_at(&self) -> Option<u64> {
        Some(self.running_at.load(Ordering::Relaxed)).filter(|time| *time != 0)
    }

    #[must_use]
    pub fn to_nbt(&self) -> NbtCompound {
        let events = self.lock().iter().map(write_event).collect();
        let mut data = NbtCompound::new();
        data.put_list("events", events);
        data
    }

    /// Vanilla `TimerQueue.schedule`: does nothing if the function has this time already.
    pub fn schedule(
        &self,
        id: String,
        trigger_tick: u64,
        function_name: String,
        is_tag: bool,
        replace: bool,
    ) {
        let mut queue = self.lock();
        if replace {
            queue.retain(|event| event.id != id);
        }
        let end = queue.partition_point(|event| event.trigger_tick <= trigger_tick);
        let same_tick = queue[..end].iter().rev();
        let mut same_tick = same_tick.take_while(|event| event.trigger_tick == trigger_tick);
        if same_tick.any(|event| event.id == id) {
            return;
        }
        let event = ScheduledFunctionEvent {
            id,
            trigger_tick,
            function_name,
            is_tag,
        };
        queue.insert(end, event);
    }

    pub fn remove(&self, id: &str) -> usize {
        let mut queue = self.lock();
        let before = queue.len();
        queue.retain(|event| event.id != id);
        before - queue.len()
    }

    #[must_use]
    pub fn get_event_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.lock().iter().map(|event| event.id.clone()).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Takes one by one, because a function can remove those after it.
    fn take_due(&self, current_tick: u64) -> Option<ScheduledFunctionEvent> {
        let mut queue = self.lock();
        let is_due = queue.first()?.trigger_tick <= current_tick;
        is_due.then(|| queue.remove(0))
    }

    pub fn tick(&self, server: &Arc<Server>, current_tick: u64) {
        let first = self.lock().first().map(|event| event.trigger_tick);
        if first.is_none_or(|first| first > current_tick) {
            return;
        }
        let Some(_pause) = server.pause_for_functions() else {
            return;
        };
        self.running_at.store(current_tick, Ordering::Relaxed);
        while let Some(event) = self.take_due(current_tick) {
            let _ = crate::data::datapack::DatapackManager::execute_function_from_console(
                server,
                &event.function_name,
            );
        }
        self.running_at.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_world::world_info::data_files::write_saved_data;

    #[test]
    fn scheduled_functions_stay_over_a_restart() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let queue = ScheduledFunctionQueue::default();
        queue.schedule("a:late".into(), 90, "a:late".into(), false, true);
        queue.schedule("#a:soon".into(), 5, "#a:soon".into(), true, true);
        for name in ["a:c", "a:b", "a:c"] {
            queue.schedule(name.into(), 7, name.into(), false, false);
        }
        let saved = queue.to_nbt();

        let event = saved.get_list("events").ok_or("no events")?[0].clone();
        let event = event.extract_compound().ok_or("no event")?;
        assert_eq!(event.get_long("trigger_time"), Some(5));
        let callback = event.get_compound("callback").ok_or("no callback")?;
        assert_eq!(callback.get_string("type"), Some("minecraft:function_tag"));
        assert_eq!(callback.get_string("id"), Some("a:soon"));

        write_saved_data(folder.path(), SAVE_FILE, saved.clone())?;
        let loaded = ScheduledFunctionQueue::load(folder.path());
        assert_eq!(loaded.to_nbt(), saved);
        let due = std::iter::from_fn(|| loaded.take_due(7)).map(|event| event.id);
        assert_eq!(due.collect::<Vec<_>>(), ["#a:soon", "a:c", "a:b"]);
        Ok(())
    }
}
