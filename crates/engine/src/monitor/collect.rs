//! Read-only Linux metrics collection for the `keyriven-monitor` helper.
//!
//! Inspired by the local `boxstats` logic (CPU ticks from `/proc/stat`, RAM
//! and swap from `/proc/meminfo`, thermal zone, root filesystem, battery
//! energy/cycles, non-loopback network counters, load average and uptime),
//! extended with network rates, top processes and a versioned JSON shape.
//!
//! The collector only reads files below the proc/sys/etc roots and calls
//! `statvfs` for the root filesystem. It never writes files, opens sockets,
//! spawns processes or reads credentials. Every sensor is optional and
//! degrades to `null`/omission plus an entry in `missing`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::monitor::model::*;

pub const DEFAULT_SAMPLE_INTERVAL_MS: u64 = 250;
pub const MIN_SAMPLE_INTERVAL_MS: u64 = 10;
pub const MAX_SAMPLE_INTERVAL_MS: u64 = 2_000;
pub const DEFAULT_TOP_PROCESSES: usize = 5;
pub const MAX_TOP_PROCESSES: usize = MAX_PROCESSES;
/// Linux reports `/proc/<pid>/stat` RSS in pages; user-space page size is
/// 4096 on the supported x86-64/aarch64 targets.
pub const PAGE_SIZE_BYTES: u64 = 4096;
/// Bound on individual pseudo-file reads (defensive for fixture/mocked roots).
const MAX_PROC_READ_BYTES: u64 = 1_048_576;
const MAX_PROCESS_ENTRIES: usize = 4_096;

#[derive(Debug, Clone)]
pub struct CollectRoot {
    pub proc_root: PathBuf,
    pub sys_root: PathBuf,
    pub etc_root: PathBuf,
    /// Filesystem to measure, or `None` to omit disk usage (fixture roots).
    pub disk_path: Option<PathBuf>,
}

impl CollectRoot {
    pub fn system() -> Self {
        Self {
            proc_root: PathBuf::from("/proc"),
            sys_root: PathBuf::from("/sys"),
            etc_root: PathBuf::from("/etc"),
            disk_path: Some(PathBuf::from("/")),
        }
    }

