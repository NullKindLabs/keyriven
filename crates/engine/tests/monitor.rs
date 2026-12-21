//! Integration tests for Keyriven Monitor: fixture-tree collection, sensor
//! fallbacks, config validation, snapshot parsing/sanitization, opt-in alert
//! evaluation, C ABI envelopes and the `keyriven-monitor` helper CLI.
//! No test opens a network connection or contacts a remote host.

use keyriven_core::monitor::alerts::{evaluate_alerts, evaluate_alerts_request, AlertRequest};
use keyriven_core::monitor::collect::{collect, CollectOptions, CollectRoot, PAGE_SIZE_BYTES};
use keyriven_core::monitor::config::{MonitorAlertSettings, MonitorConfig};
use keyriven_core::monitor::model::*;
use keyriven_core::monitor::parse::parse_snapshot_payload;
use keyriven_core::ports::ffi::{
    keyriven_core_monitor_alerts, keyriven_core_monitor_config, keyriven_core_monitor_snapshot,
    keyriven_core_string_free,
};
use serde_json::{json, Value};
use std::ffi::{CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/monitor/root")
}

struct TempTree {
    path: PathBuf,
}

impl TempTree {
    fn new(label: &str) -> Self {
        let unique = format!(
            "keyriven-monitor-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixture_options(root: PathBuf) -> CollectOptions {
    CollectOptions {
        root: CollectRoot::fixture(&root),
        sample_interval: Duration::from_millis(10),
        top_processes: 5,
        now_epoch_secs: Some(1_760_000_000),
    }
}

fn fixture_snapshot() -> HostSnapshot {
    collect(fixture_options(fixture_root()))
}

// ---------------------------------------------------------------------------
// Collector: fixture host
// ---------------------------------------------------------------------------

#[test]
fn fixture_collector_reports_host_metrics() {
    let snapshot = fixture_snapshot();
    assert_eq!(snapshot.schema_version, SCHEMA_VERSION);
    assert_eq!(snapshot.collected_at, 1_760_000_000);

    assert_eq!(snapshot.host.hostname, "demo-workstation");
    assert_eq!(snapshot.host.kernel, "6.8.0-demo-generic");
    assert_eq!(snapshot.host.os, "Demo Linux 24.04");
    assert_eq!(snapshot.host.uptime_seconds, Some(93_784));

    assert_eq!(snapshot.cpu.usage_percent, 0.0);
    assert_eq!(snapshot.cpu.load1, 0.42);
    assert_eq!(snapshot.cpu.load5, 0.35);
    assert_eq!(snapshot.cpu.load15, 0.28);
    assert_eq!(snapshot.cpu.cores, 4);
    assert_eq!(snapshot.cpu.temperature_c, Some(54.0));

    let memory = snapshot.memory.as_ref().expect("memory");
    assert_eq!(memory.total_bytes, 16_777_216 * 1024);
    assert_eq!(memory.available_bytes, 10_485_760 * 1024);
    assert_eq!(memory.used_bytes, 6_291_456 * 1024);
    assert!((memory.used_percent - 37.5).abs() < 1e-9);

    let swap = snapshot.swap.as_ref().expect("swap");
    assert_eq!(swap.total_bytes, 4_194_304 * 1024);
    assert_eq!(swap.used_bytes, 0);
    assert_eq!(swap.used_percent, 0.0);

    assert!(snapshot.disk.is_none());
    assert!(snapshot.missing.iter().any(|entry| entry == "disk"));

    let battery = snapshot.battery.as_ref().expect("battery");
    assert!(battery.present);
    assert_eq!(battery.capacity_percent, Some(82.0));
    assert_eq!(battery.status, "Charging");
    assert!(battery.charging);
    assert_eq!(battery.cycle_count, Some(123));
    assert!((battery.energy_full_wh.unwrap() - 48.2).abs() < 1e-9);
    assert!((battery.energy_design_wh.unwrap() - 52.9).abs() < 1e-9);
    assert!((battery.health_percent.unwrap() - (48.2 / 52.9 * 100.0)).abs() < 1e-9);

    let network = snapshot.network.as_ref().expect("network");
    assert_eq!(network.interfaces, vec!["eth0", "tailscale0"]);
    assert_eq!(network.rx_bytes_total, 524_288_000 + 1_048_576);
    assert_eq!(network.tx_bytes_total, 104_857_600 + 2_097_152);
    assert_eq!(network.rx_bytes_per_sec, 0.0);
    assert_eq!(network.tx_bytes_per_sec, 0.0);

    // Sorted by RSS (all CPU deltas are zero in the static fixture), and the
    // `self` entry plus the Mains power supply are skipped.
    assert_eq!(snapshot.processes.len(), 3);
    assert_eq!(snapshot.processes[0].pid, 101);
    assert_eq!(snapshot.processes[0].name, "demo-browser");
    assert_eq!(snapshot.processes[0].rss_bytes, 51_200 * PAGE_SIZE_BYTES);
    assert_eq!(snapshot.processes[1].pid, 204);
    assert_eq!(snapshot.processes[1].name, "worker (pool 2)");
    assert_eq!(snapshot.processes[2].pid, 307);
    let expected_memory_percent =
        (51_200.0 * PAGE_SIZE_BYTES as f64) / (16_777_216.0 * 1024.0) * 100.0;
    assert!((snapshot.processes[0].memory_percent - expected_memory_percent).abs() < 1e-9);

    for present in [
        "cpu",
        "cpu.temperatureC",
        "memory",
        "swap",
        "battery",
        "network",
        "processes",
    ] {
        assert!(
            !snapshot.missing.iter().any(|entry| entry == present),
            "unexpected missing entry {present}"
        );
    }
}

#[test]
fn fixture_collector_honors_top_limit_and_real_disk() {
    let mut options = fixture_options(fixture_root());
    options.top_processes = 1;
    options.root.disk_path = Some(std::env::temp_dir());
    let snapshot = collect(options);
    assert_eq!(snapshot.processes.len(), 1);
    assert_eq!(snapshot.processes[0].pid, 101);
    let disk = snapshot.disk.as_ref().expect("disk usage for temp dir");
    assert_eq!(disk.mount, "/");
    assert!(disk.total_bytes > 0);
    assert!(disk.used_percent >= 0.0 && disk.used_percent <= 100.0);
    assert!(!snapshot.missing.iter().any(|entry| entry == "disk"));
}

#[test]
fn missing_sensors_degrade_gracefully() {
    let tree = TempTree::new("empty");
    let snapshot = collect(fixture_options(tree.path.clone()));
    assert_eq!(snapshot.host.hostname, "Unknown");
    assert_eq!(snapshot.host.kernel, "Unknown");
    assert_eq!(snapshot.host.os, "Linux");
    assert!(snapshot.host.uptime_seconds.is_none());
    assert_eq!(snapshot.cpu.temperature_c, None);
    assert_eq!(snapshot.cpu.usage_percent, 0.0);
    assert!(snapshot.cpu.cores >= 1);
    assert!(snapshot.memory.is_none());
    assert!(snapshot.swap.is_none());
    assert!(snapshot.disk.is_none());
    assert!(snapshot.battery.is_none());
    assert!(snapshot.network.is_none());
    assert!(snapshot.processes.is_empty());
    for expected in [
        "hostname",
        "kernel",
        "os",
        "uptime",
        "memory",
        "swap",
        "cpu.temperatureC",
        "battery",
        "disk",
        "cpu",
        "network",
        "processes",
    ] {
        assert!(
            snapshot.missing.iter().any(|entry| entry == expected),
            "missing should mention {expected}: {:?}",
            snapshot.missing
        );
    }
}

#[test]
fn sensor_fallbacks_hwmon_battery_charge_and_thermal() {
    let tree = TempTree::new("fallback");
    // CPU temperature via hwmon when no thermal zone exists.
    tree.write("sys/class/hwmon/hwmon0/name", "coretemp\n");
    tree.write("sys/class/hwmon/hwmon0/temp1_input", "61500\n");
    // Battery using charge counters + voltage instead of energy counters.
    tree.write("sys/class/power_supply/AC/type", "Mains\n");
    tree.write("sys/class/power_supply/AC/online", "1\n");
    tree.write("sys/class/power_supply/BAT1/type", "Battery\n");
    tree.write("sys/class/power_supply/BAT1/capacity", "50\n");
    tree.write("sys/class/power_supply/BAT1/status", "Discharging\n");
    tree.write("sys/class/power_supply/BAT1/charge_full", "4000000\n");
    tree.write(
        "sys/class/power_supply/BAT1/charge_full_design",
        "5000000\n",
    );
    tree.write("sys/class/power_supply/BAT1/voltage_now", "12000000\n");
    tree.write("sys/class/power_supply/BAT1/cycle_count", "7\n");
    let snapshot = collect(fixture_options(tree.path.clone()));
    assert_eq!(snapshot.cpu.temperature_c, Some(61.5));
    let battery = snapshot.battery.as_ref().expect("battery");
    assert_eq!(battery.capacity_percent, Some(50.0));
    assert!(!battery.charging);
    assert_eq!(battery.health_percent, Some(80.0));
    assert!((battery.energy_full_wh.unwrap() - 48.0).abs() < 1e-9);
    assert!((battery.energy_design_wh.unwrap() - 60.0).abs() < 1e-9);
    assert_eq!(battery.cycle_count, Some(7));

    // Thermal-zone fallback when hwmon is absent and the zone is a generic type.
    let thermal = TempTree::new("thermal");
    thermal.write("sys/class/thermal/thermal_zone0/type", "acpitz\n");
    thermal.write("sys/class/thermal/thermal_zone0/temp", "42000\n");
    let snapshot = collect(fixture_options(thermal.path.clone()));
    assert_eq!(snapshot.cpu.temperature_c, Some(42.0));

    // A present battery without a capacity reading still reports health/cycles.
    let partial = TempTree::new("battery-partial");
    partial.write("sys/class/power_supply/BAT0/type", "Battery\n");
    partial.write("sys/class/power_supply/BAT0/status", "Full\n");
    partial.write("sys/class/power_supply/BAT0/cycle_count", "11\n");
    let snapshot = collect(fixture_options(partial.path.clone()));
    let battery = snapshot.battery.as_ref().expect("battery");
    assert_eq!(battery.capacity_percent, None);
    assert_eq!(battery.status, "Full");
    assert!(!battery.charging);
    assert_eq!(battery.cycle_count, Some(11));
    assert!(snapshot
        .missing
        .iter()
        .any(|entry| entry == "battery.capacity"));
}

#[test]
fn malformed_proc_files_do_not_panic() {
    let tree = TempTree::new("malformed");
    tree.write("proc/stat", "cpu not numbers\n");
    tree.write("proc/meminfo", "MemTotal: nope\n");
    tree.write("proc/net/dev", "garbage\n");
    tree.write("proc/loadavg", "x y z\n");
    tree.write("proc/uptime", "nan\n");
    tree.write("proc/101/stat", "101 (broken\n");
    tree.write("sys/class/thermal/thermal_zone0/type", "x86_pkg_temp\n");
    tree.write("sys/class/thermal/thermal_zone0/temp", "999999\n");
    let snapshot = collect(fixture_options(tree.path.clone()));
    assert!(snapshot.memory.is_none());
    let network = snapshot.network.as_ref().expect("network file present");
    assert!(network.interfaces.is_empty());
    assert_eq!(network.rx_bytes_total, 0);
    assert_eq!(snapshot.cpu.load1, 0.0);
    assert!(snapshot.host.uptime_seconds.is_none());
    assert_eq!(snapshot.cpu.temperature_c, None);
    assert!(snapshot.processes.is_empty());
}

#[test]
fn pure_parsers_cover_rates_and_edge_cases() {
    use keyriven_core::monitor::collect::{
        cpu_busy_percent, parse_loadavg, parse_meminfo, parse_net_dev, parse_proc_pid_stat,
        parse_proc_stat, ProcStatSample,
    };

    let (sample, cores) = parse_proc_stat(
        "cpu  10 5 20 700 50 0 0 15 0 0\ncpu0 5 2 10 350 25 0 0 7\ncpu1 5 3 10 350 25 0 0 8\n",
    );
    assert_eq!(cores, 2);
    assert_eq!(
        sample,
        Some(ProcStatSample {
            total: 800,
            idle: 750
        })
    );
    assert_eq!(parse_proc_stat("nonsense"), (None, 0));

    let first = ProcStatSample {
        total: 1_000,
        idle: 800,
    };
    let second = ProcStatSample {
        total: 1_100,
        idle: 850,
    };
    assert!((cpu_busy_percent(first, second) - 50.0).abs() < 1e-9);
    assert_eq!(cpu_busy_percent(second, second), 0.0);
    assert_eq!(
        cpu_busy_percent(
            first,
            ProcStatSample {
                total: 1_100,
                idle: 1_200
            }
        ),
        0.0
    );

    let mem =
        parse_meminfo("MemTotal: 100 kB\nMemAvailable: 40 kB\nBroken line\nSwapTotal: 10 kB\n");
    assert_eq!(mem.get("MemTotal"), Some(&100));
    assert_eq!(mem.get("MemAvailable"), Some(&40));
    assert_eq!(mem.get("SwapTotal"), Some(&10));
    assert_eq!(mem.len(), 3);

    let net = parse_net_dev(
        "Inter-| Receive | Transmit\n face |bytes ...\n lo: 100 0 0 0 0 0 0 0 200 0 0 0 0 0 0 0\n eth0: 1000 0 0 0 0 0 0 0 2000 0 0 0 0 0 0 0\n wg0: 50 0 0 0 0 0 0 0 60 0 0 0 0 0 0 0\nshort: 1 2\n",
    );
    assert_eq!(net.rx_bytes, 1050);
    assert_eq!(net.tx_bytes, 2060);
    assert_eq!(net.interfaces, vec!["eth0", "wg0"]);

    assert_eq!(parse_loadavg("1.5 0.75 0.25 2/100 999"), (1.5, 0.75, 0.25));
    assert_eq!(parse_loadavg(""), (0.0, 0.0, 0.0));

    let stat = "204 (worker (pool 2)) S 1 2 3 4 5 6 7 8 9 10 80 20 0 0 20 0 4 0 12345 100000000 20480 18446744073709551615 0 0";
    let parsed = parse_proc_pid_stat(stat).expect("pid stat");
    assert_eq!(parsed.name, "worker (pool 2)");
    assert_eq!(parsed.cpu_ticks, 100);
    assert_eq!(parsed.rss_pages, 20_480);
    assert!(parse_proc_pid_stat("bad line").is_none());
    assert!(parse_proc_pid_stat("1 () S 1 2 3").is_none());
}

// ---------------------------------------------------------------------------
// Config validation
// ---------------------------------------------------------------------------

#[test]
fn config_defaults_are_off_and_empty() {
    let config = MonitorConfig::from_json_str("{}").unwrap();
    assert!(!config.enabled);
    assert!(config.hosts.is_empty());
    assert_eq!(config.poll_interval_seconds, 10);
    assert_eq!(config.ssh_timeout_seconds, 8);
    assert_eq!(config.history_points, 60);
    assert_eq!(config.top_process_count, 5);
    assert!(!config.alerts.overheating.enabled);
    assert_eq!(config.alerts.overheating.temperature_c, 85.0);
    assert!(!config.alerts.memory.enabled);
    assert_eq!(config.alerts.memory.used_percent, 90.0);
    assert!(!config.alerts.disconnect.enabled);
}

#[test]
fn config_parses_hosts_and_clamps_bounds() {
    let config = MonitorConfig::from_json_str(
        r#"{
            "enabled": true,
            "pollIntervalSeconds": 1,
            "sshTimeoutSeconds": 999,
            "historyPoints": 9999,
            "topProcessCount": 0,
            "hosts": [
                {"id": " workstation ", "name": "  Work Station  ", "sshAlias": " workstation-alias "},
                {"id": "tailnet", "name": "", "sshAlias": "user@host.tailnet.ts.net", "remoteCommand": "/usr/bin/keyriven-monitor"}
            ],
            "alerts": {
                "overheating": {"enabled": true, "temperatureC": 5},
                "memory": {"usedPercent": 500},
                "disconnect": {"enabled": true}
            }
        }"#,
    )
    .unwrap();
    assert!(config.enabled);
    assert_eq!(config.poll_interval_seconds, 5);
    assert_eq!(config.ssh_timeout_seconds, 30);
    assert_eq!(config.history_points, 240);
    assert_eq!(config.top_process_count, 1);
    assert_eq!(config.hosts.len(), 2);
    assert_eq!(config.hosts[0].id, "workstation");
    assert_eq!(config.hosts[0].name, "Work Station");
    assert_eq!(config.hosts[0].ssh_alias, "workstation-alias");
    assert_eq!(config.hosts[0].remote_command, "keyriven-monitor");
    assert_eq!(config.hosts[1].name, "user@host.tailnet.ts.net");
    assert_eq!(config.hosts[1].remote_command, "/usr/bin/keyriven-monitor");
    assert!(config.alerts.overheating.enabled);
    assert_eq!(config.alerts.overheating.temperature_c, 30.0);
    assert!(!config.alerts.memory.enabled);
    assert_eq!(config.alerts.memory.used_percent, 100.0);
    assert!(config.alerts.disconnect.enabled);

    let high = MonitorConfig::from_json_str(
        r#"{"pollIntervalSeconds": 9999, "sshTimeoutSeconds": 0, "historyPoints": 1,
            "topProcessCount": 99, "alerts": {"overheating": {"temperatureC": 999}}}"#,
    )
    .unwrap();
    assert_eq!(high.poll_interval_seconds, 300);
    assert_eq!(high.ssh_timeout_seconds, 2);
    assert_eq!(high.history_points, 10);
    assert_eq!(high.top_process_count, 10);
    assert_eq!(high.alerts.overheating.temperature_c, 110.0);
}

