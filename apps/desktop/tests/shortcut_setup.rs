//! Regression tests for first-launch GNOME shortcut setup using an
//! in-memory GSettings mock and isolated temp config/autostart directories.
//! No test talks to the live session's GSettings, shortcuts or autostart.

use keyriven::autostart::{autostart_path, resolve_executable, AutostartOutcome, Executable};
use keyriven::first_run::{
    apply_autostart_choice, apply_shortcut_choice, current_shortcut_status, mark_welcome_done,
    preferred_availability, reconcile_after_launch, run_first_launch, welcome_outcome,
    SessionContext,
};
use keyriven::settings::Settings;
use keyriven::shortcut::{
    format_gvariant_string, format_gvariant_string_array, parse_gvariant_string,
    parse_gvariant_string_array, Chord, CmdError, ConflictState, GSettingsRunner, SetupOutcome,
    CUSTOM_KEYBINDING_SCHEMA_PREFIX, CUSTOM_PATH, MEDIA_KEYS_SCHEMA,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// --- mock GSettings --------------------------------------------------------

#[derive(Clone, Default)]
struct MockEntry {
    name: String,
    command: String,
    binding: String,
}

struct MockState {
    builtin: HashMap<String, String>,
    list_errors: HashMap<String, CmdError>,
    custom_paths: Vec<String>,
    entries: HashMap<String, MockEntry>,
    fail_set: Option<CmdError>,
    ignore_binding_sets: bool,
    calls: Vec<String>,
    mutations: Vec<String>,
}

struct MockGSettings {
    inner: RefCell<MockState>,
}

fn no_schema(schema: &str) -> CmdError {
    CmdError {
        not_found: false,
        stderr: format!("No such schema \u{201c}{schema}\u{201d}"),
        status: Some(1),
    }
}

impl MockGSettings {
    fn new() -> Self {
        MockGSettings {
            inner: RefCell::new(MockState {
                builtin: HashMap::new(),
                list_errors: HashMap::new(),
                custom_paths: Vec::new(),
                entries: HashMap::new(),
                fail_set: None,
                ignore_binding_sets: false,
                calls: Vec::new(),
                mutations: Vec::new(),
            }),
        }
    }

    /// Recorded read-only fixture from the target Ubuntu GNOME Wayland
    /// laptop: Alt+Space is activate-window-menu, Super+Space is the input
    /// source switch, and IBus claims Ctrl+Space/Super+Space as hotkeys.
    fn laptop() -> Self {
        let mock = Self::new();
        {
            let mut st = mock.inner.borrow_mut();
            st.builtin.insert(
                "org.gnome.desktop.wm.keybindings".to_string(),
                "org.gnome.desktop.wm.keybindings activate-window-menu ['<Alt>space']\n\
                 org.gnome.desktop.wm.keybindings switch-input-source ['<Super>space', 'XF86Keyboard']\n\
                 org.gnome.desktop.wm.keybindings switch-input-source-backward ['<Shift><Super>space', '<Shift>XF86Keyboard']\n\
                 org.gnome.desktop.wm.keybindings switch-windows ['<Alt>Tab']\n\
                 org.gnome.desktop.wm.keybindings show-desktop ['<Super>d']\n"
                    .to_string(),
            );
            st.builtin.insert(
                "org.gnome.shell.keybindings".to_string(),
                "org.gnome.shell.keybindings toggle-overview @as []\n\
                 org.gnome.shell.keybindings toggle-quick-settings ['<Super>s']\n"
                    .to_string(),
            );
            st.builtin.insert(
                "org.gnome.mutter.keybindings".to_string(),
                "org.gnome.mutter.keybindings switch-monitor ['<Super>p', 'XF86Display']\n"
                    .to_string(),
            );
            st.builtin.insert(
                "org.gnome.mutter.wayland.keybindings".to_string(),
                "org.gnome.mutter.wayland.keybindings restore-shortcuts ['<Super>Escape']\n"
                    .to_string(),
            );
            st.builtin.insert(
                MEDIA_KEYS_SCHEMA.to_string(),
                "org.gnome.settings-daemon.plugins.media-keys custom-keybindings @as []\n\
                 org.gnome.settings-daemon.plugins.media-keys help ['', '<Super>F1']\n\
                 org.gnome.settings-daemon.plugins.media-keys terminal ['<Primary><Alt>t']\n\
                 org.gnome.settings-daemon.plugins.media-keys screensaver ['<Super>l']\n"
                    .to_string(),
            );
            st.builtin.insert(
                "org.freedesktop.ibus.general.hotkey".to_string(),
                "org.freedesktop.ibus.general.hotkey next-engine ['Alt+Shift_L']\n\
                 org.freedesktop.ibus.general.hotkey trigger ['Control+space', 'Zenkaku_Hankaku', 'Alt+Kanji', 'Alt+grave', 'Hangul', 'Alt+Release+Alt_R']\n\
                 org.freedesktop.ibus.general.hotkey triggers ['<Super>space']\n"
                    .to_string(),
            );
        }
        mock
    }

    fn with_empty_wm() -> Self {
        let mock = Self::new();
        {
            let mut st = mock.inner.borrow_mut();
            st.builtin.insert(
                "org.gnome.desktop.wm.keybindings".to_string(),
                "org.gnome.desktop.wm.keybindings switch-windows ['<Alt>Tab']\n".to_string(),
            );
            st.builtin.insert(
                "org.gnome.shell.keybindings".to_string(),
                "org.gnome.shell.keybindings toggle-overview @as []\n".to_string(),
            );
            st.builtin.insert(
                "org.gnome.mutter.keybindings".to_string(),
                "org.gnome.mutter.keybindings switch-monitor ['<Super>p']\n".to_string(),
            );
            st.builtin.insert(
                "org.gnome.mutter.wayland.keybindings".to_string(),
                "org.gnome.mutter.wayland.keybindings restore-shortcuts ['<Super>Escape']\n"
                    .to_string(),
            );
            st.builtin.insert(
                MEDIA_KEYS_SCHEMA.to_string(),
                "org.gnome.settings-daemon.plugins.media-keys help ['']\n".to_string(),
            );
        }
        mock
    }

    fn add_builtin(&self, schema: &str, line: &str) {
        let mut st = self.inner.borrow_mut();
        let entry = st.builtin.entry(schema.to_string()).or_default();
        if !entry.contains(line) {
            if !entry.is_empty() {
                entry.push('\n');
            }
            entry.push_str(line);
        }
    }

    fn add_custom(&self, path: &str, name: &str, command: &str, binding: &str) {
        let mut st = self.inner.borrow_mut();
        if !st.custom_paths.iter().any(|p| p == path) {
            st.custom_paths.push(path.to_string());
        }
        st.entries.insert(
            path.to_string(),
            MockEntry {
                name: name.to_string(),
                command: command.to_string(),
                binding: binding.to_string(),
            },
        );
    }

    /// Store keys for a path without adding it to `custom-keybindings`
    /// (simulates an inactive/orphaned or partially written entry).
    fn set_stored_entry(&self, path: &str, name: &str, command: &str, binding: &str) {
        let mut st = self.inner.borrow_mut();
        st.entries.insert(
            path.to_string(),
            MockEntry {
                name: name.to_string(),
                command: command.to_string(),
                binding: binding.to_string(),
            },
        );
    }

    fn custom_paths(&self) -> Vec<String> {
        self.inner.borrow().custom_paths.clone()
    }

    fn entry(&self, path: &str) -> MockEntry {
        self.inner
            .borrow()
            .entries
            .get(path)
            .cloned()
            .unwrap_or_default()
    }

    fn calls(&self) -> Vec<String> {
        self.inner.borrow().calls.clone()
    }

    fn mutations(&self) -> Vec<String> {
        self.inner.borrow().mutations.clone()
    }

    fn clear_calls(&self) {
        self.inner.borrow_mut().calls.clear();
        self.inner.borrow_mut().mutations.clear();
    }

    fn set_unknown_wm_error(&self) {
        self.inner.borrow_mut().list_errors.insert(
            "org.gnome.desktop.wm.keybindings".to_string(),
            CmdError {
                not_found: false,
                stderr: "Failed to read keybinding backend".to_string(),
                status: Some(1),
            },
        );
    }

    fn deny_all_writes(&self) {
        self.inner.borrow_mut().fail_set = Some(CmdError {
            not_found: false,
            stderr: "Permission denied: dconf is read-only".to_string(),
            status: Some(1),
        });
    }

    fn ignore_binding_sets(&self) {
        self.inner.borrow_mut().ignore_binding_sets = true;
    }
}

impl GSettingsRunner for MockGSettings {
    fn get(&self, schema: &str, key: &str) -> Result<String, CmdError> {
        let mut st = self.inner.borrow_mut();
        st.calls.push(format!("get {schema} {key}"));
        if schema == MEDIA_KEYS_SCHEMA && key == "custom-keybindings" {
            return Ok(format_gvariant_string_array(&st.custom_paths));
        }
        if let Some(path) = schema.strip_prefix(CUSTOM_KEYBINDING_SCHEMA_PREFIX) {
            let entry = st.entries.get(path).cloned().unwrap_or_default();
            let value = match key {
                "name" => entry.name,
                "command" => entry.command,
                "binding" => entry.binding,
                _ => return Err(no_schema(schema)),
            };
            return Ok(format_gvariant_string(&value));
        }
        Err(no_schema(schema))
    }

    fn set(&self, schema: &str, key: &str, value: &str) -> Result<(), CmdError> {
        let mut st = self.inner.borrow_mut();
        st.calls.push(format!("set {schema} {key} {value}"));
        if let Some(err) = &st.fail_set {
            return Err(err.clone());
        }
        st.mutations.push(format!("{schema} {key} {value}"));
        if schema == MEDIA_KEYS_SCHEMA && key == "custom-keybindings" {
            let paths = parse_gvariant_string_array(value).map_err(|e| CmdError {
                not_found: false,
                stderr: e,
                status: Some(1),
            })?;
            st.custom_paths = paths;
            return Ok(());
        }
        if let Some(path) = schema.strip_prefix(CUSTOM_KEYBINDING_SCHEMA_PREFIX) {
            if st.ignore_binding_sets && key == "binding" {
                return Ok(());
            }
            let parsed = parse_gvariant_string(value).map_err(|e| CmdError {
                not_found: false,
                stderr: e,
                status: Some(1),
            })?;
            let entry = st.entries.entry(path.to_string()).or_default();
            match key {
                "name" => entry.name = parsed,
                "command" => entry.command = parsed,
                "binding" => entry.binding = parsed,
                _ => return Err(no_schema(schema)),
            }
            return Ok(());
        }
        Err(no_schema(schema))
    }

    fn reset(&self, schema: &str, key: &str) -> Result<(), CmdError> {
        let mut st = self.inner.borrow_mut();
        st.calls.push(format!("reset {schema} {key}"));
        if let Some(err) = &st.fail_set {
            return Err(err.clone());
        }
        if let Some(path) = schema.strip_prefix(CUSTOM_KEYBINDING_SCHEMA_PREFIX) {
            if let Some(entry) = st.entries.get_mut(path) {
                match key {
                    "name" => entry.name.clear(),
                    "command" => entry.command.clear(),
                    "binding" => entry.binding.clear(),
                    _ => return Err(no_schema(schema)),
                }
            }
            return Ok(());
        }
        Err(no_schema(schema))
    }

    fn list_recursively(&self, schema: &str) -> Result<String, CmdError> {
        let mut st = self.inner.borrow_mut();
        st.calls.push(format!("list-recursively {schema}"));
        if let Some(err) = st.list_errors.get(schema) {
            return Err(err.clone());
        }
        st.builtin
            .get(schema)
            .cloned()
            .ok_or_else(|| no_schema(schema))
    }
}

// --- helpers ---------------------------------------------------------------

fn temp_root(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "keyriven-shortcut-test-{tag}-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn session(root: &Path, desktop: &str) -> SessionContext {
    SessionContext {
        interactive: true,
        desktop: desktop.to_string(),
        config_home: root.join("config"),
    }
}

fn gnome_session(root: &Path) -> SessionContext {
    session(root, "ubuntu:GNOME")
}

fn test_executable() -> Executable {
    resolve_executable(None, Some(Path::new("/opt/keyriven-test/bin/keyriven")))
}

fn settings_path(root: &Path) -> PathBuf {
    root.join("config").join("keyriven").join("settings.conf")
}

fn read_settings(root: &Path) -> Settings {
    Settings::load_from(&settings_path(root)).0
}

// --- tests -----------------------------------------------------------------

#[test]
fn laptop_conflicts_fall_back_to_ctrl_alt_space_and_persist() {
    let root = temp_root("laptop-fallback");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);

    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(!report.skipped);
    match &report.shortcut {
        SetupOutcome::Configured {
            binding,
            label,
            path,
            reused_existing,
            warning,
        } => {
            assert_eq!(binding, "<Control><Alt>space");
            assert_eq!(label, "Ctrl+Alt+Space");
            assert_eq!(path, CUSTOM_PATH);
            assert!(!reused_existing);
            assert!(warning.is_none());
        }
        other => panic!("expected fallback to Ctrl+Alt+Space, got {other:?}"),
    }
    assert!(report.persisted);
    assert!(report.save_error.is_none());
    assert!(report.shortcut.message().contains("verified"));

    // GSettings state verified: one custom path, correct keys/command.
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    let entry = mock.entry(CUSTOM_PATH);
    assert_eq!(entry.name, "Keyriven");
    assert_eq!(entry.command, exe.command);
    assert_eq!(entry.binding, "<Control><Alt>space");

    // Autostart installed via XDG autostart, verified, uses actual path.
    match &report.autostart {
        Some(AutostartOutcome::Enabled { path, already }) => {
            assert!(!already);
            assert_eq!(path, &autostart_path(&sess.config_home));
        }
        other => panic!("expected autostart enabled, got {other:?}"),
    }
    let autostart = std::fs::read_to_string(autostart_path(&sess.config_home)).unwrap();
    assert!(autostart.contains(&format!("Exec={} --autostart", exe.command)));

    // Settings persisted and round-trip.
    let persisted = read_settings(&root);
    assert!(persisted.first_launch_complete);
    assert!(!persisted.welcome_done);
    assert!(persisted.shortcut_enabled);
    assert_eq!(persisted.shortcut_binding, "<Control><Alt>space");
    assert!(persisted.autostart_enabled);

    // Restart: automatic setup does not run again, does not duplicate.
    mock.clear_calls();
    let mut reloaded = persisted.clone();
    let second = run_first_launch(&mut reloaded, &sp, &sess, &mock, &exe);
    assert!(second.skipped);
    assert_eq!(mock.calls(), Vec::<String>::new());
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    assert_eq!(mock.entry(CUSTOM_PATH).binding, "<Control><Alt>space");

    // Live verification after restart shows the persisted actual shortcut.
    let outcome = welcome_outcome(&persisted, &sess, &mock, &exe);
    assert!(matches!(
        outcome,
        SetupOutcome::Configured { ref label, .. } if label == "Ctrl+Alt+Space"
    ));

    // Mark welcome dismissed: persisted, no repeated welcome.
    let mut s = persisted.clone();
    mark_welcome_done(&mut s, &sp).unwrap();
    assert!(read_settings(&root).welcome_done);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fallback_order_and_all_taken_manual_choice_without_overwrite() {
    // Alt occupied -> Super chosen.
    let root = temp_root("alt-occupied");
    let mock = MockGSettings::with_empty_wm();
    mock.add_builtin(
        "org.gnome.desktop.wm.keybindings",
        "org.gnome.desktop.wm.keybindings activate-window-menu ['<Alt>space']",
    );
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(matches!(
        report.shortcut,
        SetupOutcome::Configured { ref binding, .. } if binding == "<Super>space"
    ));
    let _ = std::fs::remove_dir_all(&root);

    // Alt+Super occupied -> Ctrl chosen.
    let root = temp_root("alt-super");
    let mock = MockGSettings::laptop();
    // laptop has Alt via wm, Super via wm/ibus, Ctrl via IBus -> tests Ctrl+Alt.
    // For only Alt+Super occupied, rebuild without IBus Ctrl:
    let mock_alt_super = MockGSettings::with_empty_wm();
    mock_alt_super.add_builtin(
        "org.gnome.desktop.wm.keybindings",
        "org.gnome.desktop.wm.keybindings activate-window-menu ['<Alt>space']",
    );
    mock_alt_super.add_builtin(
        "org.gnome.desktop.wm.keybindings",
        "org.gnome.desktop.wm.keybindings switch-input-source ['<Super>space', 'XF86Keyboard']",
    );
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock_alt_super, &exe);
    assert!(matches!(
        report.shortcut,
        SetupOutcome::Configured { ref binding, .. } if binding == "<Control>space"
    ));
    let _ = std::fs::remove_dir_all(&root);
    let _ = mock;

    // All four taken: built-in Alt/Super, IBus Ctrl, custom Ctrl+Alt.
    let root = temp_root("all-taken");
    let mock = MockGSettings::laptop();
    let firefox_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/firefox/";
    mock.add_custom(firefox_path, "Firefox", "firefox", "<Control><Alt>space");
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::AllTaken { conflicts } => {
            let labels: Vec<&str> = conflicts.iter().map(|c| c.label.as_str()).collect();
            assert_eq!(
                labels,
                vec!["Alt+Space", "Super+Space", "Ctrl+Space", "Ctrl+Alt+Space"]
            );
            assert!(conflicts[0].source.contains("activate-window-menu"));
            assert!(conflicts[3].source.contains("Firefox"));
        }
        other => panic!("expected AllTaken, got {other:?}"),
    }
    // Existing custom binding untouched, nothing new added.
    assert_eq!(mock.custom_paths(), vec![firefox_path.to_string()]);
    assert_eq!(mock.entry(firefox_path).binding, "<Control><Alt>space");
    assert!(!mock.mutations().iter().any(|m| m.contains(CUSTOM_PATH)));
    // Settings persisted as completed, with no shortcut claimed.
    let persisted = read_settings(&root);
    assert!(persisted.first_launch_complete);
    assert!(persisted.shortcut_binding.is_empty());
    assert!(!persisted.welcome_done);

    // Manual choice: another occupied chord is rejected without overwrite.
    let alt = Chord::parse("<Alt>space").unwrap();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, Some(&alt));
    assert!(matches!(outcome, SetupOutcome::Conflict { .. }));
    assert!(matches!(read_settings(&root).shortcut_binding.as_str(), ""));
    assert_eq!(mock.entry(firefox_path).binding, "<Control><Alt>space");

    // Manual choice: free custom chord succeeds, verified, no duplicates.
    let custom = Chord::parse("<Super>k").unwrap();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, Some(&custom));
    match &outcome {
        SetupOutcome::Configured {
            binding,
            label,
            path,
            ..
        } => {
            assert_eq!(binding, "<Super>k");
            assert_eq!(label, "Super+K");
            assert_eq!(path, CUSTOM_PATH);
        }
        other => panic!("expected manual choice configured, got {other:?}"),
    }
    assert_eq!(
        mock.custom_paths(),
        vec![firefox_path.to_string(), CUSTOM_PATH.to_string()]
    );
    assert_eq!(mock.entry(firefox_path).binding, "<Control><Alt>space");
    assert_eq!(mock.entry(CUSTOM_PATH).binding, "<Super>k");
    let persisted = read_settings(&root);
    assert_eq!(persisted.shortcut_binding, "<Super>k");

    // Availability helper shows requests and occupied states.
    let availability = preferred_availability(&sess, &mock, &exe).unwrap();
    let states: Vec<ConflictState> = availability.iter().map(|(_, s)| s.clone()).collect();
    assert!(matches!(states[0], ConflictState::Taken(_)));
    assert!(matches!(states[1], ConflictState::Taken(_)));
    assert!(matches!(states[2], ConflictState::Taken(_)));
    assert!(matches!(states[3], ConflictState::Taken(_)));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn custom_shortcut_conflict_is_detected_and_preserved() {
    let root = temp_root("custom-conflict");
    let mock = MockGSettings::with_empty_wm();
    let other_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/term/";
    mock.add_custom(
        other_path,
        "Terminal custom",
        "gnome-terminal",
        "<Alt>space",
    );
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(matches!(
        report.shortcut,
        SetupOutcome::Configured { ref binding, .. } if binding == "<Super>space"
    ));
    // The existing custom binding was not overwritten or duplicated.
    assert_eq!(mock.entry(other_path).binding, "<Alt>space");
    assert_eq!(mock.entry(other_path).command, "gnome-terminal");
    assert_eq!(
        mock.custom_paths(),
        vec![other_path.to_string(), CUSTOM_PATH.to_string()]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn input_method_conflicts_are_respected() {
    let root = temp_root("ibus");
    let mock = MockGSettings::with_empty_wm();
    mock.add_builtin(
        "org.gnome.desktop.wm.keybindings",
        "org.gnome.desktop.wm.keybindings activate-window-menu ['<Alt>space']",
    );
    mock.add_builtin(
        "org.freedesktop.ibus.general.hotkey",
        "org.freedesktop.ibus.general.hotkey trigger ['Control+space']",
    );
    mock.add_builtin(
        "org.freedesktop.ibus.general.hotkey",
        "org.freedesktop.ibus.general.hotkey triggers ['<Super>space']",
    );
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(matches!(
        report.shortcut,
        SetupOutcome::Configured { ref binding, .. } if binding == "<Control><Alt>space"
    ));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unknown_sources_prevent_claiming_success() {
    let root = temp_root("unknown");
    let mock = MockGSettings::laptop();
    mock.set_unknown_wm_error();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Unknown { message } => {
            assert!(
                message.contains("org.gnome.desktop.wm.keybindings"),
                "{message}"
            );
        }
        other => panic!("expected Unknown, got {other:?}"),
    }
    // No shortcut mutation attempted; existing custom list untouched.
    assert!(mock.custom_paths().is_empty());
    assert!(!mock
        .mutations()
        .iter()
        .any(|m| m.contains(CUSTOM_KEYBINDING_SCHEMA_PREFIX)));
    // No success claimed in persisted settings.
    let persisted = read_settings(&root);
    assert!(persisted.first_launch_complete);
    assert!(persisted.shortcut_binding.is_empty());
    assert!(persisted.shortcut_enabled);
    // Manual choice also refuses while availability is unknown.
    let chord = Chord::parse("<Super>k").unwrap();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, Some(&chord));
    assert!(matches!(outcome, SetupOutcome::Unknown { .. }));
    assert!(mock.custom_paths().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn denial_and_failed_verification_do_not_claim_success() {
    // Denied by dconf/GSettings.
    let root = temp_root("denied");
    let mock = MockGSettings::laptop();
    mock.deny_all_writes();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Denied { message } => assert!(message.contains("Permission denied")),
        other => panic!("expected Denied, got {other:?}"),
    }
    assert!(mock.custom_paths().is_empty());
    let persisted = read_settings(&root);
    assert!(persisted.shortcut_binding.is_empty());
    assert!(persisted.first_launch_complete);
    // No repeated automatic attempt on next launch.
    mock.clear_calls();
    let mut s2 = persisted.clone();
    let second = run_first_launch(&mut s2, &sp, &sess, &mock, &exe);
    assert!(second.skipped);
    assert!(mock.calls().is_empty());
    let _ = std::fs::remove_dir_all(&root);

    // GSettings silently ignores our write: verification detects mismatch,
    // rolls back our own path and never claims success.
    let root = temp_root("verify-fail");
    let mock = MockGSettings::laptop();
    mock.ignore_binding_sets();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Failed { message } => {
            assert!(message.contains("verification failed"), "{message}");
        }
        other => panic!("expected verification failure, got {other:?}"),
    }
    assert!(mock.custom_paths().is_empty());
    assert!(mock.entry(CUSTOM_PATH).binding.is_empty());
    let persisted = read_settings(&root);
    assert!(persisted.shortcut_binding.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unsupported_desktop_and_noninteractive_launches_do_no_writes() {
    // Unsupported desktop: graceful message, no GSettings or autostart writes.
    let root = temp_root("kde");
    let mock = MockGSettings::laptop();
    let sess = session(&root, "KDE");
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(matches!(report.shortcut, SetupOutcome::Unsupported { .. }));
    assert!(report.autostart.is_none());
    assert!(mock.calls().is_empty());
    assert!(!autostart_path(&sess.config_home).exists());
    let persisted = read_settings(&root);
    assert!(persisted.first_launch_complete);
    assert!(persisted.shortcut_binding.is_empty());
    assert!(!persisted.autostart_enabled);
    let _ = std::fs::remove_dir_all(&root);

    // Headless / hidden / skipped invocation: no writes at all, no prompt
    // state persisted, so the next normal interactive launch still sets up.
    let root = temp_root("skip");
    let mock = MockGSettings::laptop();
    let mut sess = gnome_session(&root);
    sess.interactive = false;
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(report.skipped);
    assert!(mock.calls().is_empty());
    assert!(!autostart_path(&sess.config_home).exists());
    assert!(!sp.exists());
    assert!(!settings.first_launch_complete);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn existing_install_is_adopted_and_command_path_updated_without_duplicates() {
    // Legacy installer from setup-shortcut.sh: our path, command 'keyriven',
    // binding Super+Space (which also overlaps built-in input switching).
    let root = temp_root("existing");
    let mock = MockGSettings::laptop();
    mock.add_custom(CUSTOM_PATH, "Keyriven", "keyriven", "<Super>space");
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Configured {
            binding,
            label,
            path,
            reused_existing,
            warning,
        } => {
            assert_eq!(binding, "<Super>space");
            assert_eq!(label, "Super+Space");
            assert_eq!(path, CUSTOM_PATH);
            assert!(*reused_existing);
            assert!(warning.as_deref().unwrap_or("").contains("overlaps"));
        }
        other => panic!("expected existing binding adopted, got {other:?}"),
    }
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    let entry = mock.entry(CUSTOM_PATH);
    assert_eq!(entry.name, "Keyriven");
    assert_eq!(entry.command, exe.command);
    assert_eq!(entry.binding, "<Super>space");
    assert_eq!(read_settings(&root).shortcut_binding, "<Super>space");
    let _ = std::fs::remove_dir_all(&root);

    // Existing user-created "Keyriven" entry at a different path is adopted,
    // not duplicated at our canonical path.
    let root = temp_root("existing-other-path");
    let mock = MockGSettings::with_empty_wm();
    let other = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/my-keyriven/";
    mock.add_custom(other, "Keyriven", "keyriven", "<Super>k");
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let sess = gnome_session(&root);
    let exe = test_executable();
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Configured {
            binding,
            path,
            reused_existing,
            warning,
            ..
        } => {
            assert_eq!(binding, "<Super>k");
            assert_eq!(path, other);
            assert!(*reused_existing);
            assert!(warning.is_none());
        }
        other => panic!("expected adopted other path, got {other:?}"),
    }
    assert_eq!(mock.custom_paths(), vec![other.to_string()]);
    assert_eq!(mock.entry(other).command, exe.command);
    assert!(mock.entry(CUSTOM_PATH).binding.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn existing_ctrl_space_binding_is_adopted_with_overlap_warning() {
    // Laptop fixture has IBus trigger Ctrl+Space; a legitimate existing
    // Keyriven binding there must still be adopted unchanged with a warning.
    let root = temp_root("existing-ctrl-space-warning");
    let mock = MockGSettings::laptop();
    mock.add_custom(CUSTOM_PATH, "Keyriven", "keyriven", "<Control>space");
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Configured {
            binding,
            label,
            path,
            reused_existing,
            warning,
        } => {
            assert_eq!(binding, "<Control>space");
            assert_eq!(label, "Ctrl+Space");
            assert_eq!(path, CUSTOM_PATH);
            assert!(*reused_existing);
            let warning = warning.as_deref().unwrap_or("");
            assert!(warning.contains("overlaps"), "{warning}");
            assert!(warning.contains("IBus"), "{warning}");
        }
        other => panic!("expected existing Ctrl+Space adopted with warning, got {other:?}"),
    }
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    let entry = mock.entry(CUSTOM_PATH);
    assert_eq!(entry.name, "Keyriven");
    assert_eq!(entry.command, exe.command);
    assert_eq!(entry.binding, "<Control>space");
    assert_eq!(read_settings(&root).shortcut_binding, "<Control>space");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn foreign_canonical_entry_is_never_overwritten_or_disabled() {
    let root = temp_root("foreign-canonical");
    let mock = MockGSettings::laptop();
    // Occupies both the canonical path and the chord Keyriven would pick.
    mock.add_custom(CUSTOM_PATH, "Firefox", "firefox", "<Control><Alt>space");
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Failed { message } => {
            assert!(message.contains("occupied"), "{message}");
            assert!(message.contains(CUSTOM_PATH), "{message}");
            assert!(message.contains("GNOME Settings"), "{message}");
        }
        other => panic!("expected occupied canonical path failure, got {other:?}"),
    }
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    let entry = mock.entry(CUSTOM_PATH);
    assert_eq!(entry.name, "Firefox");
    assert_eq!(entry.command, "firefox");
    assert_eq!(entry.binding, "<Control><Alt>space");
    assert!(
        mock.mutations().is_empty(),
        "foreign canonical entry must not be written: {:?}",
        mock.mutations()
    );
    let persisted = read_settings(&root);
    assert!(persisted.shortcut_binding.is_empty());

    // Manual apply also refuses to overwrite the foreign canonical entry.
    let chord = Chord::parse("<Super>j").unwrap();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, Some(&chord));
    match outcome {
        SetupOutcome::Failed { message } => {
            assert!(message.contains("occupied"), "{message}");
            assert!(message.contains(CUSTOM_PATH), "{message}");
        }
        other => panic!("expected occupied canonical failure, got {other:?}"),
    }
    assert_eq!(mock.entry(CUSTOM_PATH).name, "Firefox");
    assert_eq!(mock.entry(CUSTOM_PATH).binding, "<Control><Alt>space");
    assert!(mock.mutations().is_empty(), "{:?}", mock.mutations());

    // Disable refuses to remove/reset the foreign canonical entry.
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, None);
    match outcome {
        SetupOutcome::Failed { message } => {
            assert!(message.contains("occupied"), "{message}");
            assert!(message.contains(CUSTOM_PATH), "{message}");
        }
        other => panic!("expected occupied canonical refusal on disable, got {other:?}"),
    }
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    assert_eq!(mock.entry(CUSTOM_PATH).name, "Firefox");
    assert_eq!(mock.entry(CUSTOM_PATH).command, "firefox");
    assert_eq!(mock.entry(CUSTOM_PATH).binding, "<Control><Alt>space");
    assert!(mock.mutations().is_empty(), "{:?}", mock.mutations());

    // Reconcile never adopts/updates a foreign canonical entry either.
    let mut reconcile_settings = persisted.clone();
    reconcile_settings.shortcut_enabled = true;
    reconcile_settings.shortcut_binding = "<Control><Alt>space".to_string();
    mock.clear_calls();
    let reconcile = reconcile_after_launch(&reconcile_settings, &sess, &mock, &exe);
    assert!(reconcile.shortcut_command_update.is_none());
    assert!(mock.mutations().is_empty(), "{:?}", mock.mutations());
    assert_eq!(mock.entry(CUSTOM_PATH).name, "Firefox");
    assert_eq!(mock.entry(CUSTOM_PATH).command, "firefox");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn inactive_and_ambiguous_canonical_entries_are_protected() {
    let cases: [(&str, bool, &str, &str, &str); 13] = [
        (
            "inactive-foreign",
            false,
            "Firefox",
            "firefox",
            "<Control><Alt>space",
        ),
        ("inactive-foreign-empty", false, "Other", "other", ""),
        ("inactive-partial", false, "Other", "", "<Alt>space"),
        (
            "inactive-keyriven-empty-binding",
            false,
            "Keyriven",
            "keyriven",
            "",
        ),
        (
            "inactive-keyriven-malformed-binding",
            false,
            "Keyriven",
            "keyriven",
            "Alt+Release+Alt_R",
        ),
        ("listed-empty", true, "", "", ""),
        (
            "listed-malformed",
            true,
            "Other",
            "other",
            "Alt+Release+Alt_R",
        ),
        ("listed-keyriven-inactive", true, "Keyriven", "keyriven", ""),
        (
            "listed-keyriven-malformed",
            true,
            "Keyriven",
            "keyriven",
            "Alt+Release+Alt_R",
        ),
        (
            "listed-keyriven-malformed-space",
            true,
            "Keyriven",
            "keyriven",
            "<Bogus>space",
        ),
        (
            "listed-mismatched-name",
            true,
            "Keyriven",
            "firefox",
            "<Super>k",
        ),
        (
            "listed-mismatched-command",
            true,
            "Firefox",
            "keyriven",
            "<Super>k",
        ),
        (
            "listed-keyriven-wrong-command",
            true,
            "Keyriven",
            "/usr/bin/firefox",
            "<Super>k",
        ),
    ];
    for (tag, listed, name, command, binding) in cases {
        let root = temp_root(&format!("canonical-protect-{tag}"));
        let mock = MockGSettings::laptop();
        if listed {
            mock.add_custom(CUSTOM_PATH, name, command, binding);
        } else {
            mock.set_stored_entry(CUSTOM_PATH, name, command, binding);
        }
        let expected_paths = if listed {
            vec![CUSTOM_PATH.to_string()]
        } else {
            Vec::new()
        };
        let sess = gnome_session(&root);
        let exe = test_executable();
        let mut settings = Settings::default();
        let sp = settings_path(&root);
        let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
        match &report.shortcut {
            SetupOutcome::Failed { message } => {
                assert!(message.contains("occupied"), "{tag}: {message}");
                assert!(message.contains(CUSTOM_PATH), "{tag}: {message}");
                assert!(message.contains("GNOME Settings"), "{tag}: {message}");
            }
            other => panic!("{tag}: expected occupied canonical failure, got {other:?}"),
        }
        assert_eq!(mock.custom_paths(), expected_paths, "{tag}");
        let entry = mock.entry(CUSTOM_PATH);
        assert_eq!(entry.name, name, "{tag}");
        assert_eq!(entry.command, command, "{tag}");
        assert_eq!(entry.binding, binding, "{tag}");
        assert!(
            mock.mutations().is_empty(),
            "{tag}: unexpected mutations {:?}",
            mock.mutations()
        );

        // Disabling also never removes or resets a non-Keyriven/ambiguous slot.
        let mut disable_settings = Settings::default();
        let disable = apply_shortcut_choice(&mut disable_settings, &sp, &sess, &mock, &exe, None);
        match disable {
            SetupOutcome::Failed { message } => {
                assert!(message.contains("occupied"), "{tag}: {message}");
                assert!(message.contains(CUSTOM_PATH), "{tag}: {message}");
            }
            other => panic!("{tag}: expected occupied canonical refusal, got {other:?}"),
        }
        assert_eq!(mock.custom_paths(), expected_paths, "{tag}");
        let entry = mock.entry(CUSTOM_PATH);
        assert_eq!(entry.name, name, "{tag}");
        assert_eq!(entry.command, command, "{tag}");
        assert_eq!(entry.binding, binding, "{tag}");
        assert!(
            mock.mutations().is_empty(),
            "{tag}: disable mutated {:?}",
            mock.mutations()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn moved_keyriven_binding_is_adopted_while_foreign_canonical_is_untouched() {
    let root = temp_root("moved-plus-foreign-canonical");
    let mock = MockGSettings::laptop();
    mock.add_custom(CUSTOM_PATH, "Firefox", "firefox", "<Alt>space");
    let other = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/my-keyriven/";
    mock.add_custom(other, "Keyriven", "keyriven", "<Super>k");
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    match &report.shortcut {
        SetupOutcome::Configured {
            binding,
            path,
            reused_existing,
            ..
        } => {
            assert_eq!(binding, "<Super>k");
            assert_eq!(path, other);
            assert!(*reused_existing);
        }
        other => panic!("expected moved Keyriven adoption, got {other:?}"),
    }
    assert_eq!(
        mock.custom_paths(),
        vec![CUSTOM_PATH.to_string(), other.to_string()]
    );
    assert_eq!(mock.entry(other).name, "Keyriven");
    assert_eq!(mock.entry(other).command, exe.command);
    assert_eq!(mock.entry(other).binding, "<Super>k");
    let canonical = mock.entry(CUSTOM_PATH);
    assert_eq!(canonical.name, "Firefox");
    assert_eq!(canonical.command, "firefox");
    assert_eq!(canonical.binding, "<Alt>space");

    // Disabling removes only Keyriven's moved entry, leaving foreign canonical.
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, None);
    assert_eq!(outcome, SetupOutcome::Disabled);
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    let canonical = mock.entry(CUSTOM_PATH);
    assert_eq!(canonical.name, "Firefox");
    assert_eq!(canonical.command, "firefox");
    assert_eq!(canonical.binding, "<Alt>space");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconcile_updates_moved_executable_without_changing_chord() {
    let root = temp_root("reconcile");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    let persisted = read_settings(&root);
    assert_eq!(persisted.shortcut_binding, "<Control><Alt>space");

    // AppImage moved to a new path with spaces.
    let moved = resolve_executable(Some("/tmp/My Apps/keyriven-0.2.0.AppImage"), None);
    let report = reconcile_after_launch(&persisted, &sess, &mock, &moved);
    assert!(matches!(
        report.shortcut_command_update,
        Some(SetupOutcome::Configured { .. })
    ));
    assert_eq!(mock.custom_paths(), vec![CUSTOM_PATH.to_string()]);
    let entry = mock.entry(CUSTOM_PATH);
    assert_eq!(entry.binding, "<Control><Alt>space");
    assert_eq!(entry.command, moved.command);
    // Managed autostart entry updated to the new executable path too.
    let autostart = std::fs::read_to_string(autostart_path(&sess.config_home)).unwrap();
    assert!(autostart.contains(&format!("Exec={} --autostart", moved.command)));
    // Second reconcile is a no-op.
    let second = reconcile_after_launch(&persisted, &sess, &mock, &moved);
    assert!(second.shortcut_command_update.is_none());
    assert!(second.autostart_update.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn disable_removes_only_keyriven_binding_and_persists() {
    let root = temp_root("disable");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    let firefox_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/firefox/";
    mock.add_custom(firefox_path, "Firefox", "firefox", "<Alt>F1");
    // Re-run persisted settings state (first launch already done).
    let mut settings = read_settings(&root);
    assert!(settings.shortcut_binding == "<Control><Alt>space");

    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, None);
    assert_eq!(outcome, SetupOutcome::Disabled);
    assert_eq!(mock.custom_paths(), vec![firefox_path.to_string()]);
    assert_eq!(mock.entry(firefox_path).binding, "<Alt>F1");
    assert_eq!(mock.entry(firefox_path).command, "firefox");
    let persisted = read_settings(&root);
    assert!(!persisted.shortcut_enabled);
    assert!(persisted.shortcut_binding.is_empty());
    assert_eq!(
        welcome_outcome(&persisted, &sess, &mock, &exe),
        SetupOutcome::Disabled
    );

    // Disabling again is idempotent and keeps settings disabled.
    let again = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, None);
    assert_eq!(again, SetupOutcome::Disabled);
    assert_eq!(mock.custom_paths(), vec![firefox_path.to_string()]);

    // Re-enable with a free chord; still no duplicates and Firefox intact.
    let chord = Chord::parse("<Super>k").unwrap();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, Some(&chord));
    assert!(matches!(outcome, SetupOutcome::Configured { .. }));
    assert_eq!(
        mock.custom_paths(),
        vec![firefox_path.to_string(), CUSTOM_PATH.to_string()]
    );
    assert_eq!(mock.entry(CUSTOM_PATH).binding, "<Super>k");
    assert_eq!(read_settings(&root).shortcut_binding, "<Super>k");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn autostart_opt_out_persists_and_foreign_entry_is_untouched() {
    let root = temp_root("autostart");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(autostart_path(&sess.config_home).exists());

    let outcome = apply_autostart_choice(&mut settings, &sp, &sess, &exe, false);
    assert!(matches!(outcome, AutostartOutcome::Disabled { .. }));
    assert!(!autostart_path(&sess.config_home).exists());
    assert!(!read_settings(&root).autostart_enabled);
    // Reconcile does not recreate after opt-out.
    let persisted = read_settings(&root);
    let recon = reconcile_after_launch(&persisted, &sess, &mock, &exe);
    assert!(recon.autostart_update.is_none());
    assert!(!autostart_path(&sess.config_home).exists());

    // Opt back in.
    let outcome = apply_autostart_choice(&mut settings, &sp, &sess, &exe, true);
    assert!(matches!(outcome, AutostartOutcome::Enabled { .. }));
    assert!(autostart_path(&sess.config_home).exists());
    assert!(read_settings(&root).autostart_enabled);
    let _ = std::fs::remove_dir_all(&root);

    // Foreign autostart file is never overwritten or deleted.
    let root = temp_root("autostart-foreign");
    let sess = gnome_session(&root);
    let path = autostart_path(&sess.config_home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let foreign = "[Desktop Entry]\nType=Application\nName=Other\nExec=/usr/bin/firefox\n";
    std::fs::write(&path, foreign).unwrap();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let outcome = apply_autostart_choice(&mut settings, &sp, &sess, &exe, true);
    assert!(matches!(outcome, AutostartOutcome::Failed { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), foreign);
    let outcome = apply_autostart_choice(&mut settings, &sp, &sess, &exe, false);
    assert!(matches!(outcome, AutostartOutcome::Failed { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), foreign);
    let _ = std::fs::remove_dir_all(&root);

    // A foreign entry at the autostart path prevents first-launch autostart;
    // the preference is persisted as disabled instead of claiming success.
    let root = temp_root("autostart-first-foreign");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let path = autostart_path(&sess.config_home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, foreign).unwrap();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    let report = run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    assert!(matches!(
        report.autostart,
        Some(AutostartOutcome::Failed { .. })
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), foreign);
    assert!(!read_settings(&root).autostart_enabled);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn disable_still_opts_out_when_a_builtin_schema_is_unreadable() {
    let root = temp_root("disable-unknown-builtin");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    let mut settings = read_settings(&root);
    assert_eq!(settings.shortcut_binding, "<Control><Alt>space");
    mock.set_unknown_wm_error();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, None);
    assert_eq!(outcome, SetupOutcome::Disabled);
    assert!(mock.custom_paths().is_empty());
    assert!(!read_settings(&root).shortcut_enabled);
    // But manual re-enable still refuses while conflicts are unknown.
    let chord = Chord::parse("<Super>j").unwrap();
    let outcome = apply_shortcut_choice(&mut settings, &sp, &sess, &mock, &exe, Some(&chord));
    assert!(matches!(outcome, SetupOutcome::Unknown { .. }));
    assert!(mock.custom_paths().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn status_text_is_verified_live_and_stored_when_skipped() {
    let root = temp_root("status");
    let mock = MockGSettings::laptop();
    let sess = gnome_session(&root);
    let exe = test_executable();
    let mut settings = Settings::default();
    let sp = settings_path(&root);
    run_first_launch(&mut settings, &sp, &sess, &mock, &exe);
    let persisted = read_settings(&root);
    let text = current_shortcut_status(&persisted, &sess, &mock, &exe);
    assert!(text.contains("Ctrl+Alt+Space"), "{text}");
    assert!(text.contains("verified"), "{text}");

    let mut skipped = sess.clone();
    skipped.interactive = false;
    mock.clear_calls();
    let text = current_shortcut_status(&persisted, &skipped, &mock, &exe);
    assert!(text.contains("Ctrl+Alt+Space"), "{text}");
    assert!(text.contains("stored"), "{text}");
    assert!(mock.calls().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
