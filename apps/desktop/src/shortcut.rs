//! GNOME global toggle-shortcut setup via GSettings custom keybindings.
//!
//! Ubuntu GNOME (Wayland and X11) exposes custom shortcuts through the
//! `org.gnome.settings-daemon.plugins.media-keys` GSettings schema. This
//! module never edits dconf files directly: every read/write goes through
//! `gsettings`, and every change is verified by reading it back before it
//! is reported as configured. Existing built-in, custom and input-method
//! bindings are treated as read-only conflicts and are never overwritten
//! or disabled.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::process::Command;

/// Relocatable schema prefix for one custom keybinding path.
pub const CUSTOM_KEYBINDING_SCHEMA_PREFIX: &str =
    "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:";
pub const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
/// The custom-keybinding path Keyriven owns (same path used by
/// `scripts/setup-shortcut.sh`).
pub const CUSTOM_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/keyriven/";

/// Preferred toggle shortcuts, in order.
pub const PREFERRED_BINDINGS: [&str; 4] = [
    "<Alt>space",
    "<Super>space",
    "<Control>space",
    "<Control><Alt>space",
];

const KEYBINDING_SCHEMAS: &[&str] = &[
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    MEDIA_KEYS_SCHEMA,
    "org.freedesktop.ibus.general.hotkey",
];

// --- chord parsing / formatting -------------------------------------------

/// A normalized keyboard shortcut. Both GNOME accelerator syntax
/// (`<Control><Alt>space`) and IBus hotkey syntax (`Control+space`,
/// `<Super>space`) normalize to the same value so conflicts are detectable
/// across built-in, custom and input-method settings.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    pub key: String,
}

impl Chord {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut chord = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
            key: String::new(),
        };
        let key: &str = if raw.contains('<') && raw.contains('>') {
            let mut rest = raw;
            while let Some(stripped) = rest.strip_prefix('<') {
                let end = stripped.find('>')?;
                let token = &stripped[..end];
                if !chord.apply_modifier(token) {
                    return None;
                }
                rest = &stripped[end + 1..];
            }
            if rest.is_empty() || rest.contains('<') || rest.contains('>') {
                return None;
            }
            rest
        } else if raw.contains('+') {
            let parts: Vec<&str> = raw.split('+').collect();
            let (mods, key_part) = parts.split_at(parts.len() - 1);
            for m in mods {
                if !chord.apply_modifier(m) {
                    return None;
                }
            }
            let key = key_part.first().copied().unwrap_or("");
            if key.is_empty() {
                return None;
            }
            key
        } else {
            raw
        };
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        chord.key = key.to_ascii_lowercase();
        Some(chord)
    }

    fn apply_modifier(&mut self, token: &str) -> bool {
        match token.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "primary" | "ctl" => self.ctrl = true,
            "alt" | "mod1" => self.alt = true,
            "shift" => self.shift = true,
            "super" | "mod4" | "win" | "meta" => self.super_key = true,
            _ => return false,
        }
        true
    }

    /// Canonical GNOME accelerator syntax used in GSettings and settings.conf.
    pub fn to_gsettings(&self) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("<Control>");
        }
        if self.alt {
            out.push_str("<Alt>");
        }
        if self.shift {
            out.push_str("<Shift>");
        }
        if self.super_key {
            out.push_str("<Super>");
        }
        out.push_str(&self.key);
        out
    }

    /// Human-readable label, e.g. `Ctrl+Alt+Space`.
    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.super_key {
            parts.push("Super".to_string());
        }
        let mut key_chars = self.key.chars();
        let key = match key_chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + key_chars.as_str(),
            None => String::new(),
        };
        parts.push(key);
        parts.join("+")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutChoice {
    pub binding: String,
    pub label: String,
}

pub fn preferred_choices() -> Vec<ShortcutChoice> {
    PREFERRED_BINDINGS
        .iter()
        .map(|raw| {
            let chord = Chord::parse(raw).expect("preferred shortcut is valid");
            ShortcutChoice {
                binding: chord.to_gsettings(),
                label: chord.display(),
            }
        })
        .collect()
}

// --- GSettings process abstraction ----------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdError {
    pub not_found: bool,
    pub stderr: String,
    pub status: Option<i32>,
}

impl CmdError {
    pub fn message(&self) -> String {
        let stderr = self.stderr.trim();
        if !stderr.is_empty() {
            return stderr.to_string();
        }
        match self.status {
            Some(code) => format!("gsettings exited with status {code}"),
            None => "gsettings failed".to_string(),
        }
    }

    fn is_no_schema(&self) -> bool {
        self.stderr.to_ascii_lowercase().contains("no such schema")
    }

    fn is_denied(&self) -> bool {
        let s = self.stderr.to_ascii_lowercase();
        [
            "permission denied",
            "not authorized",
            "access denied",
            "read-only",
            "readonly",
            "failed to commit changes to dconf",
            "dconf",
        ]
        .iter()
        .any(|needle| s.contains(needle))
    }
}

pub trait GSettingsRunner {
    fn get(&self, schema: &str, key: &str) -> Result<String, CmdError>;
    fn set(&self, schema: &str, key: &str, value: &str) -> Result<(), CmdError>;
    fn reset(&self, schema: &str, key: &str) -> Result<(), CmdError>;
    fn list_recursively(&self, schema: &str) -> Result<String, CmdError>;
}

/// Runs the system `gsettings` CLI, which uses the desktop's supported
/// GSettings/dconf backend and therefore respects permissions and policy.
pub struct ProcessGSettings {
    pub program: OsString,
}

impl ProcessGSettings {
    pub fn new() -> Self {
        ProcessGSettings {
            program: OsString::from("gsettings"),
        }
    }

