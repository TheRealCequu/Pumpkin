/// Lets ticks go first when the cores are busy. For threads that load, generate or save chunks.
pub fn give_way_to_ticks() {
    // On Linux this only applies to the calling thread.
    #[cfg(target_os = "linux")]
    // SAFETY: only changes the scheduling of this thread.
    unsafe {
        libc::nice(BACKGROUND_NICENESS);
    }
}

/// Added to the value of the process: a tenth of the CPU time that its other threads get.
#[cfg(target_os = "linux")]
const BACKGROUND_NICENESS: libc::c_int = 10;