#[test]
fn config_rejects_unsafe_host_values() {
    let bad_configs = [
        "[]",
        "{not json",
        r#"{"hosts":[{"id":"a","sshAlias":"bad host"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host;rm -rf /"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host$(whoami)"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host`id`"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"-oProxyCommand=sh"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host\nother"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":""}]}"#,
        r#"{"hosts":[{"id":"bad id","sshAlias":"host"}]}"#,
        r#"{"hosts":[{"id":"dup","sshAlias":"one"},{"id":"dup","sshAlias":"two"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"keyriven-monitor --json"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"sh -c id"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"-keyriven-monitor"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"bin/../evil"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"~/keyriven-monitor"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"keyriven-monitor;id"}]}"#,
        r#"{"hosts":[{"id":"a","sshAlias":"host","remoteCommand":"$(id)"}]}"#,
    ];
    for text in bad_configs {
        assert!(
            MonitorConfig::from_json_str(text).is_err(),
            "expected rejection for {text}"
        );
    }

    let hosts: Vec<Value> = (0..17)
        .map(|index| json!({"id": format!("host{index}"), "sshAlias": format!("host{index}")}))
        .collect();
    let too_many = json!({"hosts": hosts}).to_string();
    assert!(MonitorConfig::from_json_str(&too_many)
        .unwrap_err()
        .contains("at most 16 hosts"));

    let oversized = format!(r#"{{"hosts":[],"padding":"{}"}}"#, "x".repeat(70_000));
    assert!(MonitorConfig::from_json_str(&oversized)
        .unwrap_err()
        .contains("64 KiB"));

    let good = MonitorConfig::from_json_str(
        r#"{"hosts":[
            {"id":"lan","sshAlias":"192.168.1.20"},
            {"id":"tailscale","sshAlias":"workstation.tailnet.ts.net"},
            {"id":"alias","sshAlias":"workstation"},
            {"id":"user","sshAlias":"user@workstation"},
            {"id":"local-helper","sshAlias":"host","remoteCommand":"./keyriven-monitor"}
        ]}"#,
    )
    .unwrap();
    assert_eq!(good.hosts.len(), 5);
}

