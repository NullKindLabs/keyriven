//! End-to-end check of shortcut setup against the real `gsettings` binary
//! using GLib's isolated `keyfile` backend and a temp HOME/XDG_CONFIG_HOME.
//! It never talks to the live dconf session; the test also skips cleanly if
//! the GNOME media-keys schema is not installed on the test machine.

use keyriven::autostart::resolve_executable;
use keyriven::first_run::{apply_shortcut_choice, run_first_launch, SessionContext};
use keyriven::settings::Settings;
use keyriven::shortcut::{
    format_gvariant_string, format_gvariant_string_array, parse_gvariant_string,
    parse_gvariant_string_array, Chord, ProcessGSettings, SetupOutcome,
    CUSTOM_KEYBINDING_SCHEMA_PREFIX, CUSTOM_PATH, MEDIA_KEYS_SCHEMA,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "keyriven-real-gsettings-test-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn gs(args: &[&str]) -> Result<String, String> {
    let out = Command::new("gsettings")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[test]
fn isolated_keyfile_backend_end_to_end() {
    let root = temp_root();
    let home = root.join("home");
    let config = root.join("config");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    // Must be set before any gsettings child process is spawned. The
    // keyfile backend only writes under the temp XDG_CONFIG_HOME.
    std::env::set_var("GSETTINGS_BACKEND", "keyfile");
    std::env::set_var("HOME", &home);
    std::env::set_var("XDG_CONFIG_HOME", &config);

    let ok = gs(&["list-recursively", MEDIA_KEYS_SCHEMA]);
    if ok.is_err() {
        eprintln!("skipping: GNOME media-keys schema unavailable on this test machine");
        let _ = std::fs::remove_dir_all(&root);
        return;
    }

    // Three existing custom shortcuts occupy Alt+Space, Super+Space and
    // Ctrl+Space; only Ctrl+Alt+Space is free. This exercises real
    // gsettings writes/readback and GVariant quoting inside the isolated
    // keyfile backend without touching any live shortcut.
    let paths = [
        "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/other-alt/",
        "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/other-super/",
        "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/other-ctrl/",
    ];
    let bindings = ["<Alt>space", "<Super>space", "<Control>space"];
    let path_strings: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    gs(&[
        "set",
        MEDIA_KEYS_SCHEMA,
        "custom-keybindings",
        &format_gvariant_string_array(&path_strings),
    ])
    .unwrap();
    for (path, binding) in paths.iter().zip(bindings.iter()) {
        let schema = format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{path}");
        gs(&["set", &schema, "name", &format_gvariant_string("Other")]).unwrap();
        gs(&["set", &schema, "command", &format_gvariant_string("true")]).unwrap();
        gs(&["set", &schema, "binding", &format_gvariant_string(binding)]).unwrap();
    }

    let exe_path = root.join("bin/keyriven");
    std::fs::create_dir_all(exe_path.parent().unwrap()).unwrap();
    std::fs::write(&exe_path, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let exe = resolve_executable(None, Some(&exe_path));
    assert_eq!(exe.path, exe_path);

    let session = SessionContext {
        interactive: true,
        desktop: "ubuntu:GNOME".to_string(),
        config_home: config.clone(),
    };
    let settings_path = config.join("keyriven/settings.conf");
    let mut settings = Settings::default();
    let runner = ProcessGSettings::new();
    let report = run_first_launch(&mut settings, &settings_path, &session, &runner, &exe);
    match &report.shortcut {
        SetupOutcome::Configured {
            binding,
            label,
            path,
            reused_existing,
            ..
        } => {
            assert_eq!(binding, "<Control><Alt>space");
            assert_eq!(label, "Ctrl+Alt+Space");
            assert_eq!(path, CUSTOM_PATH);
            assert!(!reused_existing);
        }
        other => panic!("expected configured Ctrl+Alt+Space, got {other:?}"),
    }
    assert!(report.persisted);
    assert!(settings_path.exists());
    assert!(std::fs::read_to_string(&settings_path)
        .unwrap()
        .contains("shortcut_binding=<Control><Alt>space"));
    assert!(root.join("config/keyriven").exists());
    assert!(root.join("config/autostart/keyriven.desktop").exists());
    // Confirm the real keyfile backend stored what we verified.
    let raw_paths = gs(&["get", MEDIA_KEYS_SCHEMA, "custom-keybindings"]).unwrap();
    let stored_paths = parse_gvariant_string_array(&raw_paths).unwrap();
    assert_eq!(stored_paths.len(), 4);
    assert_eq!(stored_paths.iter().filter(|p| *p == CUSTOM_PATH).count(), 1);
    let schema = format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{CUSTOM_PATH}");
    let stored_command = parse_gvariant_string(&gs(&["get", &schema, "command"]).unwrap()).unwrap();
    let stored_binding = parse_gvariant_string(&gs(&["get", &schema, "binding"]).unwrap()).unwrap();
    assert_eq!(stored_command, exe.command);
    assert_eq!(stored_binding, "<Control><Alt>space");

    // Disabling removes only Keyriven's entry; the three other bindings stay.
    let outcome =
        apply_shortcut_choice(&mut settings, &settings_path, &session, &runner, &exe, None);
    assert_eq!(outcome, SetupOutcome::Disabled);
    let raw_paths = gs(&["get", MEDIA_KEYS_SCHEMA, "custom-keybindings"]).unwrap();
    let stored_paths = parse_gvariant_string_array(&raw_paths).unwrap();
    assert_eq!(stored_paths, path_strings);
    assert_eq!(stored_paths.len(), 3);
    assert!(!stored_paths.iter().any(|p| p == CUSTOM_PATH));

    // Manual choice with real gsettings works for a free chord.
    let chord = Chord::parse("<Super>j").unwrap();
    let outcome = apply_shortcut_choice(
        &mut settings,
        &settings_path,
        &session,
        &runner,
        &exe,
        Some(&chord),
    );
    assert!(matches!(outcome, SetupOutcome::Configured { .. }));
    let schema = format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{CUSTOM_PATH}");
    let stored_binding = parse_gvariant_string(&gs(&["get", &schema, "binding"]).unwrap()).unwrap();
    assert_eq!(stored_binding, "<Super>j");
    assert!(Path::new(&exe_path).exists());

    let _ = std::fs::remove_dir_all(&root);
}