    pub fn fixture(root: &Path) -> Self {
        Self {
            proc_root: root.join("proc"),
            sys_root: root.join("sys"),
            etc_root: root.join("etc"),
            disk_path: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CollectOptions {
    pub root: CollectRoot,
    pub sample_interval: Duration,
    pub top_processes: usize,
    /// Deterministic timestamp hook for fixture tests; `None` uses wall time.
    pub now_epoch_secs: Option<u64>,
}

impl Default for CollectOptions {
    fn default() -> Self {
        Self {
            root: CollectRoot::system(),
            sample_interval: Duration::from_millis(DEFAULT_SAMPLE_INTERVAL_MS),
            top_processes: DEFAULT_TOP_PROCESSES,
            now_epoch_secs: None,
        }
    }
}

impl CollectOptions {
    pub fn sanitized(mut self) -> Self {
        let min = Duration::from_millis(MIN_SAMPLE_INTERVAL_MS);
        let max = Duration::from_millis(MAX_SAMPLE_INTERVAL_MS);
        self.sample_interval = self.sample_interval.clamp(min, max);
        self.top_processes = self.top_processes.clamp(1, MAX_TOP_PROCESSES);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcStatSample {
    pub total: u64,
    pub idle: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetSample {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub interfaces: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPidStat {
    pub name: String,
    pub cpu_ticks: u64,
    pub rss_pages: u64,
}

fn read_limited(path: &Path, limit: u64) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn read_trim(path: &Path) -> Option<String> {
    let text = read_limited(path, 65_536)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn read_f64(path: &Path) -> Option<f64> {
    read_trim(path)?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse::<u64>().ok()
}

/// Parse the aggregate `cpu` line of `/proc/stat` and count per-core lines.
pub fn parse_proc_stat(text: &str) -> (Option<ProcStatSample>, u32) {
    let mut first: Option<ProcStatSample> = None;
    let mut cores: u32 = 0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            if first.is_none() {
                let ticks: Vec<u64> = rest
                    .split_whitespace()
                    .take(8)
                    .filter_map(|value| value.parse::<u64>().ok())
                    .collect();
                if ticks.len() >= 4 {
                    let total = ticks.iter().sum();
                    let idle = ticks[3] + ticks.get(4).copied().unwrap_or(0);
                    first = Some(ProcStatSample { total, idle });
                }
            }
        } else if let Some(rest) = line.strip_prefix("cpu") {
            if rest.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                cores = cores.saturating_add(1);
            }
        }
    }
    (first, cores)
}

/// CPU busy percentage between two `/proc/stat` samples (same formula as
/// `boxstats`: busy = 1 - idle_delta / total_delta).
pub fn cpu_busy_percent(first: ProcStatSample, second: ProcStatSample) -> f64 {
    let total_delta = second.total.saturating_sub(first.total);
    if total_delta == 0 {
        return 0.0;
    }
    let idle_delta = second.idle.saturating_sub(first.idle).min(total_delta);
    let idle_fraction = idle_delta as f64 / total_delta as f64;
    clamp_percent((1.0 - idle_fraction) * 100.0)
}

/// Parse `/proc/meminfo` into a map of kB values (`MemTotal`, `MemAvailable`,
/// `SwapTotal`, `SwapFree`, ...).
pub fn parse_meminfo(text: &str) -> BTreeMap<String, u64> {
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(first) = rest.split_whitespace().next() else {
            continue;
        };
        if let Ok(value) = first.parse::<u64>() {
            values.insert(key.trim().to_owned(), value);
        }
    }
    values
}

/// Parse `/proc/net/dev`, summing all non-loopback interfaces. Uses bytes
/// received (field 0) and bytes transmitted (field 8), like `boxstats`.
pub fn parse_net_dev(text: &str) -> NetSample {
    let mut sample = NetSample::default();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name == "lo" {
            continue;
        }
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 9 {
            continue;
        }
        let (Ok(rx), Ok(tx)) = (fields[0].parse::<u64>(), fields[8].parse::<u64>()) else {
            continue;
        };
        sample.rx_bytes = sample.rx_bytes.saturating_add(rx);
        sample.tx_bytes = sample.tx_bytes.saturating_add(tx);
        if !sample.interfaces.iter().any(|existing| existing == name)
            && sample.interfaces.len() < MAX_INTERFACES
        {
            sample.interfaces.push(name.to_owned());
        }
    }
    sample
}

/// Parse `/proc/loadavg` first three fields (1/5/15 minute load averages).
pub fn parse_loadavg(text: &str) -> (f64, f64, f64) {
    let mut values = text.split_whitespace().take(3).map(|value| {
        value
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
    });
    let first = values.next().flatten().unwrap_or(0.0);
    let second = values.next().flatten().unwrap_or(0.0);
    let third = values.next().flatten().unwrap_or(0.0);
    (first, second, third)
}

/// Parse one `/proc/<pid>/stat` line. Field 2 (comm) may contain spaces and
/// parentheses, so split at the last `)`.
pub fn parse_proc_pid_stat(text: &str) -> Option<ParsedPidStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open + 1 {
        return None;
    }
    let name = &text[open + 1..close];
    let suffix: Vec<&str> = text[close + 1..].split_whitespace().collect();
    // Field N (1-based) maps to suffix[N - 3]: utime=14, stime=15, rss=24.
    if suffix.len() <= 21 {
        return None;
    }
    let utime = suffix[11].parse::<u64>().ok()?;
    let stime = suffix[12].parse::<u64>().ok()?;
    let rss_pages = suffix[21].parse::<i64>().ok()?.max(0) as u64;
    Some(ParsedPidStat {
        name: name.to_owned(),
        cpu_ticks: utime.saturating_add(stime),
        rss_pages,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcEntry {
    name: String,
    cpu_ticks: u64,
    rss_pages: u64,
}

fn read_process_table(proc_root: &Path) -> Option<BTreeMap<u32, ProcEntry>> {
    let entries = fs::read_dir(proc_root).ok()?;
    let mut table = BTreeMap::new();
    for (seen, entry) in entries.flatten().enumerate() {
        if seen >= MAX_PROCESS_ENTRIES {
            break;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        let stat_path = entry.path().join("stat");
        let Some(text) = read_limited(&stat_path, 16_384) else {
            continue;
        };
        let Some(parsed) = parse_proc_pid_stat(&text) else {
            continue;
        };
        table.insert(
            pid,
            ProcEntry {
                name: parsed.name,
                cpu_ticks: parsed.cpu_ticks,
                rss_pages: parsed.rss_pages,
            },
        );
    }
    Some(table)
}

fn parse_os_release(text: &str) -> Option<String> {
    let mut pretty: Option<String> = None;
    let mut name: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("PRETTY_NAME=") {
            let cleaned = value.trim().trim_matches('"').trim_matches('\'').trim();
            if !cleaned.is_empty() {
                pretty = Some(cleaned.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("NAME=") {
            let cleaned = value.trim().trim_matches('"').trim_matches('\'').trim();
            if !cleaned.is_empty() {
                name = Some(cleaned.to_owned());
            }
        }
    }
    pretty.or(name)
}

fn temperature_value(dir: &Path) -> Option<f64> {
    let raw = read_f64(&dir.join("temp"))?;
    let celsius = raw / 1000.0;
    if (-50.0..=200.0).contains(&celsius) {
        Some(celsius)
    } else {
        None
    }
}

fn dirs_sorted_named(parent: &Path, prefix: &str) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with(prefix) {
                Some((name, entry.path()))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    dirs
}

/// CPU temperature in Celsius. Prefers `x86_pkg_temp` thermal zones (same as
/// `boxstats`), then common CPU hwmon sensors, then other thermal zones.
fn collect_temperature(sys_root: &Path) -> Option<f64> {
    const PREFERRED_THERMAL_TYPES: [&str; 6] = [
        "cpu-thermal",
        "cpu_thermal",
        "soc-thermal",
        "acpitz",
        "TCPU",
        "TCXO",
    ];
    const PREFERRED_HWMON_NAMES: [&str; 4] = ["coretemp", "k10temp", "zenpower", "cpu_thermal"];

    let mut zones: Vec<(String, f64)> = Vec::new();
    for (_, dir) in dirs_sorted_named(&sys_root.join("class/thermal"), "thermal_zone") {
        let Some(temp) = temperature_value(&dir) else {
            continue;
        };
        let zone_type = read_trim(&dir.join("type")).unwrap_or_default();
        if zone_type == "x86_pkg_temp" {
            return Some(temp);
        }
        zones.push((zone_type, temp));
    }
    for (_, dir) in dirs_sorted_named(&sys_root.join("class/hwmon"), "hwmon") {
        let Some(name) = read_trim(&dir.join("name")) else {
            continue;
        };
        if !PREFERRED_HWMON_NAMES
            .iter()
            .any(|preferred| name.eq_ignore_ascii_case(preferred))
        {
            continue;
        }
        let mut inputs = dirs_sorted_named(&dir, "temp");
        inputs.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, path) in inputs {
            if !name.ends_with("_input") {
                continue;
            }
            if let Some(raw) = read_f64(&path) {
                let celsius = raw / 1000.0;
                if (-50.0..=200.0).contains(&celsius) {
                    return Some(celsius);
                }
            }
        }
    }
    for preferred in PREFERRED_THERMAL_TYPES {
        if let Some((_, temp)) = zones
            .iter()
            .find(|(zone_type, _)| zone_type.eq_ignore_ascii_case(preferred))
        {
            return Some(*temp);
        }
    }
    zones.first().map(|(_, temp)| *temp)
}

fn collect_battery(sys_root: &Path) -> Option<BatteryMetrics> {
    let power_supply = sys_root.join("class/power_supply");
    let mut candidates: Vec<(String, PathBuf)> = dirs_sorted_named(&power_supply, "");
    candidates.sort_by_key(|(name, _)| {
        if name == "BAT0" {
            0
        } else if name.starts_with("BAT") {
            1
        } else {
            2
        }
    });
    let dir = candidates.into_iter().find_map(|(_, dir)| {
        let kind = read_trim(&dir.join("type"))?;
        if kind.eq_ignore_ascii_case("Battery") {
            Some(dir)
        } else {
            None
        }
    })?;

    let capacity_percent = read_f64(&dir.join("capacity"));
    let status = read_trim(&dir.join("status")).unwrap_or_else(|| "Unknown".to_owned());
    let charging = status.eq_ignore_ascii_case("Charging");
    let cycle_count =
        read_u64(&dir.join("cycle_count")).and_then(|value| u32::try_from(value).ok());

    let mut health_percent: Option<f64> = None;
    let mut energy_full_wh: Option<f64> = None;
    let mut energy_design_wh: Option<f64> = None;

    let energy_full = read_f64(&dir.join("energy_full"));
    let energy_design = read_f64(&dir.join("energy_full_design"));
    if let (Some(full), Some(design)) = (energy_full, energy_design) {
        if full > 0.0 && design > 0.0 {
            energy_full_wh = Some(full / 1_000_000.0);
            energy_design_wh = Some(design / 1_000_000.0);
            health_percent = Some(full / design * 100.0);
        }
    } else {
        let charge_full = read_f64(&dir.join("charge_full"));
        let charge_design = read_f64(&dir.join("charge_full_design"));
        if let (Some(full), Some(design)) = (charge_full, charge_design) {
            if full > 0.0 && design > 0.0 {
                health_percent = Some(full / design * 100.0);
                let voltage = read_f64(&dir.join("voltage_now")).filter(|v| *v > 0.0);
                if let Some(voltage_uv) = voltage {
                    let volts = voltage_uv / 1_000_000.0;
                    energy_full_wh = Some(full / 1_000_000.0 * volts);
                    energy_design_wh = Some(design / 1_000_000.0 * volts);
                }
            }
        }
    }

    Some(BatteryMetrics {
        present: true,
        capacity_percent,
        status,
        charging,
        health_percent,
        energy_full_wh,
        energy_design_wh,
        cycle_count,
    })
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod statvfs_ffi {
    use super::DiskMetrics;
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_ulong};
    use std::path::Path;

    // Linux glibc/musl `struct statvfs` for 64-bit targets. The trailing spare
    // area covers glibc's layout; musl writes fewer bytes, which is safe.
    #[repr(C)]
    struct Statvfs {
        f_bsize: c_ulong,
        f_frsize: c_ulong,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: c_ulong,
        f_flag: c_ulong,
        f_namemax: c_ulong,
        f_spare: [c_int; 6],
    }

    extern "C" {
        fn statvfs(path: *const c_char, buf: *mut Statvfs) -> c_int;
    }

    pub fn usage(path: &Path) -> Option<DiskMetrics> {
        let c_path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
        let mut raw = std::mem::MaybeUninit::<Statvfs>::zeroed();
        // SAFETY: c_path is a valid NUL-terminated path and raw points to a
        // writable Statvfs buffer large enough for the 64-bit Linux layout.
        let result = unsafe { statvfs(c_path.as_ptr(), raw.as_mut_ptr()) };
        if result != 0 {
            return None;
        }
        // SAFETY: statvfs succeeded and initialized the structure.
        let raw = unsafe { raw.assume_init() };
        let block_size = if raw.f_frsize > 0 {
            raw.f_frsize
        } else {
            raw.f_bsize
        };
        if block_size == 0 {
            return None;
        }
        let total = raw.f_blocks.saturating_mul(block_size);
        let free = raw.f_bavail.saturating_mul(block_size).min(total);
        let used = raw
            .f_blocks
            .saturating_sub(raw.f_bfree)
            .saturating_mul(block_size)
            .min(total);
        let denominator = used.saturating_add(free);
        let used_percent = if denominator > 0 {
            used as f64 / denominator as f64 * 100.0
        } else {
            0.0
        };
        Some(DiskMetrics {
            mount: "/".to_owned(),
            total_bytes: total,
            used_bytes: used,
            free_bytes: free,
            used_percent,
        })
    }
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
mod statvfs_ffi {
    use super::DiskMetrics;
    use std::path::Path;

    pub fn usage(_path: &Path) -> Option<DiskMetrics> {
        None
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn push_missing(missing: &mut Vec<String>, entry: &str) {
    if !missing.iter().any(|existing| existing == entry) {
        missing.push(entry.to_owned());
    }
}

fn network_snapshot(first: &NetSample, second: &NetSample, elapsed_secs: f64) -> NetworkMetrics {
    let elapsed = if elapsed_secs.is_finite() && elapsed_secs > 0.0 {
        elapsed_secs
    } else {
        1.0
    };
    let rx_delta = second.rx_bytes.saturating_sub(first.rx_bytes) as f64;
    let tx_delta = second.tx_bytes.saturating_sub(first.tx_bytes) as f64;
    NetworkMetrics {
        rx_bytes_per_sec: rx_delta / elapsed,
        tx_bytes_per_sec: tx_delta / elapsed,
        rx_bytes_total: second.rx_bytes,
        tx_bytes_total: second.tx_bytes,
        interfaces: second.interfaces.clone(),
    }
}

fn build_processes(
    first: &BTreeMap<u32, ProcEntry>,
    second: &BTreeMap<u32, ProcEntry>,
    total_cpu_delta: u64,
    memory_total_bytes: Option<u64>,
    limit: usize,
) -> Vec<ProcessMetrics> {
    let mut processes: Vec<ProcessMetrics> = second
        .iter()
        .map(|(pid, entry)| {
            let previous_ticks = first.get(pid).map(|prev| prev.cpu_ticks).unwrap_or(0);
            let delta_ticks = entry.cpu_ticks.saturating_sub(previous_ticks);
            // Share of total machine CPU capacity across all cores.
            let cpu_percent = if total_cpu_delta > 0 {
                clamp_percent(delta_ticks as f64 / total_cpu_delta as f64 * 100.0)
            } else {
                0.0
            };
            let rss_bytes = entry.rss_pages.saturating_mul(PAGE_SIZE_BYTES);
            let memory_percent = match memory_total_bytes {
                Some(total) if total > 0 => clamp_percent(rss_bytes as f64 / total as f64 * 100.0),
                _ => 0.0,
            };
            ProcessMetrics {
                pid: *pid,
                name: clean_text(&entry.name, 64),
                cpu_percent,
                memory_percent,
                rss_bytes,
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        b.cpu_percent
            .partial_cmp(&a.cpu_percent)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.rss_bytes.cmp(&a.rss_bytes))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    processes.truncate(limit.clamp(1, MAX_TOP_PROCESSES));
    processes
}

/// Collect one read-only snapshot. Missing files/sensors never fail the
/// collection; they are reported in `missing`.
pub fn collect(options: CollectOptions) -> HostSnapshot {
    let options = options.sanitized();
    let root = &options.root;
    let mut missing: Vec<String> = Vec::new();

    // Host identity.
    let hostname = read_trim(&root.proc_root.join("sys/kernel/hostname"))
        .or_else(|| read_trim(&root.etc_root.join("hostname")));
    let hostname = match hostname {
        Some(value) => clean_text(&value, 64),
        None => {
            push_missing(&mut missing, "hostname");
            "Unknown".to_owned()
        }
    };
    let kernel = match read_trim(&root.proc_root.join("sys/kernel/osrelease")) {
        Some(value) => clean_text(&value, 64),
        None => {
            push_missing(&mut missing, "kernel");
            "Unknown".to_owned()
        }
    };
    let os = match read_limited(&root.etc_root.join("os-release"), 65_536)
        .and_then(|text| parse_os_release(&text))
    {
        Some(value) => clean_text(&value, 96),
        None => {
            push_missing(&mut missing, "os");
            "Linux".to_owned()
        }
    };
    let uptime_seconds = read_limited(&root.proc_root.join("uptime"), 4096)
        .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.trunc() as u64);
    if uptime_seconds.is_none() {
        push_missing(&mut missing, "uptime");
    }

    // Memory/swap.
    let meminfo = read_limited(&root.proc_root.join("meminfo"), MAX_PROC_READ_BYTES)
        .map(|text| parse_meminfo(&text));
    let (memory, swap) = match meminfo {
        Some(values) => {
            let mem_total_kb = values.get("MemTotal").copied().unwrap_or(0);
            let memory = if mem_total_kb > 0 {
                let available_kb = values
                    .get("MemAvailable")
                    .copied()
                    .unwrap_or_else(|| {
                        values.get("MemFree").copied().unwrap_or(0)
                            + values.get("Buffers").copied().unwrap_or(0)
                            + values.get("Cached").copied().unwrap_or(0)
                    })
                    .min(mem_total_kb);
                let total_bytes = mem_total_kb.saturating_mul(1024);
                let available_bytes = available_kb.saturating_mul(1024);
                let used_bytes = total_bytes.saturating_sub(available_bytes);
                Some(MemoryMetrics {
                    total_bytes,
                    used_bytes,
                    available_bytes,
                    used_percent: if total_bytes > 0 {
                        used_bytes as f64 / total_bytes as f64 * 100.0
                    } else {
                        0.0
                    },
                })
            } else {
                push_missing(&mut missing, "memory");
                None
            };
            let swap = match values.get("SwapTotal").copied() {
                Some(swap_total_kb) => {
                    let swap_free_kb = values
                        .get("SwapFree")
                        .copied()
                        .unwrap_or(0)
                        .min(swap_total_kb);
                    let total_bytes = swap_total_kb.saturating_mul(1024);
                    let free_bytes = swap_free_kb.saturating_mul(1024);
                    let used_bytes = total_bytes.saturating_sub(free_bytes);
                    Some(SwapMetrics {
                        total_bytes,
                        used_bytes,
                        free_bytes,
                        used_percent: if total_bytes > 0 {
                            used_bytes as f64 / total_bytes as f64 * 100.0
                        } else {
                            0.0
                        },
                    })
                }
                None => {
                    push_missing(&mut missing, "swap");
                    None
                }
            };
            (memory, swap)
        }
        None => {
            push_missing(&mut missing, "memory");
            push_missing(&mut missing, "swap");
            (None, None)
        }
    };

    // Static files that do not need two samples.
    let temperature_c = collect_temperature(&root.sys_root);
    if temperature_c.is_none() {
        push_missing(&mut missing, "cpu.temperatureC");
    }
    let (load1, load5, load15) = read_limited(&root.proc_root.join("loadavg"), 4096)
        .map(|text| parse_loadavg(&text))
        .unwrap_or((0.0, 0.0, 0.0));
    let battery = collect_battery(&root.sys_root);
    if let Some(battery) = battery.as_ref() {
        if battery.capacity_percent.is_none() {
            push_missing(&mut missing, "battery.capacity");
        }
    } else {
        push_missing(&mut missing, "battery");
    }
    let disk = match root.disk_path.as_ref() {
        Some(path) => statvfs_ffi::usage(path),
        None => None,
    };
    if disk.is_none() {
        push_missing(&mut missing, "disk");
    }

    // First sample of counters.
    let cpu_first = read_limited(&root.proc_root.join("stat"), MAX_PROC_READ_BYTES)
        .map(|text| parse_proc_stat(&text));
    let net_first = read_limited(&root.proc_root.join("net/dev"), MAX_PROC_READ_BYTES)
        .map(|text| parse_net_dev(&text));
    let procs_first = read_process_table(&root.proc_root);

    let started = Instant::now();
    if cpu_first.is_some() || net_first.is_some() || procs_first.is_some() {
        std::thread::sleep(options.sample_interval);
    }
    let elapsed_secs = started.elapsed().as_secs_f64();

    // Second sample of counters.
    let cpu_second = read_limited(&root.proc_root.join("stat"), MAX_PROC_READ_BYTES)
        .map(|text| parse_proc_stat(&text));
    let net_second = read_limited(&root.proc_root.join("net/dev"), MAX_PROC_READ_BYTES)
        .map(|text| parse_net_dev(&text));
    let procs_second = read_process_table(&root.proc_root);

    let (cpu_sample_first, stat_cores) = match cpu_first {
        Some((sample, cores)) => (sample, cores),
        None => (None, 0),
    };
    let (cpu_sample_second, _) = match cpu_second {
        Some((sample, cores)) => (sample, cores),
        None => (None, 0),
    };
    let cpu_usage_percent = match (cpu_sample_first, cpu_sample_second) {
        (Some(first), Some(second)) => cpu_busy_percent(first, second),
        _ => {
            push_missing(&mut missing, "cpu");
            0.0
        }
    };
    let total_cpu_delta = match (cpu_sample_first, cpu_sample_second) {
        (Some(first), Some(second)) => second.total.saturating_sub(first.total),
        _ => 0,
    };
    let fallback_cores = std::thread::available_parallelism()
        .map(|value| value.get() as u32)
        .unwrap_or(1);
    let cores = if stat_cores > 0 {
        stat_cores
    } else {
        fallback_cores
    };

    let network = match (net_first, net_second) {
        (Some(first), Some(second)) => Some(network_snapshot(&first, &second, elapsed_secs)),
        _ => {
            push_missing(&mut missing, "network");
            None
        }
    };

    let processes = match (procs_first, procs_second) {
        (Some(first), Some(second)) => build_processes(
            &first,
            &second,
            total_cpu_delta,
            memory.as_ref().map(|memory| memory.total_bytes),
            options.top_processes,
        ),
        _ => {
            push_missing(&mut missing, "processes");
            Vec::new()
        }
    };

    let mut snapshot = HostSnapshot {
        schema_version: SCHEMA_VERSION,
        collected_at: options.now_epoch_secs.unwrap_or_else(now_epoch_secs),
        host: HostIdentity {
            hostname,
            kernel,
            os,
            uptime_seconds,
        },
        cpu: CpuMetrics {
            usage_percent: cpu_usage_percent,
            load1,
            load5,
            load15,
            cores: cores.min(1_024),
            temperature_c,
        },
        memory,
        swap,
        disk,
        battery,
        network,
        processes,
        missing,
    };
    sanitize_snapshot(&mut snapshot);
    snapshot
}
