//! What the machine has and who uses it. The details need Linux, elsewhere they are left out.

use std::{collections::BTreeMap, time::Instant};

use serde::Serialize;

/// Memory in bytes.
#[derive(Clone, Copy)]
pub struct Memory {
    /// What this process may use altogether: the memory of the machine or the limit of a panel.
    pub limit: u64,
    pub free: u64,
}

/// CPU seconds up to a point in time.
pub struct CpuSample {
    at: Instant,
    server: BTreeMap<&'static str, f64>,
    players: f64,
    /// The whole machine, and what the host of a virtual machine took away.
    busy: Option<(f64, f64)>,
    /// Seconds a CPU limit held this container back.
    throttled: Option<f64>,
}

/// CPU use in cores, 1.0 is one core at full load.
#[derive(Clone, Serialize)]
pub struct CpuUse {
    pub cores: f64,
    pub server: f64,
    pub server_by_thread_group: BTreeMap<&'static str, f64>,
    pub simulated_players: f64,
    pub other_programs: Option<f64>,
    pub taken_by_host: Option<f64>,
    /// What the CPU limit of the container held back.
    pub held_back_by_limit: Option<f64>,
}

impl CpuSample {
    pub fn take(server: u32) -> Self {
        Self {
            at: Instant::now(),
            server: platform::process_seconds(server),
            players: platform::process_seconds(std::process::id()).values().sum(),
            busy: platform::machine_seconds(),
            throttled: platform::throttled_seconds(),
        }
    }

    pub fn until(&self, end: &Self) -> CpuUse {
        let seconds = end
            .at
            .duration_since(self.at)
            .as_secs_f64()
            .max(f64::EPSILON);
        let cores = |from: f64, to: f64| round((to - from).max(0.0) / seconds);
        let groups: BTreeMap<_, _> = end
            .server
            .iter()
            .map(|(name, to)| {
                (
                    *name,
                    cores(self.server.get(name).copied().unwrap_or(0.0), *to),
                )
            })
            .collect();
        let whole = |sample: &Self| sample.server.values().sum();
        let server = cores(whole(self), whole(end));
        let simulated_players = cores(self.players, end.players);
        let machine = self.busy.zip(end.busy);
        CpuUse {
            cores: cpu_limit(),
            server,
            server_by_thread_group: groups,
            simulated_players,
            other_programs: machine.map(|(from, to)| {
                round((cores(from.0, to.0) - server - simulated_players).max(0.0))
            }),
            taken_by_host: machine.map(|(from, to)| cores(from.1, to.1)),
            held_back_by_limit: self
                .throttled
                .zip(end.throttled)
                .map(|(from, to)| cores(from, to)),
        }
    }
}

pub fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Cores this process may use. A panel can also allow a part of one.
pub fn cpu_limit() -> f64 {
    // The standard library already rounds a quota down.
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as f64;
    platform::cpu_quota()
        .filter(|quota| quota.floor().max(1.0) <= cores)
        .unwrap_or(cores)
}

pub fn cpu_name() -> String {
    let kind = sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::nothing());
    sysinfo::System::new_with_specifics(kind)
        .ok()
        .and_then(|system| Some(system.cpus().first()?.brand().to_owned()))
        .unwrap_or_default()
}

pub fn memory() -> Memory {
    // Unknown memory counts as none.
    let (limit, free) = sysinfo::System::new().map_or((0, 0), |mut system| {
        system.refresh_memory();
        (system.total_memory(), system.available_memory())
    });
    let mut memory = Memory { limit, free };
    for (limit, free) in platform::memory_limits() {
        memory.limit = memory.limit.min(limit);
        memory.free = memory.free.min(free);
    }
    memory
}

/// Memory of a process in bytes, 0 when it is gone.
pub fn process_memory(pid: u32) -> u64 {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let Ok(mut system) = System::new() else {
        return 0;
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing().with_memory(),
    );
    system.process(pid).map_or(0, sysinfo::Process::memory)
}

/// Free space for files in `folder`, in bytes.
pub fn free_disk(folder: &std::path::Path) -> Option<u64> {
    platform::free_disk(folder)
}

