//! Monitor configuration: opt-in, bounded and validated. Monitoring is off by
//! default; no host is contacted until the user enables it in their own config
//! file. Hosts are referenced by existing system SSH aliases/addresses, never
//! by credentials.

use serde::{Deserialize, Serialize};

use crate::monitor::model::{clamp_finite, clean_text};

pub const MIN_POLL_INTERVAL_SECONDS: u32 = 5;
pub const MAX_POLL_INTERVAL_SECONDS: u32 = 300;
pub const DEFAULT_POLL_INTERVAL_SECONDS: u32 = 10;

pub const MIN_SSH_TIMEOUT_SECONDS: u32 = 2;
pub const MAX_SSH_TIMEOUT_SECONDS: u32 = 30;
pub const DEFAULT_SSH_TIMEOUT_SECONDS: u32 = 8;

pub const MIN_HISTORY_POINTS: u32 = 10;
pub const MAX_HISTORY_POINTS: u32 = 240;
pub const DEFAULT_HISTORY_POINTS: u32 = 60;

pub const MIN_TOP_PROCESS_COUNT: u32 = 1;
pub const MAX_TOP_PROCESS_COUNT: u32 = 10;
pub const DEFAULT_TOP_PROCESS_COUNT: u32 = 5;

pub const MAX_HOSTS: usize = 16;

pub const DEFAULT_REMOTE_COMMAND: &str = "keyriven-monitor";
pub const MAX_REMOTE_COMMAND_BYTES: usize = 200;
pub const MAX_SSH_ALIAS_BYTES: usize = 253;

pub const DEFAULT_TEMPERATURE_C: f64 = 85.0;
pub const MIN_TEMPERATURE_C: f64 = 30.0;
pub const MAX_TEMPERATURE_C: f64 = 110.0;

pub const DEFAULT_MEMORY_PERCENT: f64 = 90.0;
pub const MIN_MEMORY_PERCENT: f64 = 50.0;
pub const MAX_MEMORY_PERCENT: f64 = 100.0;

fn default_remote_command() -> String {
    DEFAULT_REMOTE_COMMAND.to_owned()
}

fn default_temperature_c() -> f64 {
    DEFAULT_TEMPERATURE_C
}

