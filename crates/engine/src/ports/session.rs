use crate::calculator;
use crate::fuzzy;
use crate::ports::model::*;
use crate::ports::usage::UsageStore;
use crate::util::truncate_text;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_APPS: usize = 4_096;
const MAX_INDEXED_FILES: usize = 16_000;
const MAX_QUERY_FILES: usize = 512;
const MAX_KEYWORDS: usize = 16;
const MAX_TITLE_BYTES: usize = 160;
const MAX_SUBTITLE_BYTES: usize = 240;
const MAX_VALUE_BYTES: usize = 8_192;
const MAX_RESULTS_CAP: usize = 12;

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn lower_key(text: &str) -> String {
    text.to_lowercase()
}

fn clean_text(text: &str, max_bytes: usize) -> String {
    truncate_text(text.trim(), max_bytes)
}

fn normalize_apps(mut apps: Vec<AppCandidate>) -> Vec<AppCandidate> {
    if apps.len() > MAX_APPS {
        apps.truncate(MAX_APPS);
    }
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(apps.len());
    for app in apps {
        let id = app.id.trim().to_string();
        let name = clean_text(&app.name, MAX_TITLE_BYTES);
        if id.is_empty() || name.is_empty() || id.len() > MAX_VALUE_BYTES {
            continue;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        let launch_target = if app.launch_target.trim().is_empty() {
            id.clone()
        } else {
            app.launch_target.trim().to_string()
        };
        if launch_target.len() > MAX_VALUE_BYTES {
            continue;
        }
        let icon_ref = if app.icon_ref.trim().is_empty() {
            launch_target.clone()
        } else {
            clean_text(&app.icon_ref, 4_096)
        };
        let keywords = app
            .keywords
            .into_iter()
            .map(|keyword| clean_text(&keyword, 160))
            .filter(|keyword| !keyword.is_empty())
            .take(MAX_KEYWORDS)
            .collect();
        normalized.push(AppCandidate {
            id,
            name,
            subtitle: clean_text(&app.subtitle, MAX_SUBTITLE_BYTES),
            keywords,
            icon_ref,
            launch_target,
        });
    }
    normalized
}

fn normalize_files(files: Vec<FileCandidate>, limit: usize) -> Vec<FileCandidate> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(files.len().min(limit));
    for file in files {
        if normalized.len() >= limit {
            break;
        }
        let path = file.path.trim().to_string();
        if path.is_empty() || path.len() > MAX_VALUE_BYTES || !seen.insert(path.clone()) {
            continue;
        }
        normalized.push(FileCandidate {
            path,
            subtitle: clean_text(&file.subtitle, MAX_SUBTITLE_BYTES),
        });
    }
    normalized
}

fn app_identifier(app: &AppCandidate) -> &str {
    if app.launch_target.trim().is_empty() {
        &app.id
    } else {
        &app.launch_target
    }
}

fn hint(id: &str, title: &str, subtitle: &str) -> LaunchResult {
    LaunchResult {
        id: format!("hint:{id}"),
        kind: KIND_HINT.to_string(),
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        action: ACTION_NONE.to_string(),
        value: String::new(),
        icon_ref: String::new(),
        score: 0,
        actionable: false,
    }
}

fn file_title(path: &str) -> String {
    // Handle both POSIX and Windows separators regardless of host OS so native
    // bridge tests can exercise Windows paths on any CI runner.
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn file_subtitle(file: &FileCandidate) -> String {
    if !file.subtitle.trim().is_empty() {
        return clean_text(&file.subtitle, MAX_SUBTITLE_BYTES);
    }
    let trimmed = file.path.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(index) if index > 0 => {
            let parent = trimmed[..index].replace('\\', "/");
            clean_text(&format!("File · {parent}"), MAX_SUBTITLE_BYTES)
        }
        _ => "File".to_string(),
    }
}

/// Stateful, UI-agnostic launcher session. One instance is owned by each
/// native palette behind the C ABI.
pub struct LauncherSession {
    apps: Vec<AppCandidate>,
    indexed_files: Vec<FileCandidate>,
    usage: UsageStore,
}

impl LauncherSession {
    pub fn new(usage_path: Option<PathBuf>) -> Self {
        let (usage, _diagnostic) = UsageStore::load(usage_path);
        Self {
            apps: Vec::new(),
            indexed_files: Vec::new(),
            usage,
        }
    }

