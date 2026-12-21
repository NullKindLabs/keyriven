//! XDG autostart entry for starting Keyriven hidden at login so its global
//! shortcut responds immediately. Uses the standard
//! `$XDG_CONFIG_HOME/autostart/keyriven.desktop` mechanism (no root, no
//! systemd user unit required) and never overwrites or removes an entry it
//! did not create.

use std::path::{Path, PathBuf};

pub const AUTOSTART_FILENAME: &str = "keyriven.desktop";
pub const MANAGED_MARKER: &str = "X-Keyriven-Managed=true";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Executable {
    pub path: PathBuf,
    /// Path quoted for GSettings command strings and desktop Exec lines.
    pub command: String,
}

fn needs_quoting(arg: &str) -> bool {
    arg.is_empty()
        || arg.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '\\'
                        | '$'
                        | '`'
                        | '#'
                        | '~'
                        | '|'
                        | '&'
                        | ';'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '!'
                )
        })
}

/// Quote a path/argument for the desktop Exec and GNOME custom command
/// strings when it contains shell/desktop-significant characters.
pub fn quote_command_arg(arg: &str) -> String {
    if !needs_quoting(arg) {
        return arg.to_string();
    }
    let escaped = arg
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    format!("\"{escaped}\"")
}

/// Resolve the executable that shortcuts/autostart should launch. Inside
/// an AppImage, `$APPIMAGE` is the stable outer path (the mounted
/// `/tmp/.mount_*` path from `current_exe()` disappears when it exits).
pub fn resolve_executable(appimage: Option<&str>, current_exe: Option<&Path>) -> Executable {
    let raw = match appimage.map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => match current_exe {
            Some(path) => path.to_path_buf(),
            None => PathBuf::from("keyriven"),
        },
    };
    let path = std::fs::canonicalize(&raw).unwrap_or(raw);
    let command = quote_command_arg(&path.to_string_lossy());
    Executable { path, command }
}

pub fn resolve_from_env() -> Executable {
    let appimage = std::env::var("APPIMAGE").ok();
    let current = std::env::current_exe().ok();
    resolve_executable(appimage.as_deref(), current.as_deref())
}

pub fn autostart_path(config_home: &Path) -> PathBuf {
    config_home.join("autostart").join(AUTOSTART_FILENAME)
}

pub fn render_autostart_entry(command: &str) -> String {
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Name=Keyriven\n\
Comment=Keyriven launcher background process for its global toggle shortcut\n\
Exec={command} --autostart\n\
Icon=keyriven\n\
Terminal=false\n\
NoDisplay=true\n\
X-GNOME-Autostart-enabled=true\n\
{MANAGED_MARKER}\n"
    )
}

fn is_keyriven_entry(content: &str) -> bool {
    content.lines().any(|l| l.trim() == MANAGED_MARKER)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartOutcome {
    Enabled { path: PathBuf, already: bool },
    Disabled { path: PathBuf },
    AlreadyDisabled,
    Failed { message: String },
}

impl AutostartOutcome {
    pub fn message(&self) -> String {
        match self {
            AutostartOutcome::Enabled { path, already } => {
                if *already {
                    format!("Starts on login ({} already present)", path.display())
                } else {
                    format!("Starts on login ({})", path.display())
                }
            }
            AutostartOutcome::Disabled { path } => {
                format!("Login autostart disabled ({})", path.display())
            }
            AutostartOutcome::AlreadyDisabled => "Login autostart is already disabled".to_string(),
            AutostartOutcome::Failed { message } => message.clone(),
        }
    }
}

/// Install/update and verify the Keyriven autostart entry. Refuses to touch a
/// file at that path that is not a Keyriven autostart entry.
pub fn enable_autostart(config_home: &Path, command: &str) -> AutostartOutcome {
    let path = autostart_path(config_home);
    let expected = render_autostart_entry(command);
    if path.exists() {
        match std::fs::read_to_string(&path) {
            Ok(existing) => {
                if !is_keyriven_entry(&existing) {
                    return AutostartOutcome::Failed {
                        message: format!(
                            "{} already exists and is not managed by Keyriven; leaving it untouched",
                            path.display()
                        ),
                    };
                }
                if existing == expected {
                    return AutostartOutcome::Enabled {
                        path,
                        already: true,
                    };
                }
            }
            Err(e) => {
                return AutostartOutcome::Failed {
                    message: format!("could not read {}: {e}", path.display()),
                };
            }
        }
    }
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return AutostartOutcome::Failed {
                message: format!("could not create {}: {e}", parent.display()),
            };
        }
    }
    let tmp = path.with_extension("desktop.tmp");
    if let Err(e) = std::fs::write(&tmp, &expected) {
        return AutostartOutcome::Failed {
            message: format!("could not write {}: {e}", tmp.display()),
        };
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return AutostartOutcome::Failed {
            message: format!("could not install {}: {e}", path.display()),
        };
    }
    match std::fs::read_to_string(&path) {
        Ok(readback) if readback == expected => AutostartOutcome::Enabled {
            path,
            already: false,
        },
        Ok(_) => AutostartOutcome::Failed {
            message: format!(
                "verification failed: {} does not match the expected autostart entry",
                path.display()
            ),
        },
        Err(e) => AutostartOutcome::Failed {
            message: format!(
                "verification failed: could not read {}: {e}",
                path.display()
            ),
        },
    }
}