    pub fn with_program(program: impl Into<OsString>) -> Self {
        ProcessGSettings {
            program: program.into(),
        }
    }

    fn run(&self, args: &[&str]) -> Result<String, CmdError> {
        match Command::new(&self.program).args(args).output() {
            Ok(out) if out.status.success() => {
                Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
            }
            Ok(out) => Err(CmdError {
                not_found: false,
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                status: out.status.code(),
            }),
            Err(e) => Err(CmdError {
                not_found: e.kind() == std::io::ErrorKind::NotFound,
                stderr: e.to_string(),
                status: None,
            }),
        }
    }
}

impl Default for ProcessGSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl GSettingsRunner for ProcessGSettings {
    fn get(&self, schema: &str, key: &str) -> Result<String, CmdError> {
        self.run(&["get", schema, key])
    }

    fn set(&self, schema: &str, key: &str, value: &str) -> Result<(), CmdError> {
        self.run(&["set", schema, key, value]).map(|_| ())
    }

    fn reset(&self, schema: &str, key: &str) -> Result<(), CmdError> {
        self.run(&["reset", schema, key]).map(|_| ())
    }

    fn list_recursively(&self, schema: &str) -> Result<String, CmdError> {
        self.run(&["list-recursively", schema])
    }
}

// --- GVariant text parsing/formatting --------------------------------------

fn parse_quoted_until(chars: &[char], i: &mut usize, quote: char) -> Result<String, String> {
    *i += 1; // opening quote
    let mut s = String::new();
    while *i < chars.len() {
        let c = chars[*i];
        if c == '\\' {
            *i += 1;
            if *i >= chars.len() {
                return Err("truncated escape".to_string());
            }
            let esc = chars[*i];
            match esc {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'r' => s.push('\r'),
                '\\' => s.push('\\'),
                '\'' => s.push('\''),
                '"' => s.push('"'),
                other => {
                    s.push('\\');
                    s.push(other);
                }
            }
            *i += 1;
        } else if c == quote {
            *i += 1;
            return Ok(s);
        } else {
            s.push(c);
            *i += 1;
        }
    }
    Err("unterminated string".to_string())
}

/// Parse a GVariant text array of strings as printed by `gsettings get`
/// (`@as []`, `['a', 'b']`, escapes and either quote style).
pub fn parse_gvariant_string_array(raw: &str) -> Result<Vec<String>, String> {
    let mut t = raw.trim();
    if let Some(rest) = t.strip_prefix("@as") {
        t = rest.trim();
    }
    if !t.starts_with('[') || !t.ends_with(']') {
        return Err(format!("not a GVariant string array: {raw}"));
    }
    let inner: Vec<char> = t[1..t.len() - 1].chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < inner.len() {
        while i < inner.len() && (inner[i].is_whitespace() || inner[i] == ',') {
            i += 1;
        }
        if i >= inner.len() {
            break;
        }
        let quote = inner[i];
        if quote != '\'' && quote != '"' {
            return Err(format!("unexpected character in GVariant array: {raw}"));
        }
        out.push(parse_quoted_until(&inner, &mut i, quote)?);
    }
    Ok(out)
}

/// Parse a single GVariant string as printed by `gsettings get`.
pub fn parse_gvariant_string(raw: &str) -> Result<String, String> {
    let mut t = raw.trim();
    if let Some(rest) = t.strip_prefix("@s") {
        t = rest.trim();
    }
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    if i >= chars.len() || (chars[i] != '\'' && chars[i] != '"') {
        return Err(format!("not a GVariant string: {raw}"));
    }
    let quote = chars[i];
    parse_quoted_until(&chars, &mut i, quote)
}

pub fn format_gvariant_string(value: &str) -> String {
    let mut out = String::from("'");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

pub fn format_gvariant_string_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&format_gvariant_string(item));
    }
    out.push(']');
    out
}

