//! Launcher snippets: `!name` expands a local plain-text template and copies
//! it. `{date}` expands to the current local date (`YYYY-MM-DD`). Nothing is
//! expanded system-wide or auto-pasted; snippets never leave the machine.

use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_SNIPPETS: usize = 200;
pub const MAX_SNIPPET_NAME_BYTES: usize = 48;
pub const MAX_SNIPPET_TEMPLATE_BYTES: usize = 16_384;
pub const MAX_SNIPPET_RENDERED_BYTES: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

pub fn valid_snippet_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= MAX_SNIPPET_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn normalize_snippet(name: &str, text: &str) -> Result<Snippet, String> {
    let name = name.trim().to_ascii_lowercase();
    if !valid_snippet_name(&name) {
        return Err(
            "snippet name must be 1-48 letters, digits, dots, dashes or underscores".to_string(),
        );
    }
    if text.len() > MAX_SNIPPET_TEMPLATE_BYTES {
        return Err("snippet text is too long".to_string());
    }
    if text.trim().is_empty() {
        return Err("snippet text must not be empty".to_string());
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("snippet text contains unsupported control characters".to_string());
    }
    Ok(Snippet {
        name,
        text: text.replace("\r\n", "\n").replace('\r', "\n"),
    })
}

pub fn escape_snippet_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

pub fn unescape_snippet_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parse one settings/UI line: `name | text`. Text supports `\n`, `\t` and
/// `\\` escapes so multiline snippets stay one line in settings.conf.
pub fn parse_snippet_line(line: &str) -> Result<Snippet, String> {
    let (name, text) = line
        .split_once('|')
        .ok_or_else(|| "snippet must be 'name | text'".to_string())?;
    normalize_snippet(name, &unescape_snippet_text(text.trim()))
}

pub fn snippet_to_line(snippet: &Snippet) -> String {
    format!("{} | {}", snippet.name, escape_snippet_text(&snippet.text))
}

/// Expand `{date}` using the supplied local date string. Deterministic.
pub fn expand_snippet(template: &str, date: &str) -> String {
    let safe_date: String = date
        .trim()
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '-')
        .take(10)
        .collect();
    let expanded = template.replace("{date}", &safe_date);
    if expanded.len() <= MAX_SNIPPET_RENDERED_BYTES {
        return expanded;
    }
    let mut end = MAX_SNIPPET_RENDERED_BYTES;
    while end > 0 && !expanded.is_char_boundary(end) {
        end -= 1;
    }
    expanded[..end].to_string()
}

pub fn snippet_preview(rendered: &str, max_chars: usize) -> String {
    let collapsed = rendered.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let mut out: String = collapsed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn utc_date_from_epoch(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}

/// Current local date for `{date}` expansion, falling back to UTC if the
/// local timezone is unavailable. Uses GLib's date API (already a GTK dep).
pub fn today_date() -> String {
    if let Ok(now) = gtk4::glib::DateTime::now_local() {
        if let Ok(formatted) = now.format("%Y-%m-%d") {
            let value = formatted.to_string();
            if value.len() == 10 && value.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
                return value;
            }
        }
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    utc_date_from_epoch(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_validation_and_limits() {
        let snippet = normalize_snippet(" Sig ", "Best,\r\nme").unwrap();
        assert_eq!(snippet.name, "sig");
        assert_eq!(snippet.text, "Best,\nme");
        assert!(normalize_snippet("bad name", "x").is_err());
        assert!(normalize_snippet("sig", "   ").is_err());
        assert!(normalize_snippet("sig", &"x".repeat(MAX_SNIPPET_TEMPLATE_BYTES + 1)).is_err());
        assert!(normalize_snippet("sig", "bad\0text").is_err());
    }

    #[test]
    fn snippet_line_roundtrip_handles_multiline_and_backslashes() {
        let snippet = normalize_snippet("sig", "Line one {date}\nPath \\tmp\tEnd").unwrap();
        let line = snippet_to_line(&snippet);
        assert!(!line.contains('\n'));
        let parsed = parse_snippet_line(&line).unwrap();
        assert_eq!(parsed, snippet);
        assert!(parse_snippet_line("missing separator").is_err());
        assert!(parse_snippet_line("bad name | text").is_err());
    }

    #[test]
    fn date_expansion_is_plain_text_and_deterministic() {
        assert_eq!(
            expand_snippet("Best, {date}!\n{date}", "2026-12-22"),
            "Best, 2026-12-22!\n2026-12-22"
        );
        assert_eq!(expand_snippet("No token", "2026-12-22"), "No token");
        assert_eq!(snippet_preview(" a\n  b  ", 20), "a b");
        assert_eq!(utc_date_from_epoch(0), "1970-01-01");
        assert_eq!(utc_date_from_epoch(1_798_000_000), "2026-12-23");
    }
}
