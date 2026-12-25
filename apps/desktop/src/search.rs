//! Pure fuzzy matching and ranking. No GTK, no I/O: fully unit-testable.
//!
//! Scoring is a subsequence matcher with bonuses for exact/prefix matches,
//! word boundaries and consecutive runs. Desktop owns app ranking per the
//! integration contract; the engine never ranks plain (unprefixed) searches.
//! The explicit `/` prefix is the only way a plain search reaches the engine.

use crate::catalog::AppEntry;
use crate::settings::{normalize_alias, FavoriteRef, QuickLink};
use crate::usage::UsageStore;

/// How a query should be routed. Routing is decided locally, before any I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Plain text: search the local app catalog and quicklinks only.
    Local,
    /// `=`, `>` or `@` prefix: forward to the engine over the pipe, unchanged.
    Engine,
    /// `/` prefix: explicit engine plain (file) search. The `/` is stripped
    /// locally and the remainder is forwarded as a plain engine query.
    EnginePlain,
    /// `?` prefix: BYOK AI, handled locally on explicit submission only.
    Ai,
    /// `!` prefix: local snippets (`!name`), copied on Enter. Never leaves the machine.
    Snippet,
    /// `~` prefix: local clipboard history search. Never leaves the machine.
    Clipboard,
    /// `:` prefix: open-window search and management.
    Window,
}

/// Decide routing from the first character. `?` queries are never routed to
/// the engine, and plain queries never leave the machine. A leading `/`
/// routes to the engine's plain search so local file/command search is
/// reachable without making every plain query leave the machine.
pub fn route(query: &str) -> Route {
    match query.chars().next() {
        Some('?') => Route::Ai,
        Some('!') => Route::Snippet,
        Some('~') => Route::Clipboard,
        Some(':') => Route::Window,
        Some('=') | Some('>') | Some('@') => Route::Engine,
        Some('/') => Route::EnginePlain,
        _ => Route::Local,
    }
}

/// The plain engine query for a `/`-prefixed query: strip the `/`, trim,
/// and return the remainder — unless it is empty or itself starts with a
/// special prefix (`=`, `>`, `@`, `?` or `/`). Such values are never
/// forwarded: `/=2+2` must not become a calculator query, `/?…` must not
/// reach the engine, and `/` alone must not send an empty search.
pub fn plain_engine_query(query: &str) -> Option<&str> {
    let rest = query.strip_prefix('/')?.trim();
    if rest.is_empty() {
        return None;
    }
    match rest.chars().next() {
        Some('=') | Some('>') | Some('@') | Some('?') | Some('/') => None,
        _ => Some(rest),
    }
}

/// The exact query to forward to the engine for `query`, if any. `=`/`>`/`@`
/// queries are forwarded unchanged (existing contract); `/` queries are
/// forwarded stripped via [`plain_engine_query`]. Local and AI queries —
/// and invalid `/` queries — return `None` and must not reach the engine.
pub fn engine_query(query: &str) -> Option<&str> {
    match route(query) {
        Route::Engine => Some(query),
        Route::EnginePlain => plain_engine_query(query),
        Route::Local | Route::Ai | Route::Snippet | Route::Clipboard | Route::Window => None,
    }
}

