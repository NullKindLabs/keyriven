//! End-to-end integration test for `keyriven-engine --wm-rpc`.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn wm_rpc_serves_capabilities_settings_and_conflict_plans_without_touching_host() {
    let dir = std::env::temp_dir().join(format!(
        "keyriven-wm-rpc-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_keyriven-engine"))
        .arg("--wm-rpc")
        .env("XDG_CONFIG_HOME", &dir)
        .env("XDG_SESSION_TYPE", "wayland")
        .env("WAYLAND_DISPLAY", "wayland-nonexistent")
        .env("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn keyriven-engine --wm-rpc");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut rpc = |req: Value| -> Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        assert!(stdout.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    };

    let caps = rpc(json!({"op": "capabilities"}));
    assert_eq!(caps["ok"], true);
    assert_eq!(caps["capabilities"]["platform"], "linux_wayland_gnome");

    let get = rpc(json!({"op": "settings_get"}));
    assert_eq!(get["ok"], true);
    assert_eq!(get["settings"]["enabled"], false);

    let set = rpc(json!({
        "op": "settings_set",
        "settings": {
            "enabled": true,
            "shortcuts": {
                "switcher_next": "ctrl+alt+tab",
                "switcher_prev": "ctrl+alt+shift+tab",
                "snap_left": "ctrl+alt+left",
                "snap_right": "ctrl+alt+right",
                "maximize": "ctrl+alt+up",
                "restore": "ctrl+alt+down"
            },
            "includeMinimizedInSwitcher": true
        }
    }));
    assert_eq!(set["ok"], true);

    let planned = rpc(json!({
        "op": "plan_shortcuts",
        "launcherHotkey": "<Control><Alt>space",
        "occupied": [
            {"chord": "<Control><Alt>Tab", "source": "GNOME shortcut 'switch-panels'"},
            {"chord": "<Control><Alt>Left", "source": "GNOME shortcut 'switch-to-workspace-left'"}
        ]
    }));
    assert_eq!(planned["ok"], true);
    let list = planned["shortcuts"].as_array().unwrap();
    let sw_next = list
        .iter()
        .find(|i| i["action"] == "switcher_next")
        .unwrap();
    assert_eq!(sw_next["status"], "conflict");
    let snap_left = list.iter().find(|i| i["action"] == "snap_left").unwrap();
    assert_eq!(snap_left["status"], "conflict");
    let snap_right = list.iter().find(|i| i["action"] == "snap_right").unwrap();
    assert_eq!(snap_right["status"], "ready");

    // Bad JSON recovers cleanly.
    drop(rpc);
    writeln!(stdin, "{{not json").unwrap();
    stdin.flush().unwrap();
    let mut bad = String::new();
    stdout.read_line(&mut bad).unwrap();
    let bad_val: Value = serde_json::from_str(&bad).unwrap();
    assert_eq!(bad_val["ok"], false);

    writeln!(stdin, "{}", json!({"op": "switcher_cancel"})).unwrap();
    stdin.flush().unwrap();
    let mut cancel_line = String::new();
    stdout.read_line(&mut cancel_line).unwrap();
    let cancel: Value = serde_json::from_str(&cancel_line).unwrap();
    assert_eq!(cancel["ok"], true);
    assert_eq!(cancel["decision"]["status"], "cancelled");

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());

    let persisted = dir.join("keyriven").join("window-management.json");
    assert!(persisted.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}
