//! First-launch onboarding: pick and verify a GNOME toggle shortcut, set up
//! login autostart, persist the outcome, and never repeat automatic setup
//! prompts. Headless, CI and explicitly-skipped invocations do no setup
//! writes at all. Also provides explicit change/disable/reconcile operations
//! used by the welcome and settings dialogs.

use crate::autostart::{
    disable_autostart, enable_autostart, reconcile_autostart, AutostartOutcome, Executable,
};
use crate::settings::Settings;
use crate::shortcut::{Chord, GSettingsRunner, GnomeShortcutManager, SetupOutcome};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SessionContext {
    /// True only for a normal, interactive graphical launch that should run
    /// startup setup/onboarding. Hidden autostart launches, CI, headless
    /// runs and `KEYRIVEN_SKIP_FIRST_RUN_SETUP=1` are not interactive.
    pub interactive: bool,
    pub desktop: String,
    pub config_home: PathBuf,
}

pub fn desktop_is_gnome(desktop: &str) -> bool {
    desktop.split(':').any(|part| {
        let part = part.trim().to_ascii_lowercase();
        part == "gnome" || part == "ubuntu" || part == "gnome-classic" || part == "gnome-wayland"
    }) || desktop.eq_ignore_ascii_case("ubuntu")
}

fn env_truthy(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        Some(v) if !v.is_empty() => {
            !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no")
        }
        _ => false,
    }
}

pub fn should_skip_setup(
    hidden_launch: bool,
    skip_env: Option<&str>,
    ci_env: Option<&str>,
    has_display: bool,
) -> bool {
    hidden_launch || env_truthy(skip_env) || env_truthy(ci_env) || !has_display
}