fn default_memory_percent() -> f64 {
    DEFAULT_MEMORY_PERCENT
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitorConfig {
    pub enabled: bool,
    pub poll_interval_seconds: u32,
    pub ssh_timeout_seconds: u32,
    pub history_points: u32,
    pub top_process_count: u32,
    pub hosts: Vec<MonitorHostConfig>,
    pub alerts: MonitorAlertSettings,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            poll_interval_seconds: DEFAULT_POLL_INTERVAL_SECONDS,
            ssh_timeout_seconds: DEFAULT_SSH_TIMEOUT_SECONDS,
            history_points: DEFAULT_HISTORY_POINTS,
            top_process_count: DEFAULT_TOP_PROCESS_COUNT,
            hosts: Vec::new(),
            alerts: MonitorAlertSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitorHostConfig {
    pub id: String,
    pub name: String,
    /// An existing `~/.ssh/config` Host alias, `user@host`, LAN address or
    /// Tailscale MagicDNS name. Never contains shell metacharacters.
    pub ssh_alias: String,
    /// Executable name/path of the read-only helper on the remote host.
    /// Optional fixed arguments are not supported so no remote shell
    /// interpolation can be introduced from configuration.
    #[serde(default = "default_remote_command")]
    pub remote_command: String,
}

impl Default for MonitorHostConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            ssh_alias: String::new(),
            remote_command: default_remote_command(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitorAlertSettings {
    pub overheating: TemperatureAlertSettings,
    pub memory: MemoryAlertSettings,
    pub disconnect: DisconnectAlertSettings,
}

impl MonitorAlertSettings {
    /// Clamp thresholds while preserving the opt-in `enabled` flags.
    pub fn sanitized(mut self) -> Self {
        sanitize_alerts(&mut self);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct TemperatureAlertSettings {
    pub enabled: bool,
    #[serde(default = "default_temperature_c")]
    pub temperature_c: f64,
}

impl Default for TemperatureAlertSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            temperature_c: DEFAULT_TEMPERATURE_C,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryAlertSettings {
    pub enabled: bool,
    #[serde(default = "default_memory_percent")]
    pub used_percent: f64,
}

impl Default for MemoryAlertSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            used_percent: DEFAULT_MEMORY_PERCENT,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DisconnectAlertSettings {
    pub enabled: bool,
}

fn is_valid_host_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

/// Host aliases are passed as one argv element to `/usr/bin/ssh`. Reject
/// whitespace, option-looking values and shell metacharacters defensively even
/// though no local shell is involved.
fn is_valid_ssh_alias(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_SSH_ALIAS_BYTES
        && !text.starts_with('-')
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '@' | ':' | '-' | '+'))
}

/// The remote command is sent to the remote login shell by OpenSSH as a single
/// string. Restrict it to a bare executable path/name with no spaces, quotes,
/// variables, tilde or shell operators. No arguments are ever appended.
fn is_valid_remote_command(text: &str) -> bool {
    if text.is_empty()
        || text.len() > MAX_REMOTE_COMMAND_BYTES
        || text.starts_with('-')
        || !text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '/' | '-'))
    {
        return false;
    }
    !text.split('/').any(|segment| segment == "..")
}

fn sanitize_alerts(alerts: &mut MonitorAlertSettings) {
    alerts.overheating.temperature_c = clamp_finite(
        alerts.overheating.temperature_c,
        MIN_TEMPERATURE_C,
        MAX_TEMPERATURE_C,
        DEFAULT_TEMPERATURE_C,
    );
    alerts.memory.used_percent = clamp_finite(
        alerts.memory.used_percent,
        MIN_MEMORY_PERCENT,
        MAX_MEMORY_PERCENT,
        DEFAULT_MEMORY_PERCENT,
    );
}

impl MonitorConfig {
    /// Parse and validate config JSON. Omitted fields fall back to safe
    /// defaults (disabled, no hosts, all alerts off). Invalid host entries are
    /// reported instead of silently contacted.
    pub fn from_json_str(text: &str) -> Result<Self, String> {
        if text.len() > 65_536 {
            return Err("monitor config exceeds 64 KiB".to_owned());
        }
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| format!("invalid monitor config JSON: {err}"))?;
        if !value.is_object() {
            return Err("monitor config root must be a JSON object".to_owned());
        }
        let config: MonitorConfig = serde_json::from_value(value)
            .map_err(|err| format!("invalid monitor config: {err}"))?;
        config.sanitized()
    }

    /// Validate and clamp every configurable value.
    pub fn sanitized(mut self) -> Result<Self, String> {
        self.poll_interval_seconds = self
            .poll_interval_seconds
            .clamp(MIN_POLL_INTERVAL_SECONDS, MAX_POLL_INTERVAL_SECONDS);
        self.ssh_timeout_seconds = self
            .ssh_timeout_seconds
            .clamp(MIN_SSH_TIMEOUT_SECONDS, MAX_SSH_TIMEOUT_SECONDS);
        self.history_points = self
            .history_points
            .clamp(MIN_HISTORY_POINTS, MAX_HISTORY_POINTS);
        self.top_process_count = self
            .top_process_count
            .clamp(MIN_TOP_PROCESS_COUNT, MAX_TOP_PROCESS_COUNT);
        sanitize_alerts(&mut self.alerts);

        if self.hosts.len() > MAX_HOSTS {
            return Err(format!(
                "monitor config can define at most {MAX_HOSTS} hosts"
            ));
        }
        let mut seen_ids: Vec<String> = Vec::with_capacity(self.hosts.len());
        let mut hosts = Vec::with_capacity(self.hosts.len());
        for (index, host) in self.hosts.into_iter().enumerate() {
            let position = index + 1;
            let id = host.id.trim().to_owned();
            if !is_valid_host_id(&id) {
                return Err(format!(
                    "host {position}: id must be 1-64 characters of letters, digits, '.', '_' or '-'"
                ));
            }
            if seen_ids.iter().any(|seen| seen == &id) {
                return Err(format!("host {position}: duplicate id '{id}'"));
            }
            let alias = host.ssh_alias.trim().to_owned();
            if !is_valid_ssh_alias(&alias) {
                return Err(format!(
                    "host {position}: sshAlias must be an SSH alias, user@host or IP address without spaces, shell characters or a leading '-'"
                ));
            }
            let mut remote_command = host.remote_command.trim().to_owned();
            if remote_command.is_empty() {
                remote_command = DEFAULT_REMOTE_COMMAND.to_owned();
            }
            if !is_valid_remote_command(&remote_command) {
                return Err(format!(
                    "host {position}: remoteCommand must be a bare executable name or path (letters, digits, '.', '_', '/', '-') with no arguments"
                ));
            }
            let mut name = clean_text(&host.name, 64);
            if name.is_empty() {
                name = clean_text(&alias, 64);
            }
            seen_ids.push(id.clone());
            hosts.push(MonitorHostConfig {
                id,
                name,
                ssh_alias: alias,
                remote_command,
            });
        }
        self.hosts = hosts;
        // Automation only runs when explicitly enabled by the user.
        Ok(self)
    }
}
