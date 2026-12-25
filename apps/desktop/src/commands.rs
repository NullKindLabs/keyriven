//! Built-in discoverable launcher commands. These are static catalog rows
//! (never derived from clipboard text or AI) that switch the palette into the
//! existing local search modes: Clipboard History (`~`) and Snippets (`!`).

use crate::catalog::AppEntry;
use crate::search::fuzzy_score;
use crate::settings::{normalize_alias, QuickLink};
use crate::usage::UsageStore;

pub const COMMAND_ALIAS_SCORE: i64 = 300;
pub const COMMAND_TEXT_BONUS: i64 = 25;
/// Explicit priority tier for an unclaimed exact built-in alias (`cb`/`sn`).
/// Normal text matches (apps, quicklinks, command titles) are `PRIORITY_NORMAL`.
pub const PRIORITY_COMMAND_ALIAS: u8 = 1;
pub const PRIORITY_NORMAL: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinCommand {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub prefix: &'static str,
    pub alias: &'static str,
}

pub const COMMANDS: &[BuiltinCommand] = &[
    BuiltinCommand {
        id: "command:clipboard-history",
        title: "Clipboard History",
        subtitle: "Command · Search local clipboard history (cb or ~)",
        prefix: "~",
        alias: "cb",
    },
    BuiltinCommand {
        id: "command:snippets",
        title: "Snippets",
        subtitle: "Command · Search and copy local snippets (sn or !)",
        prefix: "!",
        alias: "sn",
    },
    BuiltinCommand {
        id: "command:windows",
        title: "Windows",
        subtitle: "Command · Search and manage open windows (win or :)",
        prefix: ":",
        alias: "win",
    },
];

/// Score one command for a plain local query. Exact aliases (`cb`/`sn`) are
/// matched only as the whole trimmed query and are suppressed when an app has
/// that exact name or a user quicklink alias claims it. Other queries use
/// normal text matching so queries starting with `cb`/`sn` remain app searches.
fn alias_claimed(lower: &str, apps: &[AppEntry], quicklinks: &[QuickLink]) -> bool {
    let exact_app_name = apps
        .iter()
        .any(|app| app.name.trim().to_lowercase() == lower);
    let user_alias = quicklinks
        .iter()
        .any(|q| !q.alias.is_empty() && normalize_alias(&q.alias) == lower);
    exact_app_name || user_alias
}

/// Whether `query` is an unclaimed exact built-in alias for `command`.
pub fn exact_alias_unclaimed(
    query: &str,
    command: &BuiltinCommand,
    apps: &[AppEntry],
    quicklinks: &[QuickLink],
) -> bool {
    let q = query.trim();
    !q.is_empty()
        && q.to_lowercase() == command.alias
        && !alias_claimed(&q.to_lowercase(), apps, quicklinks)
}

pub fn score_command(
    query: &str,
    command: &BuiltinCommand,
    apps: &[AppEntry],
    quicklinks: &[QuickLink],
) -> Option<i64> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let lower = q.to_lowercase();
    if lower == command.alias && alias_claimed(&lower, apps, quicklinks) {
        return None;
    }
    let mut best: Option<i64> = None;
    let mut consider = |score: i64| {
        if best.is_none_or(|current| score > current) {
            best = Some(score);
        }
    };
    if lower == command.alias {
        consider(COMMAND_ALIAS_SCORE);
    }
    if let Some(score) = fuzzy_score(q, command.title) {
        consider(score + COMMAND_TEXT_BONUS);
    }
    best
}

/// Rank built-in commands with an explicit priority tier: an unclaimed exact
/// alias (`cb`/`sn`) is returned with `PRIORITY_COMMAND_ALIAS` before normal
/// text matches, and priority is applied before truncation.
pub fn rank_commands<'a>(
    query: &str,
    commands: &'a [BuiltinCommand],
    apps: &[AppEntry],
    quicklinks: &[QuickLink],
    usage: &UsageStore,
    now: u64,
    limit: usize,
) -> Vec<(u8, i64, &'a BuiltinCommand)> {
    let mut scored: Vec<(u8, i64, &BuiltinCommand)> = commands
        .iter()
        .filter_map(|command| {
            let base = score_command(query, command, apps, quicklinks)?;
            let boost = usage.boost(command.id, now);
            let priority = if exact_alias_unclaimed(query, command, apps, quicklinks) {
                PRIORITY_COMMAND_ALIAS
            } else {
                PRIORITY_NORMAL
            };
            Some((priority, base + boost, command))
        })
        .collect();
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.title.to_lowercase().cmp(&b.2.title.to_lowercase()))
            .then_with(|| a.2.id.cmp(b.2.id))
    });
    scored.truncate(limit.min(COMMANDS.len()));
    scored
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::AppEntry;

    fn app(name: &str) -> AppEntry {
        AppEntry {
            id: format!("{name}.desktop"),
            name: name.to_string(),
            generic_name: String::new(),
            comment: String::new(),
            icon_name: None,
            exec_name: name.to_lowercase(),
            keywords: vec![],
            categories: vec![],
        }
    }

    fn quicklink(alias: &str) -> QuickLink {
        QuickLink {
            label: "Link".to_string(),
            url: "https://example.com".to_string(),
            alias: alias.to_string(),
        }
    }

    #[test]
    fn exact_aliases_and_title_search_are_discoverable() {
        let clipboard = &COMMANDS[0];
        let snippets = &COMMANDS[1];
        assert_eq!(score_command("cb", clipboard, &[], &[]), Some(300));
        assert_eq!(score_command(" CB ", clipboard, &[], &[]), Some(300));
        assert_eq!(score_command("sn", snippets, &[], &[]), Some(300));
        assert!(score_command("clipboard", clipboard, &[], &[]).is_some());
        assert!(score_command("clipboard history", clipboard, &[], &[]).is_some());
        assert!(score_command("snippets", snippets, &[], &[]).is_some());
    }

    #[test]
    fn prefixes_and_multiword_queries_do_not_trigger_aliases() {
        let clipboard = &COMMANDS[0];
        let snippets = &COMMANDS[1];
        for query in ["cb report", "cbm", "cbx", "sn something", "snap", "snx"] {
            assert_eq!(score_command(query, clipboard, &[], &[]), None, "{query}");
            assert_eq!(score_command(query, snippets, &[], &[]), None, "{query}");
        }
        // Exact app name or user quicklink alias wins over the shortcut.
        assert_eq!(score_command("cb", clipboard, &[app("CB")], &[]), None);
        assert_eq!(
            score_command("cb", clipboard, &[], &[quicklink("cb")]),
            None
        );
        assert_eq!(score_command("sn", snippets, &[], &[quicklink("SN")]), None);
    }

    #[test]
    fn ranking_uses_bounded_usage_and_deterministic_ties() {
        let mut usage = UsageStore::default();
        for _ in 0..100 {
            usage.record_success("command:clipboard-history", 1_760_000_000);
        }
        let ranked = rank_commands("cb", COMMANDS, &[], &[], &usage, 1_760_000_010, 8);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].0, PRIORITY_COMMAND_ALIAS);
        assert_eq!(ranked[0].1, 350);
        let again = rank_commands("cb", COMMANDS, &[], &[], &usage, 1_760_000_010, 8);
        assert_eq!(ranked, again);
    }
}
