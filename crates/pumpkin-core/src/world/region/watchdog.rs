//! Reports region ticks that don't end.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use tracing::{error, info};

use super::threads::RegionThreads;

/// How long a tick may take before the log mentions it, and how often after that.
const REPORT_AFTER: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(1);

/// Runs until the region threads are gone.
pub(super) fn spawn(threads: &Arc<RegionThreads>) -> std::io::Result<()> {
    let threads = Arc::downgrade(threads);
    std::thread::Builder::new()
        .name("Region-Watchdog".into())
        .spawn(move || watch(&threads))?;
    Ok(())
}

fn watch(threads: &Weak<RegionThreads>) {
    let mut stuck: Vec<(u64, Duration)> = Vec::new();
    loop {
        std::thread::sleep(CHECK_EVERY);
        let Some(threads) = threads.upgrade() else {
            return;
        };
        let running = threads.running();
        stuck.retain(|&(id, reported)| {
            let goes_on = running
                .iter()
                .any(|tick| tick.id == id && tick.running_for >= reported);
            if !goes_on {
                info!("The stuck region tick ended after more than {reported:.1?}");
            }
            goes_on
        });
        for tick in running {
            let last = stuck.iter_mut().find(|(id, _)| *id == tick.id);
            let reported = last.as_ref().map_or(Duration::ZERO, |(_, time)| *time);
            if tick.running_for < reported + REPORT_AFTER {
                continue;
            }
            match last {
                Some((_, time)) => *time = tick.running_for,
                None => stuck.push((tick.id, tick.running_for)),
            }
            error!(
                "A region tick has been running for {:.1?}{}: {}",
                tick.running_for,
                if tick.is_waiting {
                    " and waits for a plugin"
                } else {
                    ""
                },
                threads.describe(tick.id)
            );
        }
    }
}
