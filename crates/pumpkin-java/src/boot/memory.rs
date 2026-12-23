//! How much memory Java gets.

use sysinfo::{MemoryRefreshKind, RefreshKind, System};
use tracing::warn;

/// All in megabytes. The server itself needs the rest.
const LEAST: u64 = 512;
const MOST: u64 = 4096;
const RECOMMENDED: u64 = 2048;

/// The option for the heap, for what the owner chose or for half of what is there. If nobody
/// knows how much that is, Java decides itself.
pub fn option(chosen: Option<u64>) -> Option<String> {
    let heap = chosen.or_else(|| {
        let total = total()?;
        if total < RECOMMENDED {
            warn!(
                "Java plugins need more memory: the server has {total} MB, and at least \
                 {RECOMMENDED} MB are recommended"
            );
        }
        Some((total / 2).clamp(LEAST, MOST))
    })?;
    Some(format!("-Xmx{heap}M"))
}

/// The memory of the container or of the machine.
fn total() -> Option<u64> {
    let memory = RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram());
    let system = System::new_with_specifics(memory).ok()?;
    let bytes = system
        .cgroup_limits()
        .map_or_else(|| system.total_memory(), |limits| limits.total_memory);
    Some(bytes >> 20)
}