/// Does this query look like an AI question (`?` + non-empty text)?
pub fn ai_question(query: &str) -> Option<&str> {
    let rest = query.strip_prefix('?')?.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

/// Fuzzy subsequence score of `query` against `candidate` (case-insensitive).
/// Returns `None` when the query is not a subsequence of the candidate.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    let q: Vec<char> = query.chars().collect();
    let c: Vec<char> = candidate.chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    if c.is_empty() || q.len() > c.len() {
        return None;
    }
    let lower_c: Vec<char> = c
        .iter()
        .map(|ch| ch.to_lowercase().next().unwrap_or(*ch))
        .collect();
    let lower_q: Vec<char> = q
        .iter()
        .map(|ch| ch.to_lowercase().next().unwrap_or(*ch))
        .collect();

    let mut score: i64 = 0;
    let mut qi = 0usize;
    let mut prev_matched = false;
    for (ci, &ch) in lower_c.iter().enumerate() {
        if qi < lower_q.len() && ch == lower_q[qi] {
            score += 10;
            if ci == 0 {
                score += 20; // starts the field
            } else {
                let prev = c[ci - 1];
                let boundary =
                    !prev.is_alphanumeric() || (prev.is_lowercase() && c[ci].is_uppercase());
                if boundary {
                    score += 15;
                }
            }
            if prev_matched {
                score += 10; // consecutive run
            }
            prev_matched = true;
            qi += 1;
        } else {
            prev_matched = false;
            if qi < lower_q.len() {
                score -= 1; // gap penalty
            }
        }
    }
    if qi < lower_q.len() {
        return None;
    }
    let full_q: String = lower_q.iter().collect();
    let full_c: String = lower_c.iter().collect();
    if full_c == full_q {
        score += 200;
    } else if full_c.starts_with(&full_q) {
        score += 100;
    }
    Some(score)
}

/// Score an app against a query: best field wins, name weighted highest.
pub fn score_app(query: &str, app: &AppEntry) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut consider = |text: &str, bonus: i64| {
        if let Some(s) = fuzzy_score(query, text) {
            let v = s + bonus;
            if best.is_none_or(|b| v > b) {
                best = Some(v);
            }
        }
    };
    consider(&app.name, 30);
    consider(&app.generic_name, 15);
    for kw in &app.keywords {
        consider(kw, 10);
    }
    consider(&app.comment, 5);
    consider(&app.exec_name, 5);
    for cat in &app.categories {
        consider(cat, 0);
    }
    best
}

/// Whether `app` is in the local favorites list (keyed by desktop id).
pub fn is_favorite_app(favorites: &[FavoriteRef], app: &AppEntry) -> bool {
    favorites
        .iter()
        .any(|fav| fav.kind == "app" && fav.key == app.id)
}

pub fn is_favorite_quicklink(favorites: &[FavoriteRef], quicklink: &QuickLink) -> bool {
    favorites.iter().any(|fav| {
        fav.kind == "quicklink" && (fav.key == quicklink.url || fav.key == quicklink.label)
    })
}

pub fn is_favorite_snippet(favorites: &[FavoriteRef], name: &str) -> bool {
    favorites
        .iter()
        .any(|fav| fav.kind == "snippet" && fav.key == name)
}

/// Score a quicklink against a query, preferring an exact alias match.
pub fn score_quicklink(query: &str, quicklink: &QuickLink) -> Option<i64> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let lower = query.to_lowercase();
    let mut best: Option<i64> = None;
    let mut consider = |score: i64| {
        if best.is_none_or(|current| score > current) {
            best = Some(score);
        }
    };
    if !quicklink.alias.is_empty() {
        let alias = normalize_alias(&quicklink.alias);
        if alias == lower {
            consider(360);
        } else if alias.starts_with(&lower) {
            consider(260);
        } else if let Some(score) = fuzzy_score(query, &quicklink.alias) {
            consider(score + 160);
        }
    }
    if let Some(score) = fuzzy_score(query, &quicklink.label) {
        consider(score + 90);
    }
    if let Some(score) = fuzzy_score(query, &quicklink.url) {
        consider(score + 20);
    }
    best
}