    pub fn app_count(&self) -> usize {
        self.apps.len()
    }

    pub fn indexed_file_count(&self) -> usize {
        self.indexed_files.len()
    }

    pub fn set_catalog_json(&mut self, json: &str) -> Result<(), String> {
        let request: CatalogRequest =
            serde_json::from_str(json).map_err(|_| "Invalid app catalog JSON".to_string())?;
        self.set_catalog(request.apps);
        Ok(())
    }

    pub fn set_catalog(&mut self, apps: Vec<AppCandidate>) {
        self.apps = normalize_apps(apps);
    }

    pub fn catalog(&self) -> &[AppCandidate] {
        &self.apps
    }

    pub fn set_files_json(&mut self, json: &str) -> Result<(), String> {
        let request: FileIndexRequest =
            serde_json::from_str(json).map_err(|_| "Invalid file index JSON".to_string())?;
        self.indexed_files = normalize_files(request.files, MAX_INDEXED_FILES);
        Ok(())
    }

    pub fn indexed_files(&self) -> &[FileCandidate] {
        &self.indexed_files
    }

    /// Record a successful native launch/open. Only the hashed key is stored.
    pub fn record_use(&mut self, kind: &str, identifier: &str, now: u64) -> Result<(), String> {
        let kind = kind.trim();
        if kind != KIND_APP && kind != KIND_FILE {
            return Err("Unsupported usage kind".to_string());
        }
        let now = if now == 0 { now_epoch_secs() } else { now };
        self.usage.record(kind, identifier, now)
    }