/// Lets the system end this process before others when the memory runs out.
pub fn volunteer_for_out_of_memory() {
    #[cfg(target_os = "linux")]
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{collections::BTreeMap, fs, path::PathBuf};

    /// Beginnings of thread names. The system cuts them after 15 letters.
    const THREAD_GROUPS: [(&str, &str); 10] = [
        ("World-", "regions"),
        ("Region-Ticker", "regions"),
        ("Server-Ticker", "server tick"),
        ("Simulation", "helpers of the ticks"),
        ("Compute", "helpers of the ticks"),
        ("tokio", "network"),
        ("ChunkGen", "chunks"),
        ("ChunkIO", "chunks"),
        ("Schedule", "chunks"),
        ("Rayon", "chunks"),
    ];

    fn ticks_per_second() -> f64 {
        // SAFETY: `sysconf` has no preconditions.
        unsafe { libc::sysconf(libc::_SC_CLK_TCK) as f64 }.max(1.0)
    }

    /// User and system time of a `stat` file with the name of its process or thread.
    fn stat_seconds(stat: &str) -> Option<(&str, f64)> {
        // The name is in brackets and can contain anything.
        let (start, end) = (stat.find('(')?, stat.rfind(')')?);
        let mut fields = stat.get(end + 2..)?.split_ascii_whitespace().skip(11);
        let user: f64 = fields.next()?.parse().ok()?;
        let system: f64 = fields.next()?.parse().ok()?;
        Some((
            stat.get(start + 1..end)?,
            (user + system) / ticks_per_second(),
        ))
    }

    pub fn process_seconds(pid: u32) -> BTreeMap<&'static str, f64> {
        let mut groups = BTreeMap::new();
        let mut living = 0.0;
        for task in fs::read_dir(format!("/proc/{pid}/task"))
            .into_iter()
            .flatten()
        {
            let Some(stat) = task
                .ok()
                .and_then(|task| fs::read_to_string(task.path().join("stat")).ok())
            else {
                continue;
            };
            let Some((name, seconds)) = stat_seconds(&stat) else {
                continue;
            };
            let group = THREAD_GROUPS
                .iter()
                .find(|(prefix, _)| name.starts_with(prefix))
                .map_or("other", |(_, group)| *group);
            *groups.entry(group).or_default() += seconds;
            living += seconds;
        }
        // The process also knows the time of threads that ended.
        let whole = fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| Some(stat_seconds(&stat)?.1));
        *groups.entry("other").or_default() += (whole.unwrap_or(living) - living).max(0.0);
        groups
    }

    pub fn machine_seconds() -> Option<(f64, f64)> {
        let stat = fs::read_to_string("/proc/stat").ok()?;
        // In a container the file is about the whole host with all its other guests.
        let cpus = stat
            .lines()
            .filter(|line| line.starts_with("cpu"))
            .count()
            .saturating_sub(1);
        let ours = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        if cpu_quota().is_some() || ours != cpus {
            return None;
        }
        let fields: Vec<f64> = stat
            .lines()
            .next()?
            .split_ascii_whitespace()
            .skip(1)
            .map_while(|field| field.parse().ok())
            .collect();
        let [user, nice, system, _idle, _wait, irq, soft_irq, steal, ..] = fields[..] else {
            return None;
        };
        let seconds = |ticks: f64| ticks / ticks_per_second();
        Some((
            seconds(user + nice + system + irq + soft_irq),
            seconds(steal),
        ))
    }

    /// The folders of this process's control group and all above it. A limit can be in any.
    fn cgroups(controller: &str) -> Vec<PathBuf> {
        let own = fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let mut found = Vec::new();
        for line in own.lines() {
            let mut parts = line.splitn(3, ':').skip(1);
            let (Some(controllers), Some(path)) = (parts.next(), parts.next()) else {
                continue;
            };
            let root = if controllers.is_empty() {
                PathBuf::from("/sys/fs/cgroup")
            } else if controllers.split(',').any(|name| name == controller) {
                PathBuf::from("/sys/fs/cgroup").join(controller)
            } else {
                continue;
            };
            let relative = PathBuf::from(path.trim_start_matches('/'));
            for part in relative.ancestors() {
                found.push(root.join(part));
            }
        }
        found
    }

    /// Limit and free bytes of every control group with a limit.
    pub fn memory_limits() -> Vec<(u64, u64)> {
        // A process without a limit has an absurd one in version 1.
        const NO_LIMIT: u64 = 1 << 60;
        let files = [
            (
                "memory.max",
                "memory.current",
                ["inactive_file ", "active_file "],
            ),
            (
                "memory.limit_in_bytes",
                "memory.usage_in_bytes",
                ["total_inactive_file ", "total_active_file "],
            ),
        ];
        let mut limits = Vec::new();
        for group in cgroups("memory") {
            let number = |file: &str| -> Option<u64> {
                fs::read_to_string(group.join(file))
                    .ok()?
                    .trim()
                    .parse()
                    .ok()
            };
            for (limit, used, cache) in files {
                let Some((limit, used)) = number(limit).zip(number(used)) else {
                    continue;
                };
                if limit >= NO_LIMIT {
                    continue;
                }
                // The kernel gives the memory of cached files back when somebody needs it.
                let stat = fs::read_to_string(group.join("memory.stat")).unwrap_or_default();
                let cached: u64 = stat
                    .lines()
                    .filter_map(|line| cache.iter().find_map(|name| line.strip_prefix(name)))
                    .filter_map(|bytes| bytes.trim().parse::<u64>().ok())
                    .sum();
                limits.push((limit, limit.saturating_sub(used.saturating_sub(cached))));
            }
        }
        limits
    }

    pub fn cpu_quota() -> Option<f64> {
        let quotas = cgroups("cpu").into_iter().filter_map(|group| {
            let read = |file: &str| fs::read_to_string(group.join(file)).ok();
            let (quota, period) = if let Some(max) = read("cpu.max") {
                let (quota, period) = max.trim().split_once(' ')?;
                (quota.parse::<f64>().ok()?, period.parse::<f64>().ok()?)
            } else {
                (
                    read("cpu.cfs_quota_us")?.trim().parse().ok()?,
                    read("cpu.cfs_period_us")?.trim().parse().ok()?,
                )
            };
            (quota > 0.0 && period > 0.0).then(|| quota / period)
        });
        quotas.reduce(f64::min)
    }

    pub fn throttled_seconds() -> Option<f64> {
        cpu_quota()?;
        cgroups("cpu").into_iter().find_map(|group| {
            let stat = fs::read_to_string(group.join("cpu.stat")).ok()?;
            stat.lines().find_map(|line| {
                let (name, value) = line.split_once(' ')?;
                let value: f64 = value.parse().ok()?;
                match name {
                    "throttled_usec" => Some(value / 1e6),
                    "throttled_time" => Some(value / 1e9),
                    _ => None,
                }
            })
        })
    }

    pub fn free_disk(folder: &std::path::Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        // SAFETY: an all-zero `statvfs` is valid, and `path` ends with a zero byte.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are valid for the call.
        let result = unsafe { libc::statvfs(path.as_ptr(), &raw mut stat) };
        (result == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_thread_name_can_contain_anything() {
            let stat = "7 (a) R (b 1) S 1 7 7 0 -1 4194368 1 2 3 4 250 50 0 0 20 0 1 0 5";
            let (name, seconds) = stat_seconds(stat).unwrap();
            assert_eq!(name, "a) R (b 1");
            assert!((seconds - 300.0 / ticks_per_second()).abs() < 1e-9);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::collections::BTreeMap;

    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

    pub fn process_seconds(pid: u32) -> BTreeMap<&'static str, f64> {
        let pid = Pid::from_u32(pid);
        let Ok(mut system) = System::new() else {
            return BTreeMap::new();
        };
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_cpu(),
        );
        let milliseconds = system
            .process(pid)
            .map_or(0, sysinfo::Process::accumulated_cpu_time);
        BTreeMap::from([("all threads", milliseconds as f64 / 1000.0)])
    }

    pub const fn machine_seconds() -> Option<(f64, f64)> {
        None
    }

    pub const fn memory_limits() -> Vec<(u64, u64)> {
        Vec::new()
    }

    pub const fn cpu_quota() -> Option<f64> {
        None
    }

    pub const fn throttled_seconds() -> Option<f64> {
        None
    }

    pub const fn free_disk(_folder: &std::path::Path) -> Option<u64> {
        None
    }
}
