/// Lets ticks go first when the cores are busy. For threads that load, generate or save chunks.
pub fn give_way_to_ticks() {
    // On Linux this only applies to the calling thread.
    #[cfg(target_os = "linux")]
    // SAFETY: only changes the scheduling of this thread.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, BACKGROUND_NICENESS);
    }
}

/// A tenth of the CPU time that a thread with the normal value gets next to it.
#[cfg(target_os = "linux")]
const BACKGROUND_NICENESS: libc::c_int = 10;