impl SessionContext {
    pub fn detect(hidden_launch: bool) -> Self {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("XDG_SESSION_DESKTOP").ok())
            .unwrap_or_default();
        let has_display = std::env::var("WAYLAND_DISPLAY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
            || std::env::var("DISPLAY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
        let skip = std::env::var("KEYRIVEN_SKIP_FIRST_RUN_SETUP").ok();
        let ci = std::env::var("CI").ok();
        SessionContext {
            interactive: !should_skip_setup(
                hidden_launch,
                skip.as_deref(),
                ci.as_deref(),
                has_display,
            ),
            desktop,
            config_home: crate::settings::config_home(),
        }
    }

    pub fn is_gnome(&self) -> bool {
        desktop_is_gnome(&self.desktop)
    }
}

#[derive(Debug, Clone)]
pub struct FirstRunReport {
    pub skipped: bool,
    pub shortcut: SetupOutcome,
    pub autostart: Option<AutostartOutcome>,
    pub persisted: bool,
    pub save_error: Option<String>,
}

impl FirstRunReport {
    fn skipped() -> Self {
        FirstRunReport {
            skipped: true,
            shortcut: SetupOutcome::NotConfigured,
            autostart: None,
            persisted: false,
            save_error: None,
        }
    }
}

fn unsupported_desktop_message(desktop: &str) -> String {
    let name = if desktop.trim().is_empty() {
        "unknown desktop"
    } else {
        desktop.trim()
    };
    format!(
        "Automatic shortcut setup currently supports Ubuntu GNOME only (detected: {name}). \
         No shortcuts were changed."
    )
}

fn persist(settings: &Settings, settings_path: &Path) -> Result<(), String> {
    settings
        .save_to(settings_path)
        .map_err(|e| format!("could not save {}: {e}", settings_path.display()))?;
    // Verify the persisted file parses back to the values we meant to save.
    let (reloaded, _warnings) = Settings::load_from(settings_path);
    if reloaded.first_launch_complete != settings.first_launch_complete
        || reloaded.welcome_done != settings.welcome_done
        || reloaded.shortcut_enabled != settings.shortcut_enabled
        || reloaded.shortcut_binding != settings.shortcut_binding
        || reloaded.autostart_enabled != settings.autostart_enabled
    {
        return Err(format!(
            "verification failed: {} did not retain setup state",
            settings_path.display()
        ));
    }
    Ok(())
}

fn apply_shortcut_to_settings(settings: &mut Settings, outcome: &SetupOutcome) {
    if let SetupOutcome::Configured { binding, .. } = outcome {
        settings.shortcut_enabled = true;
        settings.shortcut_binding = binding.clone();
    }
}

/// Normal interactive first launch: set up shortcut + autostart once and
/// persist the outcome. Returns `skipped` (and writes nothing) for hidden
/// autostart launches, headless/CI/test invocations and already-completed
/// first launches.
pub fn run_first_launch<R: GSettingsRunner>(
    settings: &mut Settings,
    settings_path: &Path,
    session: &SessionContext,
    runner: &R,
    executable: &Executable,
) -> FirstRunReport {
    if !session.interactive || settings.first_launch_complete {
        return FirstRunReport::skipped();
    }

    let mut report = FirstRunReport {
        skipped: false,
        shortcut: SetupOutcome::NotConfigured,
        autostart: None,
        persisted: false,
        save_error: None,
    };

    if !session.is_gnome() {
        report.shortcut = SetupOutcome::Unsupported {
            message: unsupported_desktop_message(&session.desktop),
        };
        // Don't leave a checked "start on login" box for an entry that was
        // not installed; the welcome/settings toggle can still opt in.
        settings.autostart_enabled = false;
    } else {
        let manager = GnomeShortcutManager::new(runner, &executable.command);
        let outcome = manager.setup_first_launch();
        apply_shortcut_to_settings(settings, &outcome);
        if !matches!(outcome, SetupOutcome::Configured { .. }) {
            settings.shortcut_binding.clear();
        }
        report.shortcut = outcome;
        if settings.autostart_enabled {
            let autostart_outcome = enable_autostart(&session.config_home, &executable.command);
            if matches!(autostart_outcome, AutostartOutcome::Failed { .. }) {
                settings.autostart_enabled = false;
            }
            report.autostart = Some(autostart_outcome);
        }
    }

    settings.first_launch_complete = true;
    settings.welcome_done = false;
    match persist(settings, settings_path) {
        Ok(()) => report.persisted = true,
        Err(e) => report.save_error = Some(e),
    }
    report
}

/// Outcome text for an already-completed first launch whose welcome dialog
/// was not dismissed yet (for example after a crash), verified live where
/// possible.
pub fn welcome_outcome<R: GSettingsRunner>(
    settings: &Settings,
    session: &SessionContext,
    runner: &R,
    executable: &Executable,
) -> SetupOutcome {
    if !session.is_gnome() {
        return SetupOutcome::Unsupported {
            message: unsupported_desktop_message(&session.desktop),
        };
    }
    if !settings.shortcut_enabled {
        return SetupOutcome::Disabled;
    }
    if settings.shortcut_binding.trim().is_empty() {
        return SetupOutcome::NotConfigured;
    }
    let Some(chord) = Chord::parse(&settings.shortcut_binding) else {
        return SetupOutcome::Failed {
            message: format!(
                "invalid shortcut_binding '{}' in settings",
                settings.shortcut_binding
            ),
        };
    };
    let manager = GnomeShortcutManager::new(runner, &executable.command);
    manager.check_chord(&chord)
}

pub fn mark_welcome_done(settings: &mut Settings, settings_path: &Path) -> Result<(), String> {
    settings.welcome_done = true;
    persist(settings, settings_path)
}

/// Change (Some chord) or disable (None) the toggle shortcut, verify it in
/// GNOME, and persist settings only on verified success.
pub fn apply_shortcut_choice<R: GSettingsRunner>(
    settings: &mut Settings,
    settings_path: &Path,
    session: &SessionContext,
    runner: &R,
    executable: &Executable,
    chord: Option<&Chord>,
) -> SetupOutcome {
    if !session.is_gnome() {
        return SetupOutcome::Unsupported {
            message: unsupported_desktop_message(&session.desktop),
        };
    }
    let manager = GnomeShortcutManager::new(runner, &executable.command);
    let mut outcome = match chord {
        Some(chord) => manager.set_chord(chord),
        None => manager.disable(),
    };
    if chord.is_none() && outcome == SetupOutcome::NotConfigured {
        outcome = SetupOutcome::Disabled;
    }
    match &outcome {
        SetupOutcome::Configured { binding, .. } => {
            settings.shortcut_enabled = true;
            settings.shortcut_binding = binding.clone();
            settings.first_launch_complete = true;
            if let Err(e) = persist(settings, settings_path) {
                return SetupOutcome::Failed { message: e };
            }
        }
        SetupOutcome::Disabled => {
            settings.shortcut_enabled = false;
            settings.shortcut_binding.clear();
            settings.first_launch_complete = true;
            if let Err(e) = persist(settings, settings_path) {
                return SetupOutcome::Failed { message: e };
            }
        }
        _ => {}
    }
    outcome
}

/// Enable/disable login autostart, verify the XDG autostart file, and
/// persist settings only on success.
pub fn apply_autostart_choice(
    settings: &mut Settings,
    settings_path: &Path,
    session: &SessionContext,
    executable: &Executable,
    enabled: bool,
) -> AutostartOutcome {
    let outcome = if enabled {
        enable_autostart(&session.config_home, &executable.command)
    } else {
        disable_autostart(&session.config_home)
    };
    let ok = matches!(
        (&outcome, enabled),
        (AutostartOutcome::Enabled { .. }, true)
            | (AutostartOutcome::Disabled { .. }, false)
            | (AutostartOutcome::AlreadyDisabled, false)
    );
    if ok {
        let previous = settings.autostart_enabled;
        settings.autostart_enabled = enabled;
        settings.first_launch_complete = true;
        if let Err(e) = persist(settings, settings_path) {
            settings.autostart_enabled = previous;
            return AutostartOutcome::Failed { message: e };
        }
    }
    outcome
}

#[derive(Debug, Clone, Default)]
pub struct ReconcileReport {
    pub shortcut_command_update: Option<SetupOutcome>,
    pub autostart_update: Option<AutostartOutcome>,
}

/// On later normal launches, keep the stored command path current (for
/// example a moved AppImage) without recreating a shortcut removed outside
/// Keyriven or changing the user's chosen chord.
pub fn reconcile_after_launch<R: GSettingsRunner>(
    settings: &Settings,
    session: &SessionContext,
    runner: &R,
    executable: &Executable,
) -> ReconcileReport {
    let mut report = ReconcileReport::default();
    if !session.interactive {
        return report;
    }
    if session.is_gnome() && settings.shortcut_enabled && !settings.shortcut_binding.is_empty() {
        let manager = GnomeShortcutManager::new(runner, &executable.command);
        report.shortcut_command_update = manager.reconcile_command();
    }
    if settings.autostart_enabled {
        report.autostart_update = reconcile_autostart(&session.config_home, &executable.command);
    }
    report
}

/// Label for the shortcut stored in settings (does not prove it is live).
pub fn stored_shortcut_label(settings: &Settings) -> String {
    if !settings.shortcut_enabled {
        return "Disabled".to_string();
    }
    if settings.shortcut_binding.trim().is_empty() {
        return "Not set".to_string();
    }
    Chord::parse(&settings.shortcut_binding)
        .map(|c| c.display())
        .unwrap_or_else(|| settings.shortcut_binding.clone())
}

/// Availability of each preferred shortcut for the chooser dialog.
pub fn preferred_availability<R: GSettingsRunner>(
    session: &SessionContext,
    runner: &R,
    executable: &Executable,
) -> Result<
    Vec<(
        crate::shortcut::ShortcutChoice,
        crate::shortcut::ConflictState,
    )>,
    String,
> {
    if !session.is_gnome() {
        return Err(unsupported_desktop_message(&session.desktop));
    }
    crate::shortcut::preferred_availability(runner, &executable.command).map_err(|e| match e {
        crate::shortcut::ScanError::Unsupported(m) | crate::shortcut::ScanError::Unknown(m) => m,
    })
}

/// Current verified status text for settings, or a stored-state label when
/// setup is disabled/skipped (so headless/test invocations never read or
/// write live desktop settings).
pub fn current_shortcut_status<R: GSettingsRunner>(
    settings: &Settings,
    session: &SessionContext,
    runner: &R,
    executable: &Executable,
) -> String {
    if !session.is_gnome() {
        return format!(
            "{} (stored: {})",
            unsupported_desktop_message(&session.desktop),
            stored_shortcut_label(settings)
        );
    }
    if !session.interactive {
        return format!(
            "{} (stored; live verification skipped)",
            stored_shortcut_label(settings)
        );
    }
    if !settings.shortcut_enabled {
        return "Disabled".to_string();
    }
    if settings.shortcut_binding.trim().is_empty() {
        return "Not set".to_string();
    }
    let outcome = welcome_outcome(settings, session, runner, executable);
    match outcome {
        SetupOutcome::Configured { label, warning, .. } => match warning {
            Some(w) => format!("{label} (verified; {w})"),
            None => format!("{label} (verified)"),
        },
        other => format!(
            "{} — stored: {}",
            other.message(),
            stored_shortcut_label(settings)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcut::{
        conflict_for, detect_existing, preferred_choices, ConflictState, ShortcutScan, CUSTOM_PATH,
    };

    #[test]
    fn gnome_desktop_detection() {
        assert!(desktop_is_gnome("ubuntu:GNOME"));
        assert!(desktop_is_gnome("GNOME"));
        assert!(desktop_is_gnome("ubuntu"));
        assert!(!desktop_is_gnome("KDE"));
        assert!(!desktop_is_gnome(""));
        assert!(!desktop_is_gnome("XFCE"));
    }

    #[test]
    fn skip_rules_cover_headless_ci_hidden_and_env() {
        assert!(should_skip_setup(true, None, None, true));
        assert!(should_skip_setup(false, Some("1"), None, true));
        assert!(should_skip_setup(false, None, Some("true"), true));
        assert!(should_skip_setup(false, None, None, false));
        assert!(!should_skip_setup(false, Some("0"), Some("false"), true));
        assert!(!should_skip_setup(false, Some(""), None, true));
    }

    #[test]
    fn stored_label_handles_disabled_unset_and_canonical() {
        let mut s = Settings::default();
        assert_eq!(stored_shortcut_label(&s), "Not set");
        s.shortcut_enabled = false;
        assert_eq!(stored_shortcut_label(&s), "Disabled");
        s.shortcut_enabled = true;
        s.shortcut_binding = "<Control><Alt>space".to_string();
        assert_eq!(stored_shortcut_label(&s), "Ctrl+Alt+Space");
    }

    #[test]
    fn preferred_choices_are_stable() {
        let c = preferred_choices();
        assert_eq!(c.len(), 4);
        assert_eq!(c[0].label, "Alt+Space");
    }

    #[test]
    fn custom_path_constant_is_canonical() {
        assert!(CUSTOM_PATH.ends_with("/keyriven/"));
        let _ = conflict_for(
            &ShortcutScan::default(),
            &Chord::parse("<Alt>space").unwrap(),
            Some(CUSTOM_PATH),
        );
        let _ = detect_existing(&ShortcutScan::default(), "keyriven");
        let _ = ConflictState::Free;
    }
}
