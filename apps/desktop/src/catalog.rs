//! Local application discovery via GIO (`gio::AppInfo`), independent of
//! the window. Discovery happens once at startup; launching looks the
//! `AppInfo` up again by desktop id so no platform objects are retained.

use gtk4::gio;
use gtk4::gio::prelude::*;
use gtk4::glib::GString;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// Desktop-file id, e.g. `org.gnome.Calculator.desktop`.
    pub id: String,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    /// Themed icon name (or absolute icon path), if the app provides one.
    pub icon_name: Option<String>,
    /// Basename of the executable, for matching (`htop`, `code`, …).
    pub exec_name: String,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
}

fn gstr_to_string(value: Option<GString>) -> String {
    value.map(|g| g.to_string()).unwrap_or_default()
}

fn icon_name(info: &gio::AppInfo) -> Option<String> {
    let icon = info.icon()?;
    if let Some(themed) = icon.downcast_ref::<gio::ThemedIcon>() {
        if let Some(first) = themed.names().into_iter().next() {
            return Some(first.to_string());
        }
    }
    // Some desktop entries ship a file-backed icon instead of a theme name;
    // keep its absolute path so the UI can render the real icon.
    if let Some(file_icon) = icon.downcast_ref::<gio::FileIcon>() {
        if let Some(path) = file_icon.file().path() {
            return Some(path.to_string_lossy().into_owned());
        }
    }
    None
}

/// Extra fields GIO's AppInfoExt does not expose (GenericName, Keywords,
/// Categories) are read from the .desktop file itself — plain text parsing
/// of the [Desktop Entry] group only.
#[derive(Default)]
struct DesktopExtras {
    generic_name: String,
    keywords: Vec<String>,
    categories: Vec<String>,
}

fn application_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        if !x.is_empty() {
            dirs.push(std::path::PathBuf::from(x).join("applications"));
        }
    }
    dirs.push(crate::settings::home_dir().join(".local/share/applications"));
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for d in std::env::split_paths(&data_dirs) {
        dirs.push(d.join("applications"));
    }
    dirs.push(std::path::PathBuf::from("/usr/share/applications"));
    dirs
}

fn read_extras(id: &str) -> DesktopExtras {
    let mut extras = DesktopExtras::default();
    let mut path: Option<std::path::PathBuf> = None;
    for dir in application_dirs() {
        let candidate = dir.join(id);
        if candidate.is_file() {
            path = Some(candidate);
            break;
        }
    }
    let Some(path) = path else { return extras };
    let Ok(text) = std::fs::read_to_string(path) else {
        return extras;
    };
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = line.strip_prefix("GenericName=") {
            extras.generic_name = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Keywords=") {
            extras.keywords = v
                .split(';')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        } else if let Some(v) = line.strip_prefix("Categories=") {
            extras.categories = v
                .split(';')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    extras
}

/// Discover all visible desktop applications. Never fails hard: apps with
/// no name are skipped.
pub fn load_apps() -> Vec<AppEntry> {
    let mut apps = Vec::new();
    for info in gio::AppInfo::all() {
        if !info.should_show() {
            continue;
        }
        let Some(id) = info.id().map(|g| g.to_string()) else {
            continue;
        };
        let name = info.name().to_string();
        if name.trim().is_empty() {
            continue;
        }
        let exec_path = info.executable();
        let exec_name = exec_path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let extras = read_extras(&id);
        apps.push(AppEntry {
            id,
            icon_name: icon_name(&info),
            categories: extras.categories,
            keywords: extras.keywords,
            name,
            generic_name: extras.generic_name,
            comment: gstr_to_string(info.description()),
            exec_name,
        });
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Launch an app by desktop id. Returns `false` (never panics) when the app
/// vanished or failed to start. No shell interpolation is involved.
pub fn launch_app(id: &str) -> bool {
    // AppInfoExt::launch needs the live AppInfo object; look it up by id.
    for info in gio::AppInfo::all() {
        if info.id().map(|g| g.to_string()).as_deref() == Some(id) {
            return info.launch(&[], gio::AppLaunchContext::NONE).is_ok();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_apps_does_not_panic_and_is_sorted() {
        // Works headless: GIO reads /usr/share/applications without a display.
        let apps = load_apps();
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|s| s.to_lowercase());
        assert_eq!(names, sorted);
        for app in &apps {
            assert!(app.id.ends_with(".desktop"), "bad id {}", app.id);
        }
    }
}
