//! Bounded parsing/validation of the helper's JSON metrics output. The macOS
//! client never trusts remote stdout directly; every snapshot goes through
//! this validator before it reaches UI models.

use crate::monitor::model::{sanitize_snapshot, HostSnapshot, SCHEMA_VERSION};

pub const MAX_SNAPSHOT_BYTES: usize = 262_144;

/// Parse and normalize one metrics snapshot JSON payload.
pub fn parse_snapshot_payload(payload: &str) -> Result<HostSnapshot, String> {
    if payload.trim().is_empty() {
        return Err("metrics output was empty".to_owned());
    }
    if payload.len() > MAX_SNAPSHOT_BYTES {
        return Err(format!("metrics output exceeds {MAX_SNAPSHOT_BYTES} bytes"));
    }
    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|err| format!("invalid metrics JSON: {err}"))?;
    if !value.is_object() {
        return Err("metrics JSON must be an object".to_owned());
    }
    let mut snapshot: HostSnapshot =
        serde_json::from_value(value).map_err(|err| format!("invalid metrics payload: {err}"))?;
    if snapshot.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "unsupported metrics schemaVersion {} (expected {SCHEMA_VERSION})",
            snapshot.schema_version
        ));
    }
    sanitize_snapshot(&mut snapshot);
    Ok(snapshot)
}
