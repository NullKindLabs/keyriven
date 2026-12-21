//! Serializable data model shared by the Linux metrics helper, the alert
//! evaluator and the native macOS dashboard. All JSON field names are
//! camelCase so Swift and Rust decode the exact same payloads.

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

pub const ALERT_KIND_OVERHEATING: &str = "overheating";
pub const ALERT_KIND_MEMORY: &str = "memory";
pub const ALERT_KIND_DISCONNECT: &str = "disconnect";

pub const ALERT_SEVERITY_WARNING: &str = "warning";
pub const ALERT_SEVERITY_CRITICAL: &str = "critical";

pub const MAX_PROCESSES: usize = 10;
pub const MAX_DISK_MISSING_ENTRIES: usize = 16;
pub const MAX_INTERFACES: usize = 16;

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

/// Host identity and uptime reported by the Linux helper.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HostIdentity {
    pub hostname: String,
    pub kernel: String,
    pub os: String,
    pub uptime_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CpuMetrics {
    pub usage_percent: f64,
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    pub cores: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryMetrics {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub used_percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SwapMetrics {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DiskMetrics {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BatteryMetrics {
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_percent: Option<f64>,
    pub status: String,
    pub charging: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_full_wh: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_design_wh: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkMetrics {
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub rx_bytes_total: u64,
    pub tx_bytes_total: u64,
    pub interfaces: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProcessMetrics {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f64,
    pub memory_percent: f64,
    pub rss_bytes: u64,
}

/// One read-only metrics snapshot produced by `keyriven-monitor` on a Linux
/// host. Sensors that are unavailable are omitted/null and named in `missing`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSnapshot {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub collected_at: u64,
    #[serde(default)]
    pub host: HostIdentity,
    #[serde(default)]
    pub cpu: CpuMetrics,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap: Option<SwapMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<BatteryMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkMetrics>,
    #[serde(default)]
    pub processes: Vec<ProcessMetrics>,
    #[serde(default)]
    pub missing: Vec<String>,
}

/// One active alert produced by the shared Rust alert evaluator.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MonitorAlert {
    pub kind: String,
    pub host_id: String,
    pub title: String,
    pub detail: String,
    pub severity: String,
}

pub fn clean_text(input: &str, max_bytes: usize) -> String {
    let filtered: String = input.chars().filter(|ch| !ch.is_control()).collect();
    crate::util::truncate_text(filtered.trim(), max_bytes)
}

pub fn clamp_finite(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

pub fn clamp_percent(value: f64) -> f64 {
    clamp_finite(value, 0.0, 100.0, 0.0)
}

pub fn option_finite(value: Option<f64>, min: f64, max: f64) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v >= min && *v <= max)
}

/// Normalize a snapshot in place so untrusted helper output cannot carry
/// unbounded strings, collections or out-of-range numbers into the UI.
pub fn sanitize_snapshot(snapshot: &mut HostSnapshot) {
    snapshot.host.hostname = clean_text(&snapshot.host.hostname, 64);
    snapshot.host.kernel = clean_text(&snapshot.host.kernel, 64);
    snapshot.host.os = clean_text(&snapshot.host.os, 96);

    snapshot.cpu.usage_percent = clamp_percent(snapshot.cpu.usage_percent);
    snapshot.cpu.load1 = clamp_finite(snapshot.cpu.load1, 0.0, 100_000.0, 0.0);
    snapshot.cpu.load5 = clamp_finite(snapshot.cpu.load5, 0.0, 100_000.0, 0.0);
    snapshot.cpu.load15 = clamp_finite(snapshot.cpu.load15, 0.0, 100_000.0, 0.0);
    snapshot.cpu.cores = snapshot.cpu.cores.min(1_024);
    snapshot.cpu.temperature_c = option_finite(snapshot.cpu.temperature_c, -50.0, 200.0);

    if let Some(memory) = snapshot.memory.as_mut() {
        memory.used_bytes = memory.used_bytes.min(memory.total_bytes);
        memory.available_bytes = memory.available_bytes.min(memory.total_bytes);
        memory.used_percent = clamp_percent(memory.used_percent);
    }
    if let Some(swap) = snapshot.swap.as_mut() {
        swap.used_bytes = swap.used_bytes.min(swap.total_bytes);
        swap.free_bytes = swap.free_bytes.min(swap.total_bytes);
        swap.used_percent = clamp_percent(swap.used_percent);
    }
    if let Some(disk) = snapshot.disk.as_mut() {
        disk.mount = clean_text(&disk.mount, 64);
        if disk.mount.is_empty() {
            disk.mount = "/".to_owned();
        }
        disk.used_percent = clamp_percent(disk.used_percent);
    }
    if let Some(battery) = snapshot.battery.as_mut() {
        battery.capacity_percent = battery.capacity_percent.map(clamp_percent);
        battery.status = clean_text(&battery.status, 24);
        if battery.status.is_empty() {
            battery.status = "Unknown".to_owned();
        }
        battery.health_percent = option_finite(battery.health_percent, 0.0, 200.0);
        battery.energy_full_wh = option_finite(battery.energy_full_wh, 0.0, 100_000.0);
        battery.energy_design_wh = option_finite(battery.energy_design_wh, 0.0, 100_000.0);
    }
    if let Some(network) = snapshot.network.as_mut() {
        network.rx_bytes_per_sec = clamp_finite(network.rx_bytes_per_sec, 0.0, 1.0e15, 0.0);
        network.tx_bytes_per_sec = clamp_finite(network.tx_bytes_per_sec, 0.0, 1.0e15, 0.0);
        network.interfaces = network
            .interfaces
            .drain(..)
            .map(|name| clean_text(&name, 32))
            .filter(|name| !name.is_empty())
            .take(MAX_INTERFACES)
            .collect();
    }
    snapshot.processes.truncate(MAX_PROCESSES);
    for process in &mut snapshot.processes {
        process.name = clean_text(&process.name, 64);
        if process.name.is_empty() {
            process.name = "?".to_owned();
        }
        process.cpu_percent = clamp_percent(process.cpu_percent);
        process.memory_percent = clamp_percent(process.memory_percent);
    }
    let mut missing: Vec<String> = Vec::new();
    for entry in snapshot.missing.drain(..) {
        let cleaned = clean_text(&entry, 64);
        if !cleaned.is_empty() && !missing.contains(&cleaned) {
            missing.push(cleaned);
        }
        if missing.len() >= MAX_DISK_MISSING_ENTRIES {
            break;
        }
    }
    snapshot.missing = missing;
}
