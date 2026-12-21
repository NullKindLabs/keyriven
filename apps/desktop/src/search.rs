//! Pure fuzzy matching and ranking. No GTK, no I/O: fully unit-testable.
//!
//! Scoring is a subsequence matcher with bonuses for exact/prefix matches,
//! word boundaries and consecutive runs. Desktop owns app ranking per the
//! integration contract; the engine never ranks plain (unprefixed) searches.
//! The explicit `/` prefix is the only way a plain search reaches the engine.

use crate::catalog::AppEntry;
use std::collections::HashMap;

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
}

/// Decide routing from the first character. `?` queries are never routed to
/// the engine, and plain queries never leave the machine. A leading `/`
/// routes to the engine's plain search so local file/command search is
/// reachable without making every plain query leave the machine.
pub fn route(query: &str) -> Route {
    match query.chars().next() {
        Some('?') => Route::Ai,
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
        Route::Local | Route::Ai => None,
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

/// Rank apps for `query`. Empty query: most-used first, then name.
/// Non-empty: fuzzy score plus a small usage boost. Bounded by `limit`.
pub fn rank_apps<'a>(
    query: &str,
    apps: &'a [AppEntry],
    usage: &HashMap<String, u64>,
    limit: usize,
) -> Vec<&'a AppEntry> {
    let q = query.trim();
    let mut scored: Vec<(i64, &AppEntry)> = Vec::new();
    if q.is_empty() {
        for app in apps {
            let used = usage.get(&app.id).copied().unwrap_or(0) as i64;
            scored.push((used * 10, app));
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    } else {
        for app in apps {
            if let Some(s) = score_app(q, app) {
                let used = usage.get(&app.id).copied().unwrap_or(0) as i64;
                scored.push((s + used * 5, app));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    }
    scored.truncate(limit);
    scored.into_iter().map(|(_, app)| app).collect()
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
        let usage = HashMap::new();
        let ranked = rank_apps("fire", &apps, &usage, 10);
        assert_eq!(ranked[0].name, "Firefox");

        let mut usage = HashMap::new();
        usage.insert("Firefox.desktop".to_string(), 3);
        usage.insert("Firewall.desktop".to_string(), 0);
        let ranked = rank_apps("", &apps, &usage, 2);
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
}