    pub fn search_json(&self, json: &str) -> String {
        match serde_json::from_str::<SearchRequest>(json) {
            Ok(request) => match serde_json::to_string(&self.search(request)) {
                Ok(text) => text,
                Err(_) => serde_json::to_string(&SearchResponse::error(
                    "Search response could not be serialized",
                ))
                .unwrap_or_else(|_| r#"{"mode":"error","query":"","results":[],"fileQuery":null,"filesReady":true,"error":"Search failed"}"#.to_string()),
            },
            Err(_) => serde_json::to_string(&SearchResponse::error("Invalid search request JSON"))
                .unwrap_or_else(|_| r#"{"mode":"error","query":"","results":[],"fileQuery":null,"filesReady":true,"error":"Invalid search request JSON"}"#.to_string()),
        }
    }

    /// Route one query and produce up to `max_results` rows. Query routing,
    /// calculator evaluation, ranking, frecency and hint text all happen here.
    pub fn search(&self, request: SearchRequest) -> SearchResponse {
        let now = if request.now == 0 {
            now_epoch_secs()
        } else {
            request.now
        };
        let limit = request.max_results.clamp(1, MAX_RESULTS_CAP);
        let query = request.query.trim();
        if query.len() > 32_768 {
            return hint_response(
                MODE_HINT,
                "",
                hint("query-too-long", "Query is too long", "Shorten the search."),
            );
        }
        let files: Vec<FileCandidate> = if request.use_indexed_files {
            self.indexed_files.clone()
        } else {
            normalize_files(request.files, MAX_QUERY_FILES)
        };
        let files_ready = request.files_ready;

        if query.is_empty() {
            let mut results = self.rank_apps_empty(now, limit);
            if results.is_empty() {
                results.push(hint(
                    "indexing-apps",
                    "Building app index…",
                    "Keyriven is discovering installed applications in the background.",
                ));
            }
            return SearchResponse {
                mode: MODE_LAUNCHER.to_string(),
                query: String::new(),
                results,
                file_query: None,
                files_ready: true,
                error: None,
            };
        }

        if let Some(expression) = query.strip_prefix('=') {
            return self.search_calculator(query, expression);
        }

        if query.starts_with('>') {
            return hint_response(
                MODE_HINT,
                query,
                hint(
                    "shell-disabled",
                    "Shell commands are disabled",
                    "Keyriven never runs shell commands on macOS or Windows.",
                ),
            );
        }
        if query.starts_with('@') {
            return hint_response(
                MODE_HINT,
                query,
                hint(
                    "mcp-unwired",
                    "Tools are not wired to this build",
                    "MCP tool calls stay in the shared Rust core for future integration.",
                ),
            );
        }
        if query.starts_with('?') {
            let Some(question) = crate::ports::ai::extract_question(query) else {
                return hint_response(
                    MODE_HINT,
                    query,
                    hint(
                        "ai-question",
                        "Type a question after '?'",
                        "Press Enter to ask your configured provider. Nothing is sent while typing.",
                    ),
                );
            };
            return SearchResponse {
                mode: MODE_AI.to_string(),
                query: query.to_string(),
                results: vec![LaunchResult {
                    id: "ai:submit".to_string(),
                    kind: KIND_AI.to_string(),
                    title: "Ask AI".to_string(),
                    subtitle: "Sent only when you press Enter, to your configured provider"
                        .to_string(),
                    action: ACTION_ASK_AI.to_string(),
                    value: question.to_string(),
                    icon_ref: "symbol:questionmark".to_string(),
                    score: 0,
                    actionable: true,
                }],
                file_query: None,
                files_ready: true,
                error: None,
            };
        }

        if let Some(rest) = query.strip_prefix('/') {
            let file_query = rest.trim();
            if file_query.is_empty() {
                return hint_response(
                    MODE_FILE_ONLY,
                    query,
                    hint(
                        "file-type",
                        "Type a file name after /",
                        "Searches files only, using Spotlight on macOS or the local index on Windows.",
                    ),
                );
            }
            let mut results = if files_ready {
                self.rank_files(file_query, &files, now, limit)
            } else {
                Vec::new()
            };
            if results.is_empty() {
                results.push(if files_ready {
                    hint(
                        "no-files",
                        "No files found",
                        "Try fewer words or check that file search is available.",
                    )
                } else {
                    hint(
                        "searching-files",
                        "Searching files…",
                        "Waiting for native file results.",
                    )
                });
            }
            return SearchResponse {
                mode: MODE_FILE_ONLY.to_string(),
                query: query.to_string(),
                results,
                file_query: Some(file_query.to_string()),
                files_ready,
                error: None,
            };
        }

        let mut results = self.rank_apps(query, now, limit);
        if files_ready {
            // Rank files even when apps already fill the page: a strong file
            // match may legitimately outrank the weakest app result.
            let file_results = self.rank_files(query, &files, now, limit);
            results.extend(file_results);
            results.sort_by(compare_results);
            results.truncate(limit);
        }
        if results.is_empty() {
            results.push(if files_ready {
                hint(
                    "no-results",
                    "No results",
                    "Try an app name, a file name, or = 2+2.",
                )
            } else {
                hint(
                    "searching",
                    "Searching apps and files…",
                    "Apps appear immediately; files are still loading.",
                )
            });
        }
        SearchResponse {
            mode: MODE_LAUNCHER.to_string(),
            query: query.to_string(),
            results,
            file_query: Some(query.to_string()),
            files_ready,
            error: None,
        }
    }

    fn search_calculator(&self, query: &str, expression: &str) -> SearchResponse {
        let results = match calculator::evaluate(expression) {
            Ok(value) => {
                let value = truncate_text(&value, MAX_TITLE_BYTES);
                vec![LaunchResult {
                    id: format!("calc:{value}"),
                    kind: KIND_CALCULATOR.to_string(),
                    title: value.clone(),
                    subtitle: "Calculator".to_string(),
                    action: ACTION_COPY.to_string(),
                    value,
                    icon_ref: "calculator".to_string(),
                    score: 0,
                    actionable: true,
                }]
            }
            Err(_) => vec![hint(
                "calc-hint",
                "Finish the calculation",
                "Examples: = 2+2, = sqrt(16), = 2^10.",
            )],
        };
        SearchResponse {
            mode: MODE_CALCULATOR.to_string(),
            query: query.to_string(),
            results,
            file_query: None,
            files_ready: true,
            error: None,
        }
    }

    fn app_score(query: &str, app: &AppCandidate) -> Option<i64> {
        let mut best: Option<i64> = None;
        let mut consider = |text: &str, bonus: i64| {
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            if let Some(score) = fuzzy::score_terms(query, text) {
                let score = score + bonus;
                if best.is_none_or(|current| score > current) {
                    best = Some(score);
                }
            }
        };
        consider(&app.name, 60);
        consider(&app.subtitle, 15);
        for keyword in &app.keywords {
            consider(keyword, 25);
        }
        best
    }

    fn app_result(&self, app: &AppCandidate, score: i64) -> LaunchResult {
        LaunchResult {
            id: format!("app:{}", app.id),
            kind: KIND_APP.to_string(),
            title: clean_text(&app.name, MAX_TITLE_BYTES),
            subtitle: if app.subtitle.is_empty() {
                "Application".to_string()
            } else {
                clean_text(&app.subtitle, MAX_SUBTITLE_BYTES)
            },
            action: ACTION_LAUNCH_APP.to_string(),
            value: app_identifier(app).to_string(),
            icon_ref: app.icon_ref.clone(),
            score,
            actionable: true,
        }
    }

    fn rank_apps_empty(&self, now: u64, limit: usize) -> Vec<LaunchResult> {
        let mut scored: Vec<(i64, &AppCandidate)> = self
            .apps
            .iter()
            .map(|app| (self.usage.boost(KIND_APP, app_identifier(app), now), app))
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| lower_key(&a.1.name).cmp(&lower_key(&b.1.name)))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        // Keep the built-in Monitor command visible exactly once as the second
        // actionable row on an empty launcher. Typed queries use normal ranking
        // without pinning.
        if let Some(index) = scored
            .iter()
            .position(|(_, app)| app.id == crate::ports::model::MONITOR_COMMAND_ID)
        {
            let monitor = scored.remove(index);
            let insert_at = usize::min(1, scored.len());
            scored.insert(insert_at, monitor);
        }
        scored.truncate(limit);
        scored
            .into_iter()
            .map(|(score, app)| self.app_result(app, score))
            .collect()
    }

    fn rank_apps(&self, query: &str, now: u64, limit: usize) -> Vec<LaunchResult> {
        let mut scored: Vec<(i64, &AppCandidate)> = Vec::new();
        for app in &self.apps {
            let Some(base) = Self::app_score(query, app) else {
                continue;
            };
            let score = base + self.usage.boost(KIND_APP, app_identifier(app), now);
            scored.push((score, app));
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| lower_key(&a.1.name).cmp(&lower_key(&b.1.name)))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        scored.truncate(limit);
        scored
            .into_iter()
            .map(|(score, app)| self.app_result(app, score))
            .collect()
    }

    fn file_score(&self, query: &str, file: &FileCandidate, now: u64) -> Option<i64> {
        let title = file_title(&file.path);
        let name_score = fuzzy::score_terms(query, &title);
        let normalized_path = file.path.replace('\\', "/");
        let path_score = fuzzy::score_terms(query, &normalized_path);
        let base = match (name_score, path_score) {
            (Some(score), _) => score + 60,
            (None, Some(score)) => score + 10,
            (None, None) => return None,
        };
        let slashes = normalized_path.bytes().filter(|byte| *byte == b'/').count();
        let depth_penalty = (slashes.saturating_sub(2).min(16) as i64) * 2;
        let boost = self.usage.boost(KIND_FILE, &file.path, now);
        Some(base + boost - depth_penalty)
    }

    fn rank_files(
        &self,
        query: &str,
        files: &[FileCandidate],
        now: u64,
        limit: usize,
    ) -> Vec<LaunchResult> {
        let mut scored: Vec<(i64, LaunchResult)> = Vec::new();
        for file in files {
            let Some(score) = self.file_score(query, file, now) else {
                continue;
            };
            let title = clean_text(&file_title(&file.path), MAX_TITLE_BYTES);
            let result = LaunchResult {
                id: format!("file:{}", file.path),
                kind: KIND_FILE.to_string(),
                title,
                subtitle: file_subtitle(file),
                action: ACTION_OPEN_FILE.to_string(),
                value: file.path.clone(),
                icon_ref: file.path.clone(),
                score,
                actionable: true,
            };
            scored.push((score, result));
        }
        scored.sort_by(|a, b| compare_results(&a.1, &b.1));
        scored.truncate(limit);
        scored.into_iter().map(|(_, result)| result).collect()
    }
}

fn compare_results(a: &LaunchResult, b: &LaunchResult) -> std::cmp::Ordering {
    b.score
        .cmp(&a.score)
        .then_with(|| lower_key(&a.title).cmp(&lower_key(&b.title)))
        .then_with(|| a.id.cmp(&b.id))
}

fn hint_response(mode: &str, query: &str, result: LaunchResult) -> SearchResponse {
    SearchResponse {
        mode: mode.to_string(),
        query: query.to_string(),
        results: vec![result],
        file_query: None,
        files_ready: true,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn app(id: &str, name: &str, keywords: &[&str]) -> AppCandidate {
        AppCandidate {
            id: id.to_string(),
            name: name.to_string(),
            subtitle: "Application".to_string(),
            keywords: keywords.iter().map(|value| (*value).to_string()).collect(),
            icon_ref: format!("/Applications/{name}.app"),
            launch_target: format!("/Applications/{name}.app"),
        }
    }

    fn session_with_apps() -> LauncherSession {
        let mut session = LauncherSession::new(None);
        session.set_catalog(vec![
            app("com.apple.Safari", "Safari", &["browser", "web"]),
            app("com.apple.Notes", "Notes", &["memo", "writing"]),
            app("com.apple.calculator", "Calculator", &["math", "calc"]),
        ]);
        session
    }

    fn request(query: &str, files: Vec<FileCandidate>, files_ready: bool) -> SearchRequest {
        SearchRequest {
            query: query.to_string(),
            files,
            files_ready,
            use_indexed_files: false,
            max_results: 6,
            now: 1_760_000_000,
        }
    }

    #[test]
    fn calculator_routes_to_shared_engine_contract() {
        let session = session_with_apps();
        let response = session.search(request("= 2+2", vec![], true));
        assert_eq!(response.mode, MODE_CALCULATOR);
        assert_eq!(response.results.len(), 1);
        let result = &response.results[0];
        assert_eq!(result.kind, KIND_CALCULATOR);
        assert_eq!(result.title, "4");
        assert_eq!(result.action, ACTION_COPY);
        assert_eq!(result.value, "4");
        assert!(result.actionable);
        assert!(response.file_query.is_none());

        let incomplete = session.search(request("= 2+", vec![], true));
        assert_eq!(incomplete.mode, MODE_CALCULATOR);
        assert_eq!(incomplete.results.len(), 1);
        assert!(!incomplete.results[0].actionable);
        assert_eq!(incomplete.results[0].action, ACTION_NONE);
    }

    #[test]
    fn unsupported_prefixes_render_hints_and_never_route_files() {
        let session = session_with_apps();
        for query in ["> rm -rf /", "@tool {}"] {
            let response = session.search(request(query, vec![], true));
            assert_eq!(response.mode, MODE_HINT, "{query}");
            assert!(response.file_query.is_none(), "{query}");
            assert_eq!(response.results.len(), 1);
            let result = &response.results[0];
            assert_eq!(result.kind, KIND_HINT);
            assert_eq!(result.action, ACTION_NONE);
            assert!(!result.actionable);
            assert!(result.value.is_empty());
        }
    }

    #[test]
    fn ai_queries_expose_explicit_submit_row_and_bare_marker_is_a_hint() {
        let session = session_with_apps();
        let submit = session.search(request("? what is 2+2", vec![], true));
        assert_eq!(submit.mode, MODE_AI);
        assert!(submit.file_query.is_none());
        let result = &submit.results[0];
        assert_eq!(result.id, "ai:submit");
        assert_eq!(result.kind, KIND_AI);
        assert_eq!(result.title, "Ask AI");
        assert_eq!(result.action, ACTION_ASK_AI);
        assert_eq!(result.value, "what is 2+2");
        assert!(result.actionable);

        for query in ["?", "?   "] {
            let hint = session.search(request(query, vec![], true));
            assert_eq!(hint.mode, MODE_HINT, "{query}");
            assert!(hint.file_query.is_none(), "{query}");
            assert_eq!(hint.results.len(), 1);
            assert_eq!(hint.results[0].kind, KIND_HINT);
            assert!(!hint.results[0].actionable);
        }
    }

    #[test]
    fn empty_query_orders_frecent_apps_first_and_records_hashed_use() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-core-session-frecency-{}-{}",
            std::process::id(),
            now_epoch_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let usage_path = dir.join("usage.json");
        let mut session = LauncherSession::new(Some(usage_path.clone()));
        session.set_catalog(vec![
            app("a", "Alpha", &[]),
            app("z", "Zeta", &[]),
            app("m", "Middle", &[]),
        ]);
        let before = session.search(request("", vec![], true));
        assert_eq!(before.results[0].title, "Alpha");
        session
            .record_use(KIND_APP, "/Applications/Zeta.app", 1_760_000_000)
            .unwrap();
        let after = session.search(request("", vec![], true));
        assert_eq!(after.results[0].title, "Zeta");
        assert!(after.results[0].score > 0);
        let raw = std::fs::read_to_string(&usage_path).unwrap();
        assert!(!raw.contains("Zeta"));
        assert!(raw.contains(&UsageStore::key(KIND_APP, "/Applications/Zeta.app")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn app_ranking_is_deterministic_and_prefers_prefix_matches() {
        let session = session_with_apps();
        let response = session.search(request("cal", vec![], true));
        assert_eq!(response.results[0].title, "Calculator");
        let note = session.search(request("memo", vec![], true));
        assert_eq!(note.results[0].title, "Notes");
        let again = session.search(request("cal", vec![], true));
        let first = session.search(request("cal", vec![], true));
        assert_eq!(first.results, again.results);

        let mut tied = LauncherSession::new(None);
        tied.set_catalog(vec![app("b", "Report", &[]), app("a", "Report", &[])]);
        let result = tied.search(request("report", vec![], true));
        assert_eq!(result.results[0].id, "app:a");
        assert_eq!(result.results[1].id, "app:b");
    }

    #[test]
    fn files_are_pending_then_merged_and_ranked() {
        let session = session_with_apps();
        let pending = session.search(request("report", vec![], false));
        assert_eq!(pending.mode, MODE_LAUNCHER);
        assert_eq!(pending.file_query.as_deref(), Some("report"));
        assert!(!pending.files_ready);
        assert_eq!(pending.results.len(), 1);
        assert_eq!(pending.results[0].kind, KIND_HINT);

        let files = vec![
            FileCandidate {
                path: "/Users/demo/Documents/report-final.pdf".to_string(),
                subtitle: "File · Documents".to_string(),
            },
            FileCandidate {
                path: "/Users/demo/Documents/unrelated.txt".to_string(),
                subtitle: "File · Documents".to_string(),
            },
        ];
        let ready = session.search(request("report", files.clone(), true));
        assert!(ready.files_ready);
        assert_eq!(ready.results[0].kind, KIND_FILE);
        assert_eq!(ready.results[0].title, "report-final.pdf");
        assert_eq!(ready.results[0].action, ACTION_OPEN_FILE);
        assert_eq!(
            ready.results[0].value,
            "/Users/demo/Documents/report-final.pdf"
        );
        assert!(ready
            .results
            .iter()
            .all(|result| result.title != "unrelated.txt"));

        let no_match = session.search(request("zzzz", files, true));
        assert_eq!(no_match.results.len(), 1);
        assert_eq!(no_match.results[0].kind, KIND_HINT);
        assert_eq!(no_match.results[0].action, ACTION_NONE);
    }

    #[test]
    fn slash_prefix_searches_files_only_and_shows_pending_hint() {
        let session = session_with_apps();
        let hint_only = session.search(request("/   ", vec![], true));
        assert_eq!(hint_only.mode, MODE_FILE_ONLY);
        assert!(hint_only.file_query.is_none());
        assert!(!hint_only.results[0].actionable);

        let pending = session.search(request("/report", vec![], false));
        assert_eq!(pending.mode, MODE_FILE_ONLY);
        assert_eq!(pending.file_query.as_deref(), Some("report"));
        assert_eq!(pending.results[0].kind, KIND_HINT);
        assert!(pending.results[0].title.contains("Searching"));

        let files = vec![FileCandidate {
            path: "/Users/demo/Documents/report.pdf".to_string(),
            subtitle: String::new(),
        }];
        let ready = session.search(request("/report", files, true));
        assert_eq!(ready.results.len(), 1);
        assert_eq!(ready.results[0].kind, KIND_FILE);
        assert!(ready.results.iter().all(|result| result.kind != KIND_APP));
    }

    #[test]
    fn indexed_files_are_ranked_by_core_and_frecency_breaks_ties() {
        let mut session = session_with_apps();
        let files = vec![
            FileCandidate {
                path: "/Users/demo/a/notes.txt".to_string(),
                subtitle: "File · a".to_string(),
            },
            FileCandidate {
                path: "/Users/demo/b/notes.txt".to_string(),
                subtitle: "File · b".to_string(),
            },
        ];
        session
            .set_files_json(&serde_json::to_string(&serde_json::json!({ "files": files })).unwrap())
            .unwrap();
        let mut indexed_request = request("notes.txt", vec![], true);
        indexed_request.use_indexed_files = true;
        let before = session.search(indexed_request.clone());
        assert_eq!(before.results[0].value, "/Users/demo/a/notes.txt");
        assert_eq!(before.results[1].value, "/Users/demo/b/notes.txt");

        session
            .record_use(KIND_FILE, "/Users/demo/b/notes.txt", 1_760_000_000)
            .unwrap();
        let after = session.search(indexed_request);
        assert_eq!(after.results[0].value, "/Users/demo/b/notes.txt");
        assert!(after.results[0].score > after.results[1].score);
    }

    #[test]
    fn monitor_command_keeps_prefixed_result_id_and_pins_second_on_empty_query() {
        let monitor_id = crate::ports::model::MONITOR_COMMAND_ID;
        let mut session = LauncherSession::new(None);
        session.set_catalog(vec![
            app("com.apple.Safari", "Safari", &["browser"]),
            AppCandidate {
                id: monitor_id.to_string(),
                name: "Keyriven Monitor".to_string(),
                subtitle: "Command · Remote host dashboard".to_string(),
                keywords: vec!["monitor".to_string()],
                icon_ref: "symbol:waveform.path.ecg".to_string(),
                launch_target: String::new(),
            },
            app("com.apple.Notes", "Notes", &["memo"]),
        ]);

        let empty = session.search(request("", vec![], true));
        assert_eq!(empty.results.len(), 3);
        assert_eq!(empty.results[1].id, format!("app:{monitor_id}"));
        assert_eq!(empty.results[1].title, "Keyriven Monitor");
        assert_eq!(empty.results[1].kind, KIND_APP);
        assert_eq!(empty.results[1].action, ACTION_LAUNCH_APP);
        assert_eq!(empty.results[1].value, monitor_id);
        assert_eq!(
            empty
                .results
                .iter()
                .filter(|result| result.id == format!("app:{monitor_id}"))
                .count(),
            1
        );
        assert_ne!(empty.results[0].id, format!("app:{monitor_id}"));

        // A typed query uses normal ranking (no second-row pinning), and the
        // result still carries its app-prefixed id with the command id as value.
        let key = session.search(request("key", vec![], true));
        assert_eq!(key.results.len(), 1);
        assert_eq!(key.results[0].id, format!("app:{monitor_id}"));
        assert_eq!(key.results[0].value, monitor_id);
        assert_eq!(key.results[0].action, ACTION_LAUNCH_APP);

        // Recording usage with result.value matches the app_identifier used by
        // empty-query boosting, while pinning still keeps Monitor second.
        session
            .record_use(KIND_APP, &key.results[0].value, 1_760_000_000)
            .unwrap();
        let after_use = session.search(request("", vec![], true));
        assert_eq!(after_use.results[1].id, format!("app:{monitor_id}"));
        let monitor_result = &after_use.results[1];
        assert!(monitor_result.score > 0);
        assert_eq!(
            after_use
                .results
                .iter()
                .filter(|result| result.id == format!("app:{monitor_id}"))
                .count(),
            1
        );
    }

    #[test]
    fn malformed_json_is_reported_without_panicking() {
        let mut session = session_with_apps();
        assert!(session.set_catalog_json("{oops").is_err());
        assert!(session.set_files_json("{oops").is_err());
        // A failed catalog update keeps the previous catalog intact.
        assert_eq!(session.app_count(), 3);
        let response: Value = serde_json::from_str(&session.search_json("{nope")).unwrap();
        assert_eq!(response["mode"], MODE_ERROR);
        assert!(response["error"].is_string());
        assert!(session.record_use("other", "x", 1).is_err());

        let oversized = "x".repeat(40_000);
        let limited = session.search(request(&oversized, vec![], true));
        assert_eq!(limited.mode, MODE_HINT);
        assert_eq!(limited.results.len(), 1);
        assert!(!limited.results[0].actionable);
    }
}