// ---------------------------------------------------------------------------
// Snapshot validation / sanitization
// ---------------------------------------------------------------------------

#[test]
fn snapshot_roundtrips_and_is_bounded() {
    let snapshot = fixture_snapshot();
    let json = serde_json::to_string(&snapshot).unwrap();
    let parsed = parse_snapshot_payload(&json).unwrap();
    assert_eq!(parsed, snapshot);

    let minimal = parse_snapshot_payload(r#"{"schemaVersion":1}"#).unwrap();
    assert_eq!(minimal.schema_version, 1);
    assert!(minimal.memory.is_none());
    assert!(minimal.processes.is_empty());

    for invalid in [
        "",
        "not json",
        "[]",
        r#"{"schemaVersion":2}"#,
        r#"{"schemaVersion":1,"cpu":{"usagePercent":"high"}}"#,
        r#"{"schemaVersion":1,"battery":5}"#,
    ] {
        assert!(
            parse_snapshot_payload(invalid).is_err(),
            "expected invalid snapshot for {invalid}"
        );
    }
    let oversized = format!(
        r#"{{"schemaVersion":1,"missing":["{}"]}}"#,
        "a".repeat(270_000)
    );
    assert!(parse_snapshot_payload(&oversized)
        .unwrap_err()
        .contains("exceeds"));

    let mut hostile = snapshot;
    hostile.cpu.usage_percent = 250.0;
    hostile.cpu.temperature_c = Some(999.0);
    hostile.cpu.cores = 99_999;
    hostile.host.hostname = "bad\u{0000}name\nwith-control".to_owned();
    if let Some(memory) = hostile.memory.as_mut() {
        memory.used_bytes = u64::MAX;
        memory.used_percent = -5.0;
    }
    if let Some(battery) = hostile.battery.as_mut() {
        battery.capacity_percent = Some(400.0);
        battery.status = "Charging\n".to_owned();
    }
    hostile.processes = (0..20)
        .map(|index| ProcessMetrics {
            pid: index,
            name: format!("proc-{index}\u{0007}"),
            cpu_percent: 500.0,
            memory_percent: -1.0,
            rss_bytes: 1,
        })
        .collect();
    hostile.missing = (0..40)
        .map(|index| format!("sensor-{index}"))
        .chain(std::iter::once("sensor-0".to_owned()))
        .collect();
    let sanitized = parse_snapshot_payload(&serde_json::to_string(&hostile).unwrap()).unwrap();
    assert_eq!(sanitized.cpu.usage_percent, 100.0);
    assert_eq!(sanitized.cpu.temperature_c, None);
    assert_eq!(sanitized.cpu.cores, 1_024);
    assert!(!sanitized.host.hostname.contains('\n'));
    assert!(!sanitized.host.hostname.contains('\u{0000}'));
    let memory = sanitized.memory.as_ref().unwrap();
    assert_eq!(memory.used_bytes, memory.total_bytes);
    assert_eq!(memory.used_percent, 0.0);
    let battery = sanitized.battery.as_ref().unwrap();
    assert_eq!(battery.capacity_percent, Some(100.0));
    assert_eq!(battery.status, "Charging");
    assert_eq!(sanitized.processes.len(), MAX_PROCESSES);
    assert_eq!(sanitized.processes[0].cpu_percent, 100.0);
    assert_eq!(sanitized.processes[0].memory_percent, 0.0);
    assert_eq!(sanitized.missing.len(), 16);
    assert_eq!(
        sanitized
            .missing
            .iter()
            .filter(|entry| entry.as_str() == "sensor-0")
            .count(),
        1
    );
}

// ---------------------------------------------------------------------------
// Opt-in alert evaluation
// ---------------------------------------------------------------------------

fn alert_request(snapshot: Option<HostSnapshot>, reachable: bool) -> AlertRequest {
    AlertRequest {
        alerts: MonitorAlertSettings::default(),
        host_id: "workstation".to_owned(),
        host_name: "Workstation".to_owned(),
        reachable,
        snapshot,
        previous_active: Vec::new(),
    }
}

fn hot_snapshot(temperature: f64, memory_percent: f64) -> HostSnapshot {
    let mut snapshot = fixture_snapshot();
    snapshot.cpu.temperature_c = Some(temperature);
    snapshot.memory.as_mut().unwrap().used_percent = memory_percent;
    snapshot
}

#[test]
fn alerts_are_off_by_default_even_above_thresholds() {
    let request = alert_request(Some(hot_snapshot(120.0, 99.9)), true);
    let evaluation = evaluate_alerts(&request).unwrap();
    assert!(evaluation.active.is_empty());
    assert!(evaluation.raised.is_empty());
    assert!(evaluation.cleared.is_empty());

    let offline = alert_request(None, false);
    assert!(evaluate_alerts(&offline).unwrap().active.is_empty());
}

#[test]
fn overheating_alert_triggers_and_clears_with_hysteresis() {
    let mut request = alert_request(Some(hot_snapshot(90.0, 10.0)), true);
    request.alerts.overheating.enabled = true;
    request.alerts.overheating.temperature_c = 85.0;
    let first = evaluate_alerts(&request).unwrap();
    assert_eq!(first.active.len(), 1);
    assert_eq!(first.active[0].kind, ALERT_KIND_OVERHEATING);
    assert_eq!(first.active[0].host_id, "workstation");
    assert_eq!(first.active[0].title, "Workstation is overheating");
    assert_eq!(
        first.active[0].detail,
        "CPU temperature 90.0 °C (threshold 85 °C)"
    );
    assert_eq!(first.active[0].severity, "warning");
    assert_eq!(first.raised, first.active);
    assert!(first.cleared.is_empty());

    // Exactly at threshold triggers; hysteresis keeps it active at 83 °C.
    request.snapshot = Some(hot_snapshot(83.0, 10.0));
    request.previous_active = vec!["overheating".to_owned()];
    let held = evaluate_alerts(&request).unwrap();
    assert_eq!(held.active.len(), 1);
    assert!(held.raised.is_empty());

    request.snapshot = Some(hot_snapshot(81.9, 10.0));
    let cleared = evaluate_alerts(&request).unwrap();
    assert!(cleared.active.is_empty());
    assert!(cleared.raised.is_empty());
    assert_eq!(cleared.cleared, vec!["overheating"]);

    // Missing temperature sensor never alerts and clears a stale alert.
    request.snapshot = Some(hot_snapshot(95.0, 10.0));
    request.snapshot.as_mut().unwrap().cpu.temperature_c = None;
    let missing = evaluate_alerts(&request).unwrap();
    assert!(missing.active.is_empty());
    assert_eq!(missing.cleared, vec!["overheating"]);
}

#[test]
fn memory_alert_triggers_and_clears_with_hysteresis() {
    let mut request = alert_request(Some(hot_snapshot(40.0, 95.0)), true);
    request.alerts.memory.enabled = true;
    request.alerts.memory.used_percent = 90.0;
    let raised = evaluate_alerts(&request).unwrap();
    assert_eq!(raised.active.len(), 1);
    assert_eq!(raised.active[0].kind, ALERT_KIND_MEMORY);
    assert_eq!(raised.active[0].title, "Workstation is low on memory");
    assert_eq!(raised.active[0].detail, "RAM 95% used (threshold 90%)");
    assert_eq!(raised.active[0].severity, "warning");
    assert_eq!(raised.raised.len(), 1);

    request.previous_active = vec!["memory".to_owned()];
    request.snapshot = Some(hot_snapshot(40.0, 88.5));
    assert_eq!(evaluate_alerts(&request).unwrap().active.len(), 1);

    request.snapshot = Some(hot_snapshot(40.0, 87.9));
    let cleared = evaluate_alerts(&request).unwrap();
    assert!(cleared.active.is_empty());
    assert_eq!(cleared.cleared, vec!["memory"]);

    // No memory data = no alert.
    request.snapshot.as_mut().unwrap().memory = None;
    assert!(evaluate_alerts(&request).unwrap().active.is_empty());
}

#[test]
fn disconnect_alert_and_failed_poll_clears_sensor_alerts() {
    let mut request = alert_request(None, false);
    request.alerts.disconnect.enabled = true;
    let offline = evaluate_alerts(&request).unwrap();
    assert_eq!(offline.active.len(), 1);
    assert_eq!(offline.active[0].kind, ALERT_KIND_DISCONNECT);
    assert_eq!(offline.active[0].title, "Workstation is unreachable");
    assert_eq!(offline.active[0].severity, "critical");
    assert_eq!(offline.raised.len(), 1);
    assert!(offline.cleared.is_empty());

    // A failed poll after sensor alerts clears those and raises disconnect.
    request.alerts.overheating.enabled = true;
    request.alerts.memory.enabled = true;
    request.previous_active = vec!["memory".to_owned(), "overheating".to_owned()];
    let failed = evaluate_alerts(&request).unwrap();
    assert_eq!(failed.active.len(), 1);
    assert_eq!(failed.active[0].kind, "disconnect");
    assert_eq!(failed.raised.len(), 1);
    assert_eq!(failed.cleared, vec!["overheating", "memory"]);

    // Recovery clears the disconnect alert and can raise fresh sensor alerts.
    request.reachable = true;
    request.snapshot = Some(hot_snapshot(95.0, 96.0));
    request.previous_active = vec!["disconnect".to_owned()];
    let recovered = evaluate_alerts(&request).unwrap();
    let kinds: Vec<&str> = recovered.active.iter().map(|a| a.kind.as_str()).collect();
    assert_eq!(kinds, vec!["overheating", "memory"]);
    assert_eq!(recovered.raised.len(), 2);
    assert_eq!(recovered.cleared, vec!["disconnect"]);
    assert_eq!(recovered.active[0].host_id, "workstation");
    assert_eq!(recovered.active[1].host_id, "workstation");

    // Disconnect disabled: a failed poll stays silent.
    request.alerts.disconnect.enabled = false;
    request.reachable = false;
    request.snapshot = None;
    request.previous_active = vec!["overheating".to_owned()];
    let silent = evaluate_alerts(&request).unwrap();
    assert!(silent.active.is_empty());
    assert_eq!(silent.cleared, vec!["overheating"]);
}

#[test]
fn alert_request_validation_and_json_envelope() {
    let mut request = alert_request(Some(hot_snapshot(90.0, 10.0)), true);
    request.host_id = String::new();
    assert!(evaluate_alerts(&request).unwrap_err().contains("hostId"));

    // Host name falls back to id, thresholds are clamped, unknown previous
    // kinds are ignored and never echoed in `cleared`.
    let request_json = json!({
        "alerts": {"overheating": {"enabled": true, "temperatureC": 999}},
        "hostId": "box",
        "hostName": "",
        "reachable": true,
        "snapshot": hot_snapshot(111.0, 10.0),
        "previousActive": ["bogus", "memory"]
    })
    .to_string();
    let evaluation = evaluate_alerts_request(&request_json).unwrap();
    assert_eq!(evaluation.active.len(), 1);
    assert_eq!(evaluation.active[0].kind, "overheating");
    assert_eq!(evaluation.active[0].title, "box is overheating");
    assert!(evaluation.active[0].detail.contains("threshold 110 °C"));
    assert_eq!(evaluation.cleared, vec!["memory"]);
    assert_eq!(evaluation.raised.len(), 1);

    assert!(evaluate_alerts_request("[]").is_err());
    assert!(evaluate_alerts_request("{bad").is_err());
}

// ---------------------------------------------------------------------------
// C ABI envelopes
// ---------------------------------------------------------------------------

unsafe fn take_json(ptr: *mut std::os::raw::c_char) -> Value {
    assert!(!ptr.is_null());
    let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
    unsafe { keyriven_core_string_free(ptr) };
    serde_json::from_str(&text).unwrap()
}

fn call_json(
    function: unsafe extern "C" fn(*const std::os::raw::c_char) -> *mut std::os::raw::c_char,
    input: Option<&str>,
) -> Value {
    match input {
        Some(text) => {
            let c_text = CString::new(text).unwrap();
            unsafe { take_json(function(c_text.as_ptr())) }
        }
        None => unsafe { take_json(function(std::ptr::null())) },
    }
}

#[test]
fn ffi_monitor_config_snapshot_and_alerts() {
    let ok_config = call_json(
        keyriven_core_monitor_config,
        Some(r#"{"enabled":true,"hosts":[{"id":"box","sshAlias":"box-alias"}]}"#),
    );
    assert_eq!(ok_config["ok"], true);
    assert_eq!(ok_config["config"]["enabled"], true);
    assert_eq!(ok_config["config"]["hosts"][0]["sshAlias"], "box-alias");
    assert_eq!(
        ok_config["config"]["hosts"][0]["remoteCommand"],
        "keyriven-monitor"
    );

    let bad_config = call_json(
        keyriven_core_monitor_config,
        Some(r#"{"hosts":[{"id":"box","sshAlias":"box;id"}]}"#),
    );
    assert_eq!(bad_config["ok"], false);
    assert!(bad_config["error"].as_str().unwrap().contains("sshAlias"));

    let null_config = call_json(keyriven_core_monitor_config, None);
    assert_eq!(null_config["ok"], false);

    let snapshot_json = serde_json::to_string(&fixture_snapshot()).unwrap();
    let ok_snapshot = call_json(keyriven_core_monitor_snapshot, Some(&snapshot_json));
    assert_eq!(ok_snapshot["ok"], true);
    assert_eq!(
        ok_snapshot["snapshot"]["host"]["hostname"],
        "demo-workstation"
    );
    assert_eq!(ok_snapshot["snapshot"]["battery"]["cycleCount"], 123);
    let bad_snapshot = call_json(
        keyriven_core_monitor_snapshot,
        Some(r#"{"schemaVersion":9}"#),
    );
    assert_eq!(bad_snapshot["ok"], false);
    assert!(bad_snapshot["error"]
        .as_str()
        .unwrap()
        .contains("schemaVersion"));

    let mut alert_snapshot = fixture_snapshot();
    alert_snapshot.memory.as_mut().unwrap().used_percent = 60.0;
    let alert_request_json = json!({
        "alerts": {"memory": {"enabled": true, "usedPercent": 50}},
        "hostId": "workstation",
        "hostName": "Workstation",
        "reachable": true,
        "snapshot": alert_snapshot,
        "previousActive": []
    })
    .to_string();
    let alerts = call_json(keyriven_core_monitor_alerts, Some(&alert_request_json));
    assert_eq!(alerts["ok"], true);
    assert_eq!(alerts["active"][0]["kind"], "memory");
    assert_eq!(alerts["raised"].as_array().unwrap().len(), 1);
    assert_eq!(alerts["cleared"].as_array().unwrap().len(), 0);
    let bad_alerts = call_json(keyriven_core_monitor_alerts, Some("[]"));
    assert_eq!(bad_alerts["ok"], false);
}

// ---------------------------------------------------------------------------
// Helper CLI
// ---------------------------------------------------------------------------

fn helper_binary() -> &'static str {
    env!("CARGO_BIN_EXE_keyriven-monitor")
}

#[test]
fn helper_cli_emits_fixture_json() {
    let root = fixture_root();
    let output = Command::new(helper_binary())
        .args([
            "--root",
            root.to_str().unwrap(),
            "--interval-ms",
            "10",
            "--top",
            "2",
            "--json",
        ])
        .output()
        .expect("run keyriven-monitor");
    assert!(
        output.status.success(),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["schemaVersion"], 1);
    assert_eq!(value["host"]["hostname"], "demo-workstation");
    assert_eq!(value["battery"]["capacityPercent"], 82.0);
    assert_eq!(value["battery"]["cycleCount"], 123);
    assert_eq!(value["processes"].as_array().unwrap().len(), 2);
    assert_eq!(value["cpu"]["temperatureC"], 54.0);

    let pretty = Command::new(helper_binary())
        .args([
            "--root",
            root.to_str().unwrap(),
            "--interval-ms",
            "10",
            "--pretty",
        ])
        .output()
        .unwrap();
    assert!(pretty.status.success());
    let pretty_text = String::from_utf8(pretty.stdout).unwrap();
    assert!(pretty_text.starts_with("{\n"));
    let parsed: Value = serde_json::from_str(&pretty_text).unwrap();
    assert_eq!(parsed["schemaVersion"], 1);
}

#[test]
fn helper_cli_handles_help_version_and_bad_arguments() {
    let help = Command::new(helper_binary())
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Usage: keyriven-monitor"));
    assert!(help_text.contains("read-only"));

    let version = Command::new(helper_binary())
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert!(String::from_utf8(version.stdout)
        .unwrap()
        .contains("keyriven-monitor"));

    for args in [
        vec!["--unknown"],
        vec!["--interval-ms", "fast"],
        vec!["--top"],
        vec!["--root"],
    ] {
        let output = Command::new(helper_binary()).args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "args: {args:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("keyriven-monitor:"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn helper_cli_collects_real_host_metrics() {
    let output = Command::new(helper_binary())
        .args(["--interval-ms", "10", "--top", "3"])
        .output()
        .expect("run keyriven-monitor");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_str(&String::from_utf8(output.stdout).unwrap()).unwrap();
    assert_eq!(value["schemaVersion"], 1);
    assert!(value["collectedAt"].as_u64().unwrap() > 0);
    assert!(value["cpu"]["cores"].as_u64().unwrap() >= 1);
    assert!(value["cpu"]["usagePercent"].as_f64().unwrap() >= 0.0);
    assert!(value["cpu"]["usagePercent"].as_f64().unwrap() <= 100.0);
    assert!(value["memory"]["totalBytes"].as_u64().unwrap() > 0);
    assert!(value["disk"]["totalBytes"].as_u64().unwrap() > 0);
    assert!(value["processes"].as_array().unwrap().len() <= 3);
    assert!(!value["host"]["hostname"].as_str().unwrap().is_empty());
}