/// Rank apps with their scores. Empty query: favorites first, then bounded
/// usage boost and name. Non-empty: fuzzy text score plus a modest bounded
/// usage boost (max 50), deterministic ties by name then id.
pub fn rank_apps_scored<'a>(
    query: &str,
    apps: &'a [AppEntry],
    usage: &UsageStore,
    favorites: &[FavoriteRef],
    now: u64,
    limit: usize,
) -> Vec<(i64, &'a AppEntry)> {
    let q = query.trim();
    let mut scored: Vec<(i64, &AppEntry)> = Vec::new();
    if q.is_empty() {
        for app in apps {
            let boost = usage.boost(&app.id, now);
            let favorite = if is_favorite_app(favorites, app) {
                100_000
            } else {
                0
            };
            scored.push((favorite + boost, app));
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.name.cmp(&b.1.name))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
    } else {
        for app in apps {
            if let Some(s) = score_app(q, app) {
                let boost = usage.boost(&app.id, now);
                let favorite = if is_favorite_app(favorites, app) {
                    40
                } else {
                    0
                };
                scored.push((s + boost + favorite, app));
            }
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.name.cmp(&b.1.name))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
    }
    scored.truncate(limit);
    scored
}

/// Rank apps for `query`. Empty query: favored/most-used first, then name.
/// Non-empty: fuzzy score plus bounded usage/favorite boosts.
pub fn rank_apps<'a>(
    query: &str,
    apps: &'a [AppEntry],
    usage: &UsageStore,
    now: u64,
    limit: usize,
) -> Vec<&'a AppEntry> {
    rank_apps_scored(query, apps, usage, &[], now, limit)
        .into_iter()
        .map(|(_, app)| app)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn routing_prefixes() {
        assert_eq!(route("firefox"), Route::Local);
        assert_eq!(route("=2+2"), Route::Engine);
        assert_eq!(route(">ls -la"), Route::Engine);
        assert_eq!(route("@tool {}"), Route::Engine);
        assert_eq!(route("/report.txt"), Route::EnginePlain);
        assert_eq!(route("/"), Route::EnginePlain);
        assert_eq!(route("?what is this"), Route::Ai);
        assert_eq!(route("!sig"), Route::Snippet);
        assert_eq!(route("~clip"), Route::Clipboard);
        assert_eq!(route(":firefox"), Route::Window);
        assert_eq!(route(""), Route::Local);
    }

    #[test]
    fn slash_prefix_strips_to_plain_engine_query() {
        assert_eq!(plain_engine_query("/report.txt"), Some("report.txt"));
        assert_eq!(
            plain_engine_query("/  report final.pdf"),
            Some("report final.pdf")
        );
        assert_eq!(engine_query("/notes"), Some("notes"));
        // Existing =/>/@ contract: forwarded unchanged, prefix included.
        assert_eq!(engine_query("= 2+2"), Some("= 2+2"));
        assert_eq!(engine_query(">ls -la"), Some(">ls -la"));
        assert_eq!(engine_query("@tool {}"), Some("@tool {}"));
    }

    #[test]
    fn slash_prefix_never_forwards_empty_or_special_prefixes() {
        // Empty values after stripping.
        assert_eq!(plain_engine_query("/"), None);
        assert_eq!(plain_engine_query("/   "), None);
        assert_eq!(engine_query("/"), None);
        assert_eq!(engine_query("/  "), None);
        // Stripped values starting with a special prefix must not be
        // forwarded (they would smuggle =/>/@/?// semantics to the engine).
        for q in [
            "/=2+2",
            "/ =2+2",
            "/>ls -la",
            "/@tool {}",
            "/?what",
            "//etc",
            "/ /x",
        ] {
            assert_eq!(plain_engine_query(q), None, "{q:?}");
            assert_eq!(engine_query(q), None, "{q:?}");
        }
        // Local and AI queries never reach the engine either.
        assert_eq!(engine_query("firefox"), None);
        assert_eq!(engine_query("?what is this"), None);
        assert_eq!(engine_query("!sig"), None);
        assert_eq!(engine_query("~clip"), None);
        assert_eq!(engine_query(":firefox"), None);
        assert_eq!(engine_query(""), None);
        assert_eq!(plain_engine_query("report.txt"), None);
    }

    #[test]
    fn ai_question_strips_prefix() {
        assert_eq!(ai_question("? hello there"), Some("hello there"));
        assert_eq!(ai_question("?hello"), Some("hello"));
        assert_eq!(ai_question("?"), None);
        assert_eq!(ai_question("?  "), None);
        assert_eq!(ai_question("plain"), None);
    }

    #[test]
    fn fuzzy_exact_prefix_boundary() {
        assert!(
            fuzzy_score("fire", "Firefox").unwrap() > fuzzy_score("fire", "xfirebomb").unwrap()
        );
        assert!(fuzzy_score("fire", "fire").unwrap() > fuzzy_score("fire", "Firefox").unwrap());
        assert!(fuzzy_score("fb", "FooBar").is_some()); // camelCase boundary
        assert!(fuzzy_score("fb", "foo bar").is_some()); // word boundary
        assert_eq!(fuzzy_score("zz", "Firefox"), None);
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn ranking_prefers_name_match_and_usage_breaks_ties() {
        let apps = vec![app("Files"), app("Firefox"), app("Firewall")];
        let usage = UsageStore::default();
        let ranked = rank_apps("fire", &apps, &usage, 1_760_000_000, 10);
        assert_eq!(ranked[0].name, "Firefox");

        let now = 1_760_000_000u64;
        let mut usage = UsageStore::default();
        for _ in 0..3 {
            usage.record_success("Firefox.desktop", now);
        }
        let ranked = rank_apps("", &apps, &usage, now + 10, 2);
        assert_eq!(ranked[0].name, "Firefox");
        assert_eq!(ranked.len(), 2); // bounded
    }

    #[test]
    fn generic_name_and_keywords_match() {
        let mut a = app("Ptyxis");
        a.generic_name = "Terminal".to_string();
        a.keywords = vec!["shell".to_string()];
        assert!(score_app("term", &a).is_some());
        assert!(score_app("shell", &a).is_some());
        assert!(score_app("nope", &a).is_none());
    }
    #[test]
    fn snippet_and_clipboard_prefixes_never_reach_the_engine() {
        for query in ["!sig", "!", "! unknown", "~", "~clip", "~hello world"] {
            assert!(engine_query(query).is_none(), "{query}");
        }
        assert_eq!(route("!sig"), Route::Snippet);
        assert_eq!(route("~clip"), Route::Clipboard);
    }

    #[test]
    fn quicklink_alias_matches_exactly_and_beats_fuzzy() {
        let gh = QuickLink {
            label: "GitHub".to_string(),
            url: "https://github.com".to_string(),
            alias: "gh".to_string(),
        };
        let docs = QuickLink {
            label: "Docs".to_string(),
            url: "https://example.com/docs".to_string(),
            alias: "docs".to_string(),
        };
        assert_eq!(score_quicklink("gh", &gh), Some(360));
        assert!(score_quicklink("g", &gh).unwrap() > 0);
        assert!(
            score_quicklink("docs", &docs).unwrap() > score_quicklink("docs", &gh).unwrap_or(0)
        );
        assert_eq!(score_quicklink("zzzz", &gh), None);
        let favorites = vec![FavoriteRef {
            kind: "quicklink".to_string(),
            key: "https://github.com".to_string(),
        }];
        assert!(is_favorite_quicklink(&favorites, &gh));
        assert!(!is_favorite_quicklink(&favorites, &docs));
    }
    #[test]
    fn bounded_usage_boost_preserves_text_relevance() {
        let now = 1_760_000_000u64;
        let mut weak = app("Rxxexxpxxoxxrxt");
        weak.name = "Rxxexxpxxoxxrxt".to_string();
        let strong = app("Report");
        let apps = vec![strong, weak];
        let mut usage = UsageStore::default();
        for _ in 0..100 {
            usage.record_success("Rxxexxpxxoxxrxt.desktop", now);
        }
        let ranked = rank_apps_scored("report", &apps, &usage, &[], now + 10, 10);
        assert_eq!(ranked[0].1.name, "Report");
        assert!(ranked[1].0 <= 260, "bonus must stay modest/bounded");
        let again = rank_apps_scored("report", &apps, &usage, &[], now + 10, 10);
        assert_eq!(ranked, again);
    }
}