// --- scanning and conflict detection ---------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinBinding {
    pub schema: String,
    pub key: String,
    pub raw: String,
    pub chord: Chord,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomBinding {
    pub path: String,
    pub name: String,
    pub command: String,
    pub binding: String,
    pub chord: Option<Chord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShortcutScan {
    pub builtin: Vec<BuiltinBinding>,
    pub custom: Vec<CustomBinding>,
    /// Sources we could not read or parse safely. Any unknown source makes
    /// candidate availability unknown so we never claim a shortcut is free.
    pub unknown: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    Unsupported(String),
    Unknown(String),
}

impl ScanError {
    fn into_outcome(self) -> SetupOutcome {
        match self {
            ScanError::Unsupported(message) => SetupOutcome::Unsupported { message },
            ScanError::Unknown(message) => SetupOutcome::Unknown { message },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictState {
    Free,
    Taken(String),
    Unknown(String),
}

fn could_be_space_binding(raw: &str) -> bool {
    raw.to_ascii_lowercase().contains("space")
}

fn parse_builtin_output(schema: &str, out: &str, scan: &mut ShortcutScan) {
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(3, ' ');
        let Some(_schema) = parts.next() else {
            continue;
        };
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(raw_value) = parts.next() else {
            continue;
        };
        if key == "custom-keybindings" {
            continue;
        }
        let value = raw_value.trim();
        if !(value.starts_with('[') || value.starts_with("@as")) {
            continue;
        }
        match parse_gvariant_string_array(value) {
            Ok(items) => {
                for item in items {
                    if item.trim().is_empty() {
                        continue;
                    }
                    match Chord::parse(&item) {
                        Some(chord) => scan.builtin.push(BuiltinBinding {
                            schema: schema.to_string(),
                            key: key.to_string(),
                            raw: item,
                            chord,
                        }),
                        None if could_be_space_binding(&item) => scan
                            .unknown
                            .push(format!("{schema} {key}: unrecognized binding '{item}'")),
                        None => {}
                    }
                }
            }
            Err(e) => scan.unknown.push(format!("{schema} {key}: {e}")),
        }
    }
}

fn read_custom_binding<R: GSettingsRunner>(
    runner: &R,
    path: &str,
) -> Result<CustomBinding, String> {
    let schema = format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{path}");
    let get = |key: &str| -> Result<String, String> {
        runner
            .get(&schema, key)
            .map_err(|e| e.message())
            .and_then(|raw| parse_gvariant_string(&raw))
    };
    let name = get("name")?;
    let command = get("command")?;
    let binding = get("binding")?;
    let chord = if binding.trim().is_empty() {
        None
    } else {
        let parsed = Chord::parse(&binding);
        if parsed.is_none() && could_be_space_binding(&binding) {
            return Err(format!("unrecognized binding '{binding}'"));
        }
        parsed
    };
    Ok(CustomBinding {
        path: path.to_string(),
        name,
        command,
        binding,
        chord,
    })
}

/// Read every built-in, custom and input-method binding we can reach.
pub fn scan_shortcuts<R: GSettingsRunner>(runner: &R) -> Result<ShortcutScan, ScanError> {
    let mut scan = ShortcutScan::default();
    let mut media_keys_schema_available = false;
    for schema in KEYBINDING_SCHEMAS {
        match runner.list_recursively(schema) {
            Ok(out) => {
                if *schema == MEDIA_KEYS_SCHEMA {
                    media_keys_schema_available = true;
                }
                parse_builtin_output(schema, &out, &mut scan);
            }
            Err(e) if e.not_found => {
                return Err(ScanError::Unsupported(
                    "gsettings command not found; GNOME shortcut setup is unavailable".to_string(),
                ));
            }
            Err(e) if e.is_no_schema() => {
                // Optional source not installed on this system (e.g. IBus).
            }
            Err(e) => scan.unknown.push(format!("{schema}: {}", e.message())),
        }
    }
    match runner.get(MEDIA_KEYS_SCHEMA, "custom-keybindings") {
        Ok(raw) => {
            media_keys_schema_available = true;
            match parse_gvariant_string_array(&raw) {
                Ok(paths) => {
                    let mut seen = HashSet::new();
                    for path in paths {
                        if !seen.insert(path.clone()) {
                            continue;
                        }
                        match read_custom_binding(runner, &path) {
                            Ok(cb) => scan.custom.push(cb),
                            Err(e) => scan.unknown.push(format!("custom shortcut {path}: {e}")),
                        }
                    }
                }
                Err(e) => scan.unknown.push(format!("custom-keybindings: {e}")),
            }
        }
        Err(e) if e.not_found => {
            return Err(ScanError::Unsupported(
                "gsettings command not found; GNOME shortcut setup is unavailable".to_string(),
            ));
        }
        Err(e) if e.is_no_schema() => {}
        Err(e) => scan
            .unknown
            .push(format!("custom-keybindings: {}", e.message())),
    }
    if !media_keys_schema_available {
        return Err(ScanError::Unsupported(
            "GNOME custom shortcut schema is not available on this desktop".to_string(),
        ));
    }
    Ok(scan)
}

fn describe_builtin(schema: &str, key: &str) -> String {
    if schema == "org.freedesktop.ibus.general.hotkey" {
        format!("input-method shortcut '{key}' (IBus)")
    } else {
        format!("GNOME shortcut '{key}'")
    }
}

/// Availability of each preferred shortcut for the chooser UI.
pub fn preferred_availability<R: GSettingsRunner>(
    runner: &R,
    command: &str,
) -> Result<Vec<(ShortcutChoice, ConflictState)>, ScanError> {
    let scan = scan_shortcuts(runner)?;
    // Only exclude a path from conflict checks when it is verified as
    // Keyriven-owned; a foreign entry at CUSTOM_PATH must still count as taken.
    let own_path = detect_existing(&scan, command).map(|e| e.path);
    let choices = preferred_choices()
        .into_iter()
        .map(|choice| {
            let chord = Chord::parse(&choice.binding).expect("preferred shortcut is valid");
            let state = conflict_for(&scan, &chord, own_path.as_deref());
            (choice, state)
        })
        .collect();
    Ok(choices)
}

fn conflict_for_owned(scan: &ShortcutScan, chord: &Chord, own_paths: &[&str]) -> ConflictState {
    if !scan.unknown.is_empty() {
        return ConflictState::Unknown(scan.unknown.join("; "));
    }
    for b in &scan.builtin {
        if &b.chord == chord {
            return ConflictState::Taken(describe_builtin(&b.schema, &b.key));
        }
    }
    for c in &scan.custom {
        if own_paths.iter().any(|p| *p == c.path) {
            continue;
        }
        if c.chord.as_ref() == Some(chord) {
            let name = if c.name.trim().is_empty() {
                &c.path
            } else {
                &c.name
            };
            return ConflictState::Taken(format!("custom shortcut '{name}'"));
        }
    }
    ConflictState::Free
}

/// Check whether a chord is free, excluding our own managed path.
pub fn conflict_for(scan: &ShortcutScan, chord: &Chord, own_path: Option<&str>) -> ConflictState {
    let own_paths: Vec<&str> = own_path.into_iter().collect();
    conflict_for_owned(scan, chord, &own_paths)
}

fn first_command_token(command: &str) -> &str {
    let c = command.trim();
    let Some(quote) = c.chars().next().filter(|ch| *ch == '"' || *ch == '\'') else {
        return c.split_whitespace().next().unwrap_or("");
    };
    let mut escaped = false;
    for (i, ch) in c.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return &c[1..i];
        }
    }
    &c[1..]
}

fn command_looks_like_keyriven(command: &str, expected: &str) -> bool {
    let c = command.trim();
    if c == expected {
        return true;
    }
    let first = first_command_token(c);
    let base = first.rsplit('/').next().unwrap_or(first);
    let lower = base.to_ascii_lowercase();
    lower == "keyriven"
        || lower.starts_with("keyriven-")
        || lower.starts_with("keyriven.")
        || (lower.starts_with("keyriven") && lower.ends_with(".appimage"))
}

/// Content evidence that an entry is Keyriven's own shortcut. A path alone
/// (even the canonical one) is never proof of ownership: another app or an
/// ambiguous/inactive entry may occupy it, so both the Keyriven name and a
/// keyriven-like command are required before updating or removing an entry.
fn entry_has_keyriven_identity(name: &str, command: &str, expected_command: &str) -> bool {
    name.trim().eq_ignore_ascii_case("Keyriven")
        && command_looks_like_keyriven(command, expected_command)
}

fn is_keyriven_custom(c: &CustomBinding, expected_command: &str) -> bool {
    // Also require a parseable active chord: an inactive or malformed entry
    // at a managed-looking path is ambiguous and must not be overwritten or
    // removed on the strength of its path/name alone.
    entry_has_keyriven_identity(&c.name, &c.command, expected_command) && c.chord.is_some()
}

fn describe_stored_entry(name: &str, command: &str, binding: &str) -> String {
    let mut parts = Vec::new();
    if !name.trim().is_empty() {
        parts.push(format!("name '{}'", name.trim()));
    }
    if !command.trim().is_empty() {
        parts.push(format!("command '{}'", command.trim()));
    }
    if !binding.trim().is_empty() {
        parts.push(format!("binding '{}'", binding.trim()));
    }
    if parts.is_empty() {
        "an ambiguous empty custom shortcut entry".to_string()
    } else {
        format!("a custom shortcut ({})", parts.join(", "))
    }
}

fn describe_custom_entry(c: &CustomBinding) -> String {
    describe_stored_entry(&c.name, &c.command, &c.binding)
}

fn occupied_canonical_message(detail: &str) -> String {
    format!(
        "GNOME shortcut path {CUSTOM_PATH} is occupied by {detail}; refusing to overwrite or disable it. \
         No changes were made. Remove or rename that custom shortcut in GNOME Settings, then try again."
    )
}

fn occupied_canonical_outcome(detail: &str) -> SetupOutcome {
    SetupOutcome::Failed {
        message: occupied_canonical_message(detail),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingBinding {
    pub path: String,
    pub name: String,
    pub command: String,
    pub binding: String,
    pub chord: Chord,
}

fn existing_from_custom(c: &CustomBinding) -> Option<ExistingBinding> {
    let chord = c.chord.clone()?;
    Some(ExistingBinding {
        path: c.path.clone(),
        name: c.name.clone(),
        command: c.command.clone(),
        binding: c.binding.clone(),
        chord,
    })
}

/// Find an existing active Keyriven binding (canonical path or a
/// user-created Keyriven entry at another path). Entries are matched by
/// ownership evidence (name + command + active chord), never by path alone.
pub fn detect_existing(scan: &ShortcutScan, command: &str) -> Option<ExistingBinding> {
    if let Some(c) = scan
        .custom
        .iter()
        .find(|c| c.path == CUSTOM_PATH && is_keyriven_custom(c, command))
    {
        if let Some(existing) = existing_from_custom(c) {
            return Some(existing);
        }
    }
    scan.custom.iter().find_map(|c| {
        if c.path == CUSTOM_PATH {
            return None;
        }
        if is_keyriven_custom(c, command) {
            existing_from_custom(c)
        } else {
            None
        }
    })
}

// --- outcomes --------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateConflict {
    pub binding: String,
    pub label: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupOutcome {
    Configured {
        binding: String,
        label: String,
        path: String,
        reused_existing: bool,
        warning: Option<String>,
    },
    Disabled,
    NotConfigured,
    AllTaken {
        conflicts: Vec<CandidateConflict>,
    },
    Conflict {
        binding: String,
        label: String,
        source: String,
    },
    Unknown {
        message: String,
    },
    Denied {
        message: String,
    },
    Unsupported {
        message: String,
    },
    Failed {
        message: String,
    },
}

impl SetupOutcome {
    pub fn message(&self) -> String {
        match self {
            SetupOutcome::Configured {
                binding,
                label,
                reused_existing,
                warning,
                ..
            } => {
                let mut msg = if *reused_existing {
                    format!("Using existing shortcut {label} ({binding}), verified")
                } else {
                    format!("Shortcut {label} ({binding}), verified")
                };
                if let Some(w) = warning {
                    msg.push_str(&format!(" — note: {w}"));
                }
                msg
            }
            SetupOutcome::Disabled => "Shortcut disabled".to_string(),
            SetupOutcome::NotConfigured => "No shortcut configured".to_string(),
            SetupOutcome::AllTaken { conflicts } => {
                let list = conflicts
                    .iter()
                    .map(|c| format!("{} ({})", c.label, c.source))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("All preferred shortcuts are in use: {list}")
            }
            SetupOutcome::Conflict { label, source, .. } => {
                format!("{label} is already in use by {source}")
            }
            SetupOutcome::Unknown { message } => {
                format!("Could not verify existing shortcuts: {message}")
            }
            SetupOutcome::Denied { message } => {
                format!("GNOME denied the shortcut change: {message}")
            }
            SetupOutcome::Unsupported { message } => message.clone(),
            SetupOutcome::Failed { message } => message.clone(),
        }
    }
}

impl fmt::Display for SetupOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

fn map_cmd_error(e: CmdError) -> SetupOutcome {
    let msg = e.message();
    if e.not_found {
        SetupOutcome::Unsupported {
            message: "gsettings command not found; GNOME shortcut setup is unavailable".to_string(),
        }
    } else if e.is_no_schema() {
        SetupOutcome::Unsupported { message: msg }
    } else if e.is_denied() {
        SetupOutcome::Denied { message: msg }
    } else {
        SetupOutcome::Failed { message: msg }
    }
}

// --- GNOME shortcut manager ------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum CanonicalSlot {
    Free,
    Owned,
    Occupied(String),
}

pub struct GnomeShortcutManager<'a, R: GSettingsRunner> {
    pub runner: &'a R,
    /// Quoted command stored in the GNOME custom shortcut and autostart.
    pub command: String,
}

impl<'a, R: GSettingsRunner> GnomeShortcutManager<'a, R> {
    pub fn new(runner: &'a R, command: impl Into<String>) -> Self {
        GnomeShortcutManager {
            runner,
            command: command.into(),
        }
    }

    fn custom_schema(path: &str) -> String {
        format!("{CUSTOM_KEYBINDING_SCHEMA_PREFIX}{path}")
    }

    fn read_custom_paths(&self) -> Result<Vec<String>, SetupOutcome> {
        let raw = self
            .runner
            .get(MEDIA_KEYS_SCHEMA, "custom-keybindings")
            .map_err(map_cmd_error)?;
        parse_gvariant_string_array(&raw).map_err(|e| SetupOutcome::Unknown {
            message: format!("could not parse existing custom shortcuts: {e}"),
        })
    }

    fn write_custom_paths(&self, paths: &[String]) -> Result<(), SetupOutcome> {
        let value = format_gvariant_string_array(paths);
        self.runner
            .set(MEDIA_KEYS_SCHEMA, "custom-keybindings", &value)
            .map_err(map_cmd_error)
    }

    fn read_scalar(&self, schema_path: &str, key: &str) -> Result<String, SetupOutcome> {
        let raw = self.runner.get(schema_path, key).map_err(map_cmd_error)?;
        parse_gvariant_string(&raw).map_err(|e| SetupOutcome::Failed {
            message: format!("could not parse GNOME {key}: {e}"),
        })
    }

    /// Inspect the canonical shortcut slot, including inactive stored keys
    /// that are not listed in `custom-keybindings`, so an entry is only ever
    /// treated as free or Keyriven-owned when content evidence proves it.
    fn canonical_slot(&self, scan: &ShortcutScan) -> Result<CanonicalSlot, SetupOutcome> {
        let unknown_prefix = format!("custom shortcut {CUSTOM_PATH}: ");
        if let Some(unknown) = scan.unknown.iter().find(|u| u.starts_with(&unknown_prefix)) {
            let detail = unknown.strip_prefix(&unknown_prefix).unwrap_or(unknown);
            return Ok(CanonicalSlot::Occupied(format!(
                "an unreadable or malformed custom shortcut ({detail})"
            )));
        }
        if let Some(c) = scan.custom.iter().find(|c| c.path == CUSTOM_PATH) {
            if is_keyriven_custom(c, &self.command) {
                return Ok(CanonicalSlot::Owned);
            }
            return Ok(CanonicalSlot::Occupied(describe_custom_entry(c)));
        }
        let schema_path = Self::custom_schema(CUSTOM_PATH);
        let mut values: Vec<String> = Vec::with_capacity(3);
        for key in ["name", "command", "binding"] {
            let raw = match self.runner.get(&schema_path, key) {
                Ok(raw) => raw,
                Err(e) if e.not_found || e.is_no_schema() || e.is_denied() => {
                    return Err(map_cmd_error(e));
                }
                Err(e) => {
                    return Err(occupied_canonical_outcome(&format!(
                        "an unreadable custom shortcut ({key}: {})",
                        e.message()
                    )));
                }
            };
            match parse_gvariant_string(&raw) {
                Ok(value) => values.push(value),
                Err(e) => {
                    return Err(occupied_canonical_outcome(&format!(
                        "an unreadable or malformed custom shortcut ({key}: {e})"
                    )));
                }
            }
        }
        let (name, command, binding) = (&values[0], &values[1], &values[2]);
        if name.trim().is_empty() && command.trim().is_empty() && binding.trim().is_empty() {
            return Ok(CanonicalSlot::Free);
        }
        if entry_has_keyriven_identity(name, command, &self.command)
            && Chord::parse(binding).is_some()
        {
            return Ok(CanonicalSlot::Owned);
        }
        Ok(CanonicalSlot::Occupied(describe_stored_entry(
            name, command, binding,
        )))
    }

    fn read_snapshot(&self, schema_path: &str) -> Option<(String, String, String)> {
        let name = self.read_scalar(schema_path, "name").ok()?;
        let command = self.read_scalar(schema_path, "command").ok()?;
        let binding = self.read_scalar(schema_path, "binding").ok()?;
        Some((name, command, binding))
    }

    fn rollback(
        &self,
        path: &str,
        snapshot: Option<&(String, String, String)>,
        list_before: &[String],
    ) {
        let schema_path = Self::custom_schema(path);
        match snapshot {
            Some((name, command, binding)) => {
                let _ = self
                    .runner
                    .set(&schema_path, "name", &format_gvariant_string(name));
                let _ = self
                    .runner
                    .set(&schema_path, "command", &format_gvariant_string(command));
                let _ = self
                    .runner
                    .set(&schema_path, "binding", &format_gvariant_string(binding));
            }
            None => {
                let _ = self.runner.reset(&schema_path, "name");
                let _ = self.runner.reset(&schema_path, "command");
                let _ = self.runner.reset(&schema_path, "binding");
            }
        }
        if let Ok(current) = self.read_custom_paths() {
            if current != list_before {
                let _ = self.write_custom_paths(list_before);
            }
        }
    }

    fn verify_binding(
        &self,
        path: &str,
        chord: &Chord,
        check_conflicts: bool,
        also_owned: Option<&str>,
    ) -> Result<(), SetupOutcome> {
        let schema_path = Self::custom_schema(path);
        let name = self
            .read_scalar(&schema_path, "name")
            .map_err(|e| match e {
                SetupOutcome::Denied { message } => SetupOutcome::Denied { message },
                other => SetupOutcome::Failed {
                    message: format!("verification failed: {}", other.message()),
                },
            })?;
        let command = self
            .read_scalar(&schema_path, "command")
            .map_err(|e| match e {
                SetupOutcome::Denied { message } => SetupOutcome::Denied { message },
                other => SetupOutcome::Failed {
                    message: format!("verification failed: {}", other.message()),
                },
            })?;
        let binding_raw = self
            .read_scalar(&schema_path, "binding")
            .map_err(|e| match e {
                SetupOutcome::Denied { message } => SetupOutcome::Denied { message },
                other => SetupOutcome::Failed {
                    message: format!("verification failed: {}", other.message()),
                },
            })?;
        if name != "Keyriven" {
            return Err(SetupOutcome::Failed {
                message: format!(
                    "verification failed: shortcut name is '{name}', expected Keyriven"
                ),
            });
        }
        if command != self.command {
            return Err(SetupOutcome::Failed {
                message: format!(
                    "verification failed: shortcut command is '{command}', expected '{}'",
                    self.command
                ),
            });
        }
        match Chord::parse(&binding_raw) {
            Some(actual) if &actual == chord => {}
            _ => {
                return Err(SetupOutcome::Failed {
                    message: format!(
                        "verification failed: GNOME stored binding '{}' instead of '{}'",
                        binding_raw,
                        chord.to_gsettings()
                    ),
                });
            }
        }
        let paths = self.read_custom_paths().map_err(|e| match e {
            SetupOutcome::Denied { message } => SetupOutcome::Denied { message },
            other => SetupOutcome::Failed {
                message: format!("verification failed: {}", other.message()),
            },
        })?;
        let count = paths.iter().filter(|p| p.as_str() == path).count();
        if count != 1 {
            return Err(SetupOutcome::Failed {
                message: format!(
                    "verification failed: Keyriven shortcut path appears {count} times in GNOME custom shortcuts"
                ),
            });
        }
        let scan = scan_shortcuts(self.runner).map_err(|e| SetupOutcome::Failed {
            message: format!("verification failed: {}", e.into_outcome().message()),
        })?;
        if check_conflicts {
            let mut owned: Vec<&str> = vec![path];
            if let Some(other) = also_owned {
                if other != path {
                    owned.push(other);
                }
            }
            match conflict_for_owned(&scan, chord, &owned) {
                ConflictState::Free => {}
                ConflictState::Taken(source) => {
                    return Err(SetupOutcome::Failed {
                        message: format!(
                            "verification failed: {} now conflicts with {source}",
                            chord.display()
                        ),
                    });
                }
                ConflictState::Unknown(message) => {
                    return Err(SetupOutcome::Failed {
                        message: format!(
                            "verification failed: could not rule out conflicts: {message}"
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    fn apply_chord(
        &self,
        scan: &ShortcutScan,
        chord: &Chord,
        preserve_existing_conflict: bool,
    ) -> SetupOutcome {
        let existing = detect_existing(scan, &self.command);
        let path = if let Some(existing) = &existing {
            existing.path.clone()
        } else {
            match self.canonical_slot(scan) {
                Ok(CanonicalSlot::Free) | Ok(CanonicalSlot::Owned) => CUSTOM_PATH.to_string(),
                Ok(CanonicalSlot::Occupied(detail)) => {
                    return occupied_canonical_outcome(&detail);
                }
                Err(outcome) => return outcome,
            }
        };
        let own_paths = [path.as_str()];
        let mut warning = None;
        match conflict_for_owned(scan, chord, &own_paths) {
            ConflictState::Unknown(message) => return SetupOutcome::Unknown { message },
            ConflictState::Taken(source) => {
                if preserve_existing_conflict {
                    warning = Some(format!(
                        "{} also overlaps an existing binding ({source}); change it if it does not fire",
                        chord.display()
                    ));
                } else {
                    return SetupOutcome::Conflict {
                        binding: chord.to_gsettings(),
                        label: chord.display(),
                        source,
                    };
                }
            }
            ConflictState::Free => {}
        }

        let list_before = match self.read_custom_paths() {
            Ok(p) => p,
            Err(e) => return e,
        };
        let schema_path = Self::custom_schema(&path);
        let snapshot = self.read_snapshot(&schema_path);
        let was_in_list = list_before.iter().any(|p| p == &path);
        let reused_existing = existing.as_ref().map(|_| was_in_list).unwrap_or(false);

        let binding_text = chord.to_gsettings();
        let write_result = (|| -> Result<(), SetupOutcome> {
            self.runner
                .set(&schema_path, "name", &format_gvariant_string("Keyriven"))
                .map_err(map_cmd_error)?;
            self.runner
                .set(
                    &schema_path,
                    "command",
                    &format_gvariant_string(&self.command),
                )
                .map_err(map_cmd_error)?;
            self.runner
                .set(
                    &schema_path,
                    "binding",
                    &format_gvariant_string(&binding_text),
                )
                .map_err(map_cmd_error)?;
            let mut new_paths: Vec<String> = Vec::new();
            let mut inserted = false;
            for p in &list_before {
                if p == &path {
                    if !inserted {
                        new_paths.push(p.clone());
                        inserted = true;
                    }
                } else {
                    new_paths.push(p.clone());
                }
            }
            if !inserted {
                new_paths.push(path.clone());
            }
            if new_paths != list_before {
                self.write_custom_paths(&new_paths)?;
            }
            self.verify_binding(&path, chord, !preserve_existing_conflict, None)
        })();

        match write_result {
            Ok(()) => SetupOutcome::Configured {
                binding: binding_text,
                label: chord.display(),
                path,
                reused_existing,
                warning,
            },
            Err(err) => {
                self.rollback(&path, snapshot.as_ref(), &list_before);
                err
            }
        }
    }

    /// First-launch setup: adopt an existing Keyriven binding (updating its
    /// command path and verifying it) or pick the first conflict-free
    /// preferred shortcut. Never overwrites existing non-Keyriven bindings.
    pub fn setup_first_launch(&self) -> SetupOutcome {
        let scan = match scan_shortcuts(self.runner) {
            Ok(s) => s,
            Err(e) => return e.into_outcome(),
        };
        if let Some(existing) = detect_existing(&scan, &self.command) {
            return self.apply_chord(&scan, &existing.chord, true);
        }
        match self.canonical_slot(&scan) {
            Ok(CanonicalSlot::Occupied(detail)) => {
                return occupied_canonical_outcome(&detail);
            }
            Err(outcome) => return outcome,
            Ok(CanonicalSlot::Free) | Ok(CanonicalSlot::Owned) => {}
        }
        if !scan.unknown.is_empty() {
            return SetupOutcome::Unknown {
                message: scan.unknown.join("; "),
            };
        }
        let mut conflicts = Vec::new();
        for choice in preferred_choices() {
            let Some(chord) = Chord::parse(&choice.binding) else {
                continue;
            };
            match conflict_for(&scan, &chord, None) {
                ConflictState::Free => {
                    return self.apply_chord(&scan, &chord, false);
                }
                ConflictState::Taken(source) => conflicts.push(CandidateConflict {
                    binding: choice.binding,
                    label: choice.label,
                    source,
                }),
                ConflictState::Unknown(message) => {
                    return SetupOutcome::Unknown { message };
                }
            }
        }
        SetupOutcome::AllTaken { conflicts }
    }

    /// Update the stored command of an existing Keyriven binding (for a
    /// moved AppImage or changed install path) without changing its chord
    /// or recreating a binding that was removed externally.
    pub fn reconcile_command(&self) -> Option<SetupOutcome> {
        let scan = match scan_shortcuts(self.runner) {
            Ok(s) => s,
            Err(e) => return Some(e.into_outcome()),
        };
        let existing = detect_existing(&scan, &self.command)?;
        if existing.name == "Keyriven" && existing.command == self.command {
            return None;
        }
        Some(self.apply_chord(&scan, &existing.chord, true))
    }

    /// Manually apply a chosen chord (used by welcome/settings chooser).
    pub fn set_chord(&self, chord: &Chord) -> SetupOutcome {
        let scan = match scan_shortcuts(self.runner) {
            Ok(s) => s,
            Err(e) => return e.into_outcome(),
        };
        self.apply_chord(&scan, chord, false)
    }

    /// Verify whether the given chord is currently stored and active for
    /// Keyriven; reports a warning if an external binding overlaps it.
    pub fn check_chord(&self, chord: &Chord) -> SetupOutcome {
        let scan = match scan_shortcuts(self.runner) {
            Ok(s) => s,
            Err(e) => return e.into_outcome(),
        };
        let Some(existing) = detect_existing(&scan, &self.command) else {
            return SetupOutcome::NotConfigured;
        };
        if &existing.chord != chord {
            return SetupOutcome::Failed {
                message: format!(
                    "GNOME has '{}' instead of '{}'",
                    existing.chord.display(),
                    chord.display()
                ),
            };
        }
        let warning = match conflict_for(&scan, chord, Some(&existing.path)) {
            ConflictState::Taken(source) => {
                Some(format!("also overlaps an existing binding ({source})"))
            }
            ConflictState::Unknown(message) => {
                return SetupOutcome::Unknown { message };
            }
            ConflictState::Free => None,
        };
        if let Err(err) = self.verify_binding(&existing.path, chord, false, None) {
            return err;
        }
        SetupOutcome::Configured {
            binding: chord.to_gsettings(),
            label: chord.display(),
            path: existing.path,
            reused_existing: true,
            warning,
        }
    }

    /// Disable Keyriven's shortcut by removing only verified Keyriven-owned
    /// paths from GNOME's custom-keybindings list. Other custom shortcuts
    /// are untouched.
    pub fn disable(&self) -> SetupOutcome {
        let scan = match scan_shortcuts(self.runner) {
            Ok(s) => s,
            Err(e) => return e.into_outcome(),
        };
        // Disabling only touches our own custom-keybinding entry; an
        // unreadable built-in schema elsewhere must not block opting out.
        let custom_unknown: Vec<String> = scan
            .unknown
            .iter()
            .filter(|u| u.starts_with("custom"))
            .cloned()
            .collect();
        if !custom_unknown.is_empty() {
            let unknown_prefix = format!("custom shortcut {CUSTOM_PATH}: ");
            if let Some(unknown) = custom_unknown
                .iter()
                .find(|u| u.starts_with(&unknown_prefix))
            {
                let detail = unknown.strip_prefix(&unknown_prefix).unwrap_or(unknown);
                return occupied_canonical_outcome(&format!(
                    "an unreadable or malformed custom shortcut ({detail})"
                ));
            }
            return SetupOutcome::Unknown {
                message: custom_unknown.join("; "),
            };
        }
        let list_before = match self.read_custom_paths() {
            Ok(p) => p,
            Err(e) => return e,
        };
        let mut targets: HashSet<String> = HashSet::new();
        for c in &scan.custom {
            if is_keyriven_custom(c, &self.command) {
                targets.insert(c.path.clone());
            }
        }
        if targets.is_empty() {
            return match self.canonical_slot(&scan) {
                Ok(CanonicalSlot::Occupied(detail)) => occupied_canonical_outcome(&detail),
                Err(outcome) => outcome,
                Ok(CanonicalSlot::Free) | Ok(CanonicalSlot::Owned) => SetupOutcome::NotConfigured,
            };
        }
        let new_paths: Vec<String> = list_before
            .iter()
            .filter(|p| !targets.contains(p.as_str()))
            .cloned()
            .collect();
        if new_paths == list_before {
            return SetupOutcome::NotConfigured;
        }
        if let Err(e) = self.write_custom_paths(&new_paths) {
            return e;
        }
        match self.read_custom_paths() {
            Ok(paths) if paths == new_paths => {
                // Best effort: clear our own keys so stale data is not left
                // behind. Failure here does not affect the disabled state.
                for path in &targets {
                    let schema_path = Self::custom_schema(path);
                    let _ = self.runner.reset(&schema_path, "name");
                    let _ = self.runner.reset(&schema_path, "command");
                    let _ = self.runner.reset(&schema_path, "binding");
                }
                SetupOutcome::Disabled
            }
            Ok(_) => SetupOutcome::Failed {
                message: "verification failed: Keyriven shortcut is still registered".to_string(),
            },
            Err(e) => SetupOutcome::Failed {
                message: format!("verification failed: {}", e.message()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gnome_and_ibus_chords_equivalently() {
        let gnome = Chord::parse("<Control><Alt>space").unwrap();
        assert_eq!(gnome.to_gsettings(), "<Control><Alt>space");
        assert_eq!(gnome.display(), "Ctrl+Alt+Space");
        assert_eq!(Chord::parse("<Primary><Mod1>Space").unwrap(), gnome);
        assert_eq!(Chord::parse("Control+Alt+space").unwrap(), gnome);
        assert_eq!(Chord::parse("Ctrl+Alt+Space").unwrap(), gnome);
        assert_eq!(
            Chord::parse("<Super>space").unwrap().to_gsettings(),
            "<Super>space"
        );
        assert_eq!(
            Chord::parse("<Super>space").unwrap().display(),
            "Super+Space"
        );
        assert_eq!(
            Chord::parse("Control+space").unwrap().display(),
            "Ctrl+Space"
        );
        assert_eq!(Chord::parse("Alt+Space").unwrap().display(), "Alt+Space");
        assert!(Chord::parse("").is_none());
        assert!(Chord::parse("<Bogus>space").is_none());
        assert!(Chord::parse("Alt+Release+Alt_R").is_none());
        // Unrelated IBus chords still parse as different chords.
        assert_ne!(Chord::parse("Alt+Kanji").unwrap(), gnome);
    }

    #[test]
    fn preferred_choices_order_and_labels() {
        let choices = preferred_choices();
        let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Alt+Space", "Super+Space", "Ctrl+Space", "Ctrl+Alt+Space"]
        );
        assert_eq!(choices[3].binding, "<Control><Alt>space");
    }

    #[test]
    fn gvariant_parsing_and_formatting_roundtrip() {
        assert_eq!(
            parse_gvariant_string_array("@as []").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            parse_gvariant_string_array("['<Super>space', 'XF86Keyboard']").unwrap(),
            vec!["<Super>space", "XF86Keyboard"]
        );
        assert_eq!(
            parse_gvariant_string_array("@as ['/a/', \"/b/\"]").unwrap(),
            vec!["/a/", "/b/"]
        );
        assert_eq!(parse_gvariant_string("'Keyriven'").unwrap(), "Keyriven");
        assert_eq!(parse_gvariant_string("''").unwrap(), "");
        assert_eq!(parse_gvariant_string("@s 'a\\'b'").unwrap(), "a'b");
        let items = vec!["/a/'b/".to_string(), "/c\\d/".to_string()];
        let text = format_gvariant_string_array(&items);
        assert_eq!(parse_gvariant_string_array(&text).unwrap(), items);
        assert_eq!(
            parse_gvariant_string(&format_gvariant_string("<Alt>space")).unwrap(),
            "<Alt>space"
        );
        assert!(parse_gvariant_string_array("not-an-array").is_err());
    }

    #[test]
    fn command_resolution_heuristics() {
        assert!(command_looks_like_keyriven("keyriven", "/usr/bin/keyriven"));
        assert!(command_looks_like_keyriven(
            "/home/u/.local/bin/keyriven",
            "/usr/bin/keyriven"
        ));
        assert!(command_looks_like_keyriven(
            "/tmp/keyriven-0.1.0-x86_64.AppImage",
            "/usr/bin/keyriven"
        ));
        assert!(command_looks_like_keyriven(
            "\"/tmp/my dir/keyriven.AppImage\"",
            "/usr/bin/keyriven"
        ));
        assert!(!command_looks_like_keyriven("firefox", "/usr/bin/keyriven"));
    }
}