/// Remove only a Keyriven-owned autostart entry and verify removal.
pub fn disable_autostart(config_home: &Path) -> AutostartOutcome {
    let path = autostart_path(config_home);
    if !path.exists() {
        return AutostartOutcome::AlreadyDisabled;
    }
    match std::fs::read_to_string(&path) {
        Ok(existing) => {
            if !is_keyriven_entry(&existing) {
                return AutostartOutcome::Failed {
                    message: format!(
                        "{} is not managed by Keyriven; leaving it untouched",
                        path.display()
                    ),
                };
            }
        }
        Err(e) => {
            return AutostartOutcome::Failed {
                message: format!("could not read {}: {e}", path.display()),
            };
        }
    }
    if let Err(e) = std::fs::remove_file(&path) {
        return AutostartOutcome::Failed {
            message: format!("could not remove {}: {e}", path.display()),
        };
    }
    if path.exists() {
        AutostartOutcome::Failed {
            message: format!("verification failed: {} still exists", path.display()),
        }
    } else {
        AutostartOutcome::Disabled { path }
    }
}

/// If a managed autostart entry exists with a stale executable path (for
/// example a moved AppImage or a different install prefix), update it in
/// place. Missing entries are left alone so an external opt-out is respected.
pub fn reconcile_autostart(config_home: &Path, command: &str) -> Option<AutostartOutcome> {
    let path = autostart_path(config_home);
    let existing = std::fs::read_to_string(&path).ok()?;
    if !is_keyriven_entry(&existing) {
        return None;
    }
    let expected = render_autostart_entry(command);
    if existing == expected {
        return None;
    }
    Some(enable_autostart(config_home, command))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "keyriven-autostart-{tag}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_uses_appimage_and_quotes_spaces() {
        let exe = resolve_executable(
            Some("/tmp/apps/keyriven-0.1.0-x86_64.AppImage"),
            Some(Path::new("/tmp/.mount_abc/usr/bin/keyriven")),
        );
        assert_eq!(
            exe.path,
            PathBuf::from("/tmp/apps/keyriven-0.1.0-x86_64.AppImage")
        );
        assert_eq!(exe.command, "/tmp/apps/keyriven-0.1.0-x86_64.AppImage");

        let spaced = resolve_executable(Some("/tmp/My Apps/keyriven.AppImage"), None);
        assert_eq!(spaced.command, "\"/tmp/My Apps/keyriven.AppImage\"");

        let installed = resolve_executable(None, Some(Path::new("/usr/bin/keyriven")));
        assert_eq!(installed.path, PathBuf::from("/usr/bin/keyriven"));
        assert_eq!(installed.command, "/usr/bin/keyriven");
    }

    #[test]
    fn enable_disable_roundtrip_and_verify() {
        let dir = temp_config("roundtrip");
        let cmd = "\"/tmp/My Apps/keyriven\"";
        let outcome = enable_autostart(&dir, cmd);
        let path = autostart_path(&dir);
        match &outcome {
            AutostartOutcome::Enabled { path: p, already } => {
                assert_eq!(p, &path);
                assert!(!already);
            }
            other => panic!("unexpected: {other:?}"),
        }
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("Exec=\"/tmp/My Apps/keyriven\" --autostart"));
        assert!(content.contains(MANAGED_MARKER));
        // Second enable is idempotent.
        assert!(matches!(
            enable_autostart(&dir, cmd),
            AutostartOutcome::Enabled { already: true, .. }
        ));
        // Updating command path rewrites managed entry.
        let updated = enable_autostart(&dir, "/usr/bin/keyriven");
        assert!(matches!(
            updated,
            AutostartOutcome::Enabled { already: false, .. }
        ));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("Exec=/usr/bin/keyriven --autostart"));
        assert!(matches!(
            disable_autostart(&dir),
            AutostartOutcome::Disabled { .. }
        ));
        assert!(!path.exists());
        assert!(matches!(
            disable_autostart(&dir),
            AutostartOutcome::AlreadyDisabled
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_to_overwrite_or_remove_foreign_entry() {
        let dir = temp_config("foreign");
        let path = autostart_path(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let foreign = "[Desktop Entry]\nType=Application\nName=Other\nExec=/usr/bin/firefox\n";
        std::fs::write(&path, foreign).unwrap();
        let outcome = enable_autostart(&dir, "/usr/bin/keyriven");
        assert!(matches!(outcome, AutostartOutcome::Failed { .. }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), foreign);
        let outcome = disable_autostart(&dir);
        assert!(matches!(outcome, AutostartOutcome::Failed { .. }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), foreign);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_unmanaged_file_even_if_exec_mentions_keyriven() {
        let dir = temp_config("unmanaged-keyriven");
        let path = autostart_path(&dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let foreign = "[Desktop Entry]\nType=Application\nName=Custom\nExec=/usr/bin/keyriven\n";
        std::fs::write(&path, foreign).unwrap();
        assert!(matches!(
            enable_autostart(&dir, "/usr/bin/keyriven"),
            AutostartOutcome::Failed { .. }
        ));
        assert!(matches!(
            disable_autostart(&dir),
            AutostartOutcome::Failed { .. }
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), foreign);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_updates_stale_exec_but_respects_missing() {
        let dir = temp_config("reconcile");
        assert_eq!(reconcile_autostart(&dir, "/usr/bin/keyriven"), None);
        let _ = enable_autostart(&dir, "/old/keyriven");
        let outcome = reconcile_autostart(&dir, "/new/keyriven");
        assert!(matches!(
            outcome,
            Some(AutostartOutcome::Enabled { already: false, .. })
        ));
        let content = std::fs::read_to_string(autostart_path(&dir)).unwrap();
        assert!(content.contains("Exec=/new/keyriven --autostart"));
        assert_eq!(reconcile_autostart(&dir, "/new/keyriven"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
