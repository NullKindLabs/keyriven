//! `keyriven-monitor` — read-only Linux JSON metrics helper bundled with
//! Keyriven. It is executed on monitored hosts (for example over the system
//! SSH client) and prints one JSON snapshot to stdout. It reads `/proc`,
//! `/sys`, `/etc/os-release` and `statvfs("/")`; it never writes files, opens
//! sockets, executes commands or needs root.

use keyriven_core::monitor::collect::{
    collect, CollectOptions, CollectRoot, DEFAULT_SAMPLE_INTERVAL_MS, DEFAULT_TOP_PROCESSES,
    MAX_SAMPLE_INTERVAL_MS, MAX_TOP_PROCESSES, MIN_SAMPLE_INTERVAL_MS,
};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "\
Usage: keyriven-monitor [--json] [--pretty] [--interval-ms N] [--top N] [--root DIR]

Print one read-only JSON snapshot of this Linux host for Keyriven Monitor.

Options:
  --json             Emit JSON (the default; accepted for explicit commands)
  --pretty           Pretty-print JSON instead of one compact line
  --interval-ms N    Sampling window for CPU/network/process rates (10-2000, default 250)
  --top N            Number of top processes to include (1-10, default 5)
  --root DIR         Read proc/, sys/ and etc/ below DIR (fixtures/testing)
  -h, --help         Show this help
  -V, --version      Show version

The helper is read-only: it reads /proc, /sys and /etc/os-release plus the
root filesystem's statvfs counters, and performs no network or shell activity.
";

struct Args {
    pretty: bool,
    interval_ms: u64,
    top: usize,
    root: Option<PathBuf>,
}

fn parse_u64(value: Option<&str>, flag: &str) -> Result<u64, String> {
    let Some(raw) = value else {
        return Err(format!("{flag} requires a value"));
    };
    raw.parse::<u64>()
        .map_err(|_| format!("{flag} expects a non-negative integer (got '{raw}')"))
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Result<Args, String>, String> {
    let mut iter = args.into_iter();
    let mut parsed = Args {
        pretty: false,
        interval_ms: DEFAULT_SAMPLE_INTERVAL_MS,
        top: DEFAULT_TOP_PROCESSES,
        root: None,
    };
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => {}
            "--pretty" => parsed.pretty = true,
            "--help" | "-h" => return Ok(Err(USAGE.to_owned())),
            "--version" | "-V" => {
                return Ok(Err(format!(
                    "keyriven-monitor {}",
                    env!("CARGO_PKG_VERSION")
                )))
            }
            "--interval-ms" => {
                let value = parse_u64(iter.next().as_deref(), "--interval-ms")?;
                parsed.interval_ms = value.clamp(MIN_SAMPLE_INTERVAL_MS, MAX_SAMPLE_INTERVAL_MS);
            }
            "--top" => {
                let value = parse_u64(iter.next().as_deref(), "--top")?;
                parsed.top = (value as usize).clamp(1, MAX_TOP_PROCESSES);
            }
            "--root" => {
                let Some(value) = iter.next() else {
                    return Err("--root requires a directory".to_owned());
                };
                if value.is_empty() {
                    return Err("--root requires a non-empty directory".to_owned());
                }
                parsed.root = Some(PathBuf::from(value));
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}' (try keyriven-monitor --help)"
                ));
            }
        }
    }
    Ok(Ok(parsed))
}

fn main() -> std::process::ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Ok(args)) => args,
        Ok(Err(text)) => {
            println!("{text}");
            return std::process::ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("keyriven-monitor: {message}");
            return std::process::ExitCode::from(2);
        }
    };

    let mut options = CollectOptions {
        root: match &args.root {
            Some(root) => CollectRoot::fixture(root),
            None => CollectRoot::system(),
        },
        sample_interval: Duration::from_millis(args.interval_ms),
        top_processes: args.top,
        now_epoch_secs: None,
    };
    options = options.sanitized();
    let snapshot = collect(options);
    let json = if args.pretty {
        serde_json::to_string_pretty(&snapshot)
    } else {
        serde_json::to_string(&snapshot)
    };
    let json = match json {
        Ok(text) => text,
        Err(err) => {
            eprintln!("keyriven-monitor: could not encode snapshot: {err}");
            return std::process::ExitCode::from(1);
        }
    };

    let stdout = io::stdout();
    let mut writer = stdout.lock();
    let write_result = writeln!(writer, "{json}").and_then(|_| writer.flush());
    match write_result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("keyriven-monitor: write failed: {err}");
            std::process::ExitCode::from(1)
        }
    }
}
