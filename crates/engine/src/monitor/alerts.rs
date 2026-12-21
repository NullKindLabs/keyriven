//! Opt-in alert evaluation owned by the shared Rust core. Alerts are disabled
//! by default and evaluated deterministically from a fresh snapshot (or a
//! failed poll) plus the previous active alert kinds, which gives threshold
//! hysteresis and raised/cleared transitions without hidden state here.

use serde::{Deserialize, Serialize};

use crate::monitor::config::MonitorAlertSettings;
use crate::monitor::model::{
    clean_text, HostSnapshot, MonitorAlert, ALERT_KIND_DISCONNECT, ALERT_KIND_MEMORY,
    ALERT_KIND_OVERHEATING, ALERT_SEVERITY_CRITICAL, ALERT_SEVERITY_WARNING,
};

/// Overheating clears only after dropping this far below the threshold.
pub const TEMPERATURE_HYSTERESIS_C: f64 = 3.0;
/// Memory pressure clears only after dropping these percentage points below
/// the threshold.
pub const MEMORY_HYSTERESIS_PERCENT: f64 = 2.0;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlertRequest {
    pub alerts: MonitorAlertSettings,
    pub host_id: String,
    pub host_name: String,
    #[serde(default = "default_true")]
    pub reachable: bool,
    pub snapshot: Option<HostSnapshot>,
    pub previous_active: Vec<String>,
}

impl Default for AlertRequest {
    fn default() -> Self {
        Self {
            alerts: MonitorAlertSettings::default(),
            host_id: String::new(),
            host_name: String::new(),
            reachable: true,
            snapshot: None,
            previous_active: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AlertEvaluation {
    pub active: Vec<MonitorAlert>,
    pub raised: Vec<MonitorAlert>,
    pub cleared: Vec<String>,
}

fn canonical_previous(previous_active: &[String]) -> Vec<String> {
    let mut kinds: Vec<String> = Vec::new();
    for kind in [
        ALERT_KIND_OVERHEATING,
        ALERT_KIND_MEMORY,
        ALERT_KIND_DISCONNECT,
    ] {
        if previous_active.iter().any(|entry| entry == kind) && !kinds.iter().any(|k| k == kind) {
            kinds.push(kind.to_owned());
        }
    }
    kinds
}

/// Evaluate the active alerts for one host poll.
///
/// Rules (all opt-in):
/// - `overheating`: enabled and CPU temperature `>= temperatureC`. Hysteresis
///   clears at `< temperatureC - 3 °C`.
/// - `memory`: enabled and memory used `>= usedPercent`. Hysteresis clears at
///   `< usedPercent - 2`.
/// - `disconnect`: enabled and the host is unreachable/returned no snapshot.
///
/// A failed poll clears temperature/memory alerts because no fresh sensor
/// reading exists, and may raise the disconnect alert instead.
pub fn evaluate_alerts(request: &AlertRequest) -> Result<AlertEvaluation, String> {
    let host_id = clean_text(&request.host_id, 64);
    if host_id.is_empty() {
        return Err("hostId is required".to_owned());
    }
    let mut host_name = clean_text(&request.host_name, 64);
    if host_name.is_empty() {
        host_name = host_id.clone();
    }
    let alerts = request.alerts.clone().sanitized();
    let previous = canonical_previous(&request.previous_active);
    let was_active = |kind: &str| previous.iter().any(|entry| entry == kind);

    let mut active: Vec<MonitorAlert> = Vec::new();
    let offline = !request.reachable || request.snapshot.is_none();

    if offline {
        if alerts.disconnect.enabled {
            active.push(MonitorAlert {
                kind: ALERT_KIND_DISCONNECT.to_owned(),
                host_id: host_id.clone(),
                title: format!("{host_name} is unreachable"),
                detail: "Keyriven Monitor could not fetch metrics over SSH.".to_owned(),
                severity: ALERT_SEVERITY_CRITICAL.to_owned(),
            });
        }
    } else {
        let snapshot: &HostSnapshot = request.snapshot.as_ref().expect("checked above");
        if alerts.overheating.enabled {
            if let Some(temperature) = snapshot.cpu.temperature_c {
                let threshold = alerts.overheating.temperature_c;
                let triggered = if was_active(ALERT_KIND_OVERHEATING) {
                    temperature >= threshold - TEMPERATURE_HYSTERESIS_C
                } else {
                    temperature >= threshold
                };
                if triggered {
                    active.push(MonitorAlert {
                        kind: ALERT_KIND_OVERHEATING.to_owned(),
                        host_id: host_id.clone(),
                        title: format!("{host_name} is overheating"),
                        detail: format!(
                            "CPU temperature {temperature:.1} °C (threshold {threshold:.0} °C)"
                        ),
                        severity: ALERT_SEVERITY_WARNING.to_owned(),
                    });
                }
            }
        }
        if alerts.memory.enabled {
            if let Some(memory) = snapshot.memory.as_ref() {
                let threshold = alerts.memory.used_percent;
                let used = memory.used_percent;
                let triggered = if was_active(ALERT_KIND_MEMORY) {
                    used >= threshold - MEMORY_HYSTERESIS_PERCENT
                } else {
                    used >= threshold
                };
                if triggered {
                    active.push(MonitorAlert {
                        kind: ALERT_KIND_MEMORY.to_owned(),
                        host_id: host_id.clone(),
                        title: format!("{host_name} is low on memory"),
                        detail: format!("RAM {used:.0}% used (threshold {threshold:.0}%)"),
                        severity: ALERT_SEVERITY_WARNING.to_owned(),
                    });
                }
            }
        }
    }

    let raised: Vec<MonitorAlert> = active
        .iter()
        .filter(|alert| !was_active(&alert.kind))
        .cloned()
        .collect();
    let cleared: Vec<String> = previous
        .iter()
        .filter(|kind| !active.iter().any(|alert| &alert.kind == *kind))
        .cloned()
        .collect();
    Ok(AlertEvaluation {
        active,
        raised,
        cleared,
    })
}

/// Parse and validate an alert request JSON object, then evaluate alerts.
/// Used by the C ABI and tests; unknown previous kinds are ignored.
pub fn evaluate_alerts_request(request_json: &str) -> Result<AlertEvaluation, String> {
    if request_json.len() > 524_288 {
        return Err("alert request exceeds 512 KiB".to_owned());
    }
    let value: serde_json::Value = serde_json::from_str(request_json)
        .map_err(|err| format!("invalid alert request JSON: {err}"))?;
    if !value.is_object() {
        return Err("alert request root must be a JSON object".to_owned());
    }
    let request: AlertRequest =
        serde_json::from_value(value).map_err(|err| format!("invalid alert request: {err}"))?;
    evaluate_alerts(&request)
}
