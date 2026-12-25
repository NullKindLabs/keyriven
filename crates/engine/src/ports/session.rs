use crate::calculator;
use crate::fuzzy;
use crate::ports::actions::{context_actions, ContextAction};
use crate::ports::clipboard::{clipboard_path_for, ClipboardStore, RecordOutcome};
use crate::ports::model::*;
use crate::ports::personal::{
    expand_snippet, load_personalization, normalize_alias, save_personalization, snippet_preview,
    utc_date_from_epoch, validate_personalization, Personalization, Quicklink, Snippet,
};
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
        pinned: None,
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

const COMMAND_ALIAS_SCORE: i64 = 300;
const COMMAND_TEXT_BONUS: i64 = 25;

struct BuiltinCommand {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    prefix: &'static str,
    alias: &'static str,
}

const BUILTIN_COMMANDS: &[BuiltinCommand] = &[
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

const PRIORITY_EXACT_USER_ALIAS: u8 = 0;
const PRIORITY_COMMAND_ALIAS: u8 = 1;
const PRIORITY_NORMAL: u8 = 2;

struct RankedResult {
    priority: u8,
    result: LaunchResult,
}

impl RankedResult {
    fn normal(result: LaunchResult) -> Self {
        Self {
            priority: PRIORITY_NORMAL,
            result,
        }
    }
}

/// Stateful, UI-agnostic launcher session. One instance is owned by each
/// native palette behind the C ABI.
pub struct LauncherSession {
    apps: Vec<AppCandidate>,
    indexed_files: Vec<FileCandidate>,
    usage: UsageStore,
    usage_path: Option<PathBuf>,
    personal: Personalization,
    clipboard: ClipboardStore,
    clipboard_startup_error: Option<String>,
    wm: crate::windows::WindowManagerSession,
}

impl LauncherSession {
    pub fn new(usage_path: Option<PathBuf>) -> Self {
        Self::new_at(usage_path, now_epoch_secs())
    }

    /// Construct a session with an explicit clock so startup retention
    /// pruning is deterministic in tests and matches history-access time.
    pub fn new_at(usage_path: Option<PathBuf>, now: u64) -> Self {
        let now = if now == 0 { now_epoch_secs() } else { now };
        let (usage, _diagnostic) = UsageStore::load(usage_path.clone());
        let (personal, _personal_diagnostic) = load_personalization(usage_path.as_deref());
        let clipboard_path = usage_path.as_deref().map(clipboard_path_for);
        let (mut clipboard, _clipboard_diagnostic) = ClipboardStore::load(clipboard_path);
        // Startup always prunes persisted expired entries, even when capture
        // is paused or disabled, so stale text cannot linger on disk.
        let clipboard_startup_error = clipboard
            .prune(now, personal.clipboard_retention_days)
            .err();
        let wm = crate::windows::WindowManagerSession::from_usage_path(usage_path.as_deref());
        Self {
            apps: Vec::new(),
            indexed_files: Vec::new(),
            usage,
            usage_path,
            personal,
            clipboard,
            clipboard_startup_error,
            wm,
        }
    }

    pub fn wm(&self) -> &crate::windows::WindowManagerSession {
        &self.wm
    }

    pub fn wm_mut(&mut self) -> &mut crate::windows::WindowManagerSession {
        &mut self.wm
    }

    pub fn clipboard_startup_error(&self) -> Option<&str> {
        self.clipboard_startup_error.as_deref()
    }

    fn prune_clipboard_history(&mut self, now: u64) -> Result<usize, String> {
        let retention = self.personal.clipboard_retention_days;
        let result = self.clipboard.prune(now, retention);
        match &result {
            Ok(_) => self.clipboard_startup_error = None,
            Err(err) => self.clipboard_startup_error = Some(err.clone()),
        }
        result
    }

    pub fn personalization(&self) -> &Personalization {
        &self.personal
    }

    pub fn set_personalization(
        &mut self,
        data: Personalization,
    ) -> Result<Personalization, String> {
        self.set_personalization_at(data, now_epoch_secs())
    }

    /// Persist personalization with an explicit clock. Retention changes
    /// prune the clipboard using the stricter of old and new windows before
    /// saving preferences, so expired text cannot resurface after an extend.
    pub fn set_personalization_at(
        &mut self,
        data: Personalization,
        now: u64,
    ) -> Result<Personalization, String> {
        let validated = validate_personalization(data)?;
        let now = if now == 0 { now_epoch_secs() } else { now };
        let stricter_days = self
            .personal
            .clipboard_retention_days
            .min(validated.clipboard_retention_days);
        let prune_result = self.clipboard.prune(now, stricter_days);
        match &prune_result {
            Ok(_) => self.clipboard_startup_error = None,
            Err(err) => self.clipboard_startup_error = Some(err.clone()),
        }
        prune_result?;
        save_personalization(self.usage_path.as_deref(), &validated)?;
        self.personal = validated.clone();
        Ok(validated)
    }

    pub fn toggle_favorite(
        &mut self,
        kind: &str,
        key: &str,
    ) -> Result<(bool, Personalization), String> {
        let mut updated = self.personal.clone();
        let favorited = updated.toggle_favorite(kind, key)?;
        save_personalization(self.usage_path.as_deref(), &updated)?;
        self.personal = updated.clone();
        Ok((favorited, updated))
    }

    pub fn clipboard(&self) -> &ClipboardStore {
        &self.clipboard
    }

    #[allow(clippy::too_many_arguments)]
    pub fn clipboard_record(
        &mut self,
        text: &str,
        source: &str,
        sensitive: bool,
        now: u64,
    ) -> RecordOutcome {
        self.clipboard.record(
            text,
            source,
            sensitive,
            self.personal.clipboard_enabled,
            self.personal.clipboard_paused,
            &self.personal.clipboard_exclusions,
            now,
            self.personal.clipboard_retention_days,
        )
    }

    pub fn clipboard_pin(&mut self, id: &str, pinned: bool, now: u64) -> Result<(), String> {
        self.clipboard
            .set_pinned(id, pinned, now, self.personal.clipboard_retention_days)
    }

    pub fn clipboard_delete(&mut self, id: &str) -> Result<bool, String> {
        self.clipboard.delete(id)
    }

    pub fn clipboard_clear(&mut self) -> Result<usize, String> {
        self.clipboard.clear()
    }

    pub fn clipboard_list_json(&mut self, query: &str, now: u64) -> String {
        let now = if now == 0 { now_epoch_secs() } else { now };
        if let Err(err) = self.prune_clipboard_history(now) {
            return serde_json::json!({"ok": false, "error": err}).to_string();
        }
        let entries =
            self.clipboard
                .visible_entries(query, now, self.personal.clipboard_retention_days);
        let entries_json: Vec<serde_json::Value> = entries
            .into_iter()
            .map(|entry| {
                serde_json::json!({
                    "id": entry.id,
                    "text": entry.text,
                    "pinned": entry.pinned,
                    "createdAt": entry.created_at,
                    "source": entry.source,
                })
            })
            .collect();
        serde_json::json!({
            "ok": true,
            "enabled": self.personal.clipboard_enabled,
            "paused": self.personal.clipboard_paused,
            "entries": entries_json,
            "totalBytes": self.clipboard.total_bytes(),
            "maxEntries": crate::ports::clipboard::MAX_CLIPBOARD_ENTRIES,
            "maxItemBytes": crate::ports::clipboard::MAX_CLIPBOARD_ITEM_BYTES,
            "maxTotalBytes": crate::ports::clipboard::MAX_CLIPBOARD_TOTAL_BYTES,
            "retentionDays": self.personal.clipboard_retention_days,
        })
        .to_string()
    }

    pub fn context_actions_json(&self, request_json: &str) -> String {
        let parsed: serde_json::Value = match serde_json::from_str(request_json) {
            Ok(value) => value,
            Err(_) => {
                return serde_json::json!({"ok": false, "error": "Invalid context action request"})
                    .to_string()
            }
        };
        let kind = parsed.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let action = parsed.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let favorite = parsed
            .get("favorite")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let pinned = parsed
            .get("pinned")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let actions: Vec<ContextAction> = context_actions(kind, action, favorite, pinned);
        serde_json::json!({"ok": true, "actions": actions}).to_string()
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
        if kind != KIND_APP && kind != KIND_FILE && kind != KIND_COMMAND {
            return Err("Unsupported usage kind".to_string());
        }
        let now = if now == 0 { now_epoch_secs() } else { now };
        self.usage.record(kind, identifier, now)
    }

    pub fn search_json(&mut self, json: &str) -> String {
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
    pub fn search(&mut self, request: SearchRequest) -> SearchResponse {
        let now = if request.now == 0 {
            now_epoch_secs()
        } else {
            request.now
        };
        let date = normalize_date(&request.date, now);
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
            let mut results = self.rank_apps_empty(now, &date, limit);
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
                    pinned: None,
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

        if let Some(rest) = query.strip_prefix('!') {
            return self.search_snippets(query, rest, &date, limit);
        }

        if let Some(rest) = query.strip_prefix('~') {
            return self.search_clipboard(query, rest, now, limit);
        }

        if let Some(rest) = query.strip_prefix(':') {
            return self.search_windows_mode(query, rest, limit);
        }

        let mut ranked: Vec<RankedResult> = self
            .rank_apps(query, now, limit)
            .into_iter()
            .map(RankedResult::normal)
            .collect();
        ranked.extend(self.rank_quicklinks(query, limit));
        ranked.extend(self.rank_commands(query, now, limit));
        if self.wm.settings().enabled {
            for item in self.wm.search(query, limit) {
                ranked.push(RankedResult::normal(
                    self.window_result(&item.window, item.score),
                ));
            }
        }
        if files_ready {
            // Rank files even when apps already fill the page: a strong file
            // match may legitimately outrank the weakest app result.
            let file_results = self.rank_files(query, &files, now, limit);
            ranked.extend(file_results.into_iter().map(RankedResult::normal));
        }
        ranked.sort_by(compare_ranked_results);
        ranked.truncate(limit);
        let mut results: Vec<LaunchResult> = ranked.into_iter().map(|row| row.result).collect();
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

    fn search_snippets(&self, query: &str, rest: &str, date: &str, limit: usize) -> SearchResponse {
        let needle = rest.trim().to_ascii_lowercase();
        let mut scored: Vec<(i64, &Snippet)> = Vec::new();
        for snippet in &self.personal.snippets {
            let favorite = self.personal.is_favorite("snippet", &snippet.name);
            let boost = if favorite { 20 } else { 0 };
            if needle.is_empty() {
                scored.push((boost, snippet));
                continue;
            }
            let match_score = if snippet.name == needle {
                300
            } else if snippet.name.starts_with(&needle) {
                240
            } else {
                match fuzzy::score_terms(&needle, &snippet.name) {
                    Some(score) => score + 150,
                    None => continue,
                }
            };
            scored.push((match_score + boost, snippet));
        }
        if scored.is_empty() {
            let hint_row = if self.personal.snippets.is_empty() && needle.is_empty() {
                hint(
                    "no-snippets",
                    "No snippets yet",
                    "Add snippets in Settings as  name | text  (use {date} for today's date).",
                )
            } else {
                hint(
                    "no-snippet-match",
                    "No matching snippet",
                    "Use !name, or add snippets in Settings.",
                )
            };
            return hint_response(MODE_SNIPPET, query, hint_row);
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        scored.truncate(limit);
        let results = scored
            .into_iter()
            .map(|(score, snippet)| self.snippet_result(snippet, date, score))
            .collect();
        SearchResponse {
            mode: MODE_SNIPPET.to_string(),
            query: query.to_string(),
            results,
            file_query: None,
            files_ready: true,
            error: None,
        }
    }

    fn search_clipboard(
        &mut self,
        query: &str,
        rest: &str,
        now: u64,
        limit: usize,
    ) -> SearchResponse {
        // History access persists pruning before filtering, regardless of
        // enabled/paused state, and surfaces write failures in the response.
        let prune_error = self.prune_clipboard_history(now).err();
        if !self.personal.clipboard_enabled {
            let mut response = hint_response(
                MODE_CLIPBOARD,
                query,
                hint(
                    "clipboard-off",
                    "Clipboard history is off",
                    "Enable local text-only clipboard history in Settings.",
                ),
            );
            response.error = prune_error;
            return response;
        }
        let results = self.clipboard.search_results(
            rest.trim(),
            now,
            limit,
            self.personal.clipboard_retention_days,
        );
        if results.is_empty() {
            let mut response = hint_response(
                MODE_CLIPBOARD,
                query,
                hint(
                    "clipboard-empty",
                    "No clipboard history matches",
                    self.clipboard_empty_hint(),
                ),
            );
            response.error = prune_error;
            return response;
        }
        SearchResponse {
            mode: MODE_CLIPBOARD.to_string(),
            query: query.to_string(),
            results,
            file_query: None,
            files_ready: true,
            error: prune_error,
        }
    }

    fn window_result(&self, win: &crate::windows::model::WindowInfo, score: i64) -> LaunchResult {
        let mut parts = Vec::new();
        parts.push("Window".to_string());
        if !win.app_name.trim().is_empty() {
            parts.push(win.app_name.trim().to_string());
        }
        if win.minimized {
            parts.push("minimized".to_string());
        } else if win.maximized {
            parts.push("maximized".to_string());
        }
        LaunchResult {
            id: format!("window:{}", win.id),
            kind: KIND_WINDOW.to_string(),
            title: clean_text(win.display_title(), MAX_TITLE_BYTES),
            subtitle: clean_text(&parts.join(" · "), MAX_SUBTITLE_BYTES),
            action: ACTION_FOCUS_WINDOW.to_string(),
            value: win.id.clone(),
            icon_ref: "symbol:macwindow".to_string(),
            score,
            actionable: true,
            pinned: None,
        }
    }

    fn search_windows_mode(&self, query: &str, rest: &str, limit: usize) -> SearchResponse {
        if !self.wm.settings().enabled {
            return hint_response(
                MODE_WINDOW,
                query,
                hint(
                    "windows-off",
                    "Window management is off",
                    "Enable optional window management in Settings to search and arrange open windows.",
                ),
            );
        }
        let matches = self.wm.search(rest.trim(), limit);
        if matches.is_empty() {
            let row = if rest.trim().is_empty() {
                if let Some(caps) = self.wm.capabilities() {
                    if !caps.is_supported("enumerate") {
                        hint("windows-unavailable", &caps.summary, &caps.setup_guidance)
                    } else {
                        hint(
                            "windows-empty",
                            "No eligible open windows",
                            "Open another application window and try again.",
                        )
                    }
                } else {
                    hint(
                        "windows-empty",
                        "No eligible open windows",
                        "Open another application window and try again.",
                    )
                }
            } else {
                hint(
                    "windows-no-match",
                    "No matching open windows",
                    "Search by window title or application name.",
                )
            };
            return hint_response(MODE_WINDOW, query, row);
        }
        SearchResponse {
            mode: MODE_WINDOW.to_string(),
            query: query.to_string(),
            results: matches
                .into_iter()
                .map(|m| self.window_result(&m.window, m.score))
                .collect(),
            file_query: None,
            files_ready: true,
            error: None,
        }
    }

    fn clipboard_empty_hint(&self) -> &'static str {
        if self.personal.clipboard_paused {
            "Capture is paused; existing entries remain searchable."
        } else {
            "Copy text while Keyriven is running, or capture text explicitly in Settings."
        }
    }

    fn snippet_result(&self, snippet: &Snippet, date: &str, score: i64) -> LaunchResult {
        let rendered = expand_snippet(&snippet.text, date);
        let preview = snippet_preview(&rendered, 180);
        LaunchResult {
            id: format!("snippet:{}", snippet.name),
            kind: KIND_SNIPPET.to_string(),
            title: format!("!{}", snippet.name),
            subtitle: clean_text(&format!("Snippet · {preview}"), MAX_SUBTITLE_BYTES),
            action: ACTION_COPY.to_string(),
            value: rendered,
            icon_ref: "symbol:text.badge".to_string(),
            score,
            actionable: true,
            pinned: None,
        }
    }

    fn is_favorite_app(&self, app: &AppCandidate) -> bool {
        self.personal.is_favorite("app", app_identifier(app))
            || self.personal.is_favorite("app", &app.id)
    }

    fn is_favorite_quicklink(&self, quicklink: &Quicklink) -> bool {
        self.personal.is_favorite("quicklink", &quicklink.url)
            || self.personal.is_favorite("quicklink", &quicklink.label)
    }

    fn quicklink_result(&self, quicklink: &Quicklink, score: i64) -> LaunchResult {
        let subtitle = if quicklink.alias.is_empty() {
            quicklink.url.clone()
        } else {
            format!("{} · alias {}", quicklink.url, quicklink.alias)
        };
        LaunchResult {
            id: format!("quicklink:{}", quicklink.url),
            kind: KIND_QUICKLINK.to_string(),
            title: clean_text(&quicklink.label, MAX_TITLE_BYTES),
            subtitle: clean_text(&subtitle, MAX_SUBTITLE_BYTES),
            action: ACTION_OPEN_URL.to_string(),
            value: quicklink.url.clone(),
            icon_ref: "symbol:link".to_string(),
            score,
            actionable: true,
            pinned: None,
        }
    }

    fn score_quicklink(query: &str, quicklink: &Quicklink) -> Option<i64> {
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
            } else if let Some(score) = fuzzy::score_terms(query, &quicklink.alias) {
                consider(score + 160);
            }
        }
        if let Some(score) = fuzzy::score_terms(query, &quicklink.label) {
            consider(score + 90);
        }
        if let Some(score) = fuzzy::score_terms(query, &quicklink.url) {
            consider(score + 20);
        }
        best
    }

    fn rank_quicklinks(&self, query: &str, limit: usize) -> Vec<RankedResult> {
        let lower = lower_key(query);
        let mut scored: Vec<(u8, i64, &Quicklink)> = Vec::new();
        for quicklink in &self.personal.quicklinks {
            let Some(score) = Self::score_quicklink(query, quicklink) else {
                continue;
            };
            let favorite_boost = if self.is_favorite_quicklink(quicklink) {
                30
            } else {
                0
            };
            // Exact user aliases are an explicit top priority tier, not just a
            // high linear score; apps/commands can never outrank them.
            let priority =
                if !quicklink.alias.is_empty() && normalize_alias(&quicklink.alias) == lower {
                    PRIORITY_EXACT_USER_ALIAS
                } else {
                    PRIORITY_NORMAL
                };
            scored.push((priority, score + favorite_boost, quicklink));
        }
        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| lower_key(&a.2.label).cmp(&lower_key(&b.2.label)))
                .then_with(|| a.2.url.cmp(&b.2.url))
        });
        scored.truncate(limit);
        scored
            .into_iter()
            .map(|(priority, score, quicklink)| RankedResult {
                priority,
                result: self.quicklink_result(quicklink, score),
            })
            .collect()
    }

    fn rank_commands(&self, query: &str, now: u64, limit: usize) -> Vec<RankedResult> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let lower = lower_key(trimmed);
        let exact_app_name = self
            .apps
            .iter()
            .any(|app| lower_key(app.name.trim()) == lower);
        let user_alias_claimed = self
            .personal
            .quicklinks
            .iter()
            .any(|quicklink| !quicklink.alias.is_empty() && quicklink.alias == lower);
        let allow_exact_alias = !exact_app_name && !user_alias_claimed;
        let mut scored: Vec<(u8, i64, &BuiltinCommand)> = Vec::new();
        for command in BUILTIN_COMMANDS {
            // Exact shortcut tokens never override a user quicklink alias or
            // an app with that exact name.
            if lower == command.alias && !allow_exact_alias {
                continue;
            }
            let mut best: Option<i64> = None;
            let mut consider = |score: i64| {
                if best.is_none_or(|current| score > current) {
                    best = Some(score);
                }
            };
            // Exact alias shortcuts only (cb/sn). Prefixes and multi-word
            // queries remain normal app searches; exact user quicklink
            // aliases and exact app names win by suppressing the alias path.
            let alias_matched = allow_exact_alias && lower == command.alias;
            if alias_matched {
                consider(COMMAND_ALIAS_SCORE);
            }
            if let Some(score) = fuzzy::score_terms(trimmed, command.title) {
                consider(score + COMMAND_TEXT_BONUS);
            }
            if let Some(base) = best {
                let boost = self.usage.boost(KIND_COMMAND, command.id, now);
                let priority = if alias_matched {
                    PRIORITY_COMMAND_ALIAS
                } else {
                    PRIORITY_NORMAL
                };
                scored.push((priority, base + boost, command));
            }
        }
        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| lower_key(a.2.title).cmp(&lower_key(b.2.title)))
                .then_with(|| a.2.id.cmp(b.2.id))
        });
        scored.truncate(limit.min(BUILTIN_COMMANDS.len()));
        scored
            .into_iter()
            .map(|(priority, score, command)| RankedResult {
                priority,
                result: self.command_result(command, score),
            })
            .collect()
    }

    fn command_result(&self, command: &BuiltinCommand, score: i64) -> LaunchResult {
        LaunchResult {
            id: command.id.to_string(),
            kind: KIND_COMMAND.to_string(),
            title: command.title.to_string(),
            subtitle: command.subtitle.to_string(),
            action: ACTION_OPEN_COMMAND.to_string(),
            value: command.prefix.to_string(),
            icon_ref: "symbol:command".to_string(),
            score,
            actionable: true,
            pinned: None,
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
                    pinned: None,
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
            pinned: None,
        }
    }

    fn rank_apps_empty(&self, now: u64, date: &str, limit: usize) -> Vec<LaunchResult> {
        let mut scored: Vec<(bool, i64, &AppCandidate)> = self
            .apps
            .iter()
            .map(|app| {
                (
                    self.is_favorite_app(app),
                    self.usage.boost(KIND_APP, app_identifier(app), now),
                    app,
                )
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| lower_key(&a.2.name).cmp(&lower_key(&b.2.name)))
                .then_with(|| a.2.id.cmp(&b.2.id))
        });

        let mut results: Vec<LaunchResult> = Vec::new();
        for (favorite, score, app) in &scored {
            if *favorite {
                results.push(self.app_result(app, *score));
            }
        }
        for quicklink in &self.personal.quicklinks {
            if self.is_favorite_quicklink(quicklink) {
                results.push(self.quicklink_result(quicklink, 0));
            }
        }
        for snippet in &self.personal.snippets {
            if self.personal.is_favorite("snippet", &snippet.name) {
                results.push(self.snippet_result(snippet, date, 0));
            }
        }
        for (favorite, score, app) in &scored {
            if !*favorite {
                results.push(self.app_result(app, *score));
            }
        }

        // Keep the built-in Monitor command visible exactly once as the second
        // actionable row on an empty launcher, even alongside favorites.
        let monitor_id = format!("app:{}", crate::ports::model::MONITOR_COMMAND_ID);
        if let Some(index) = results.iter().position(|result| result.id == monitor_id) {
            let monitor = results.remove(index);
            let insert_at = usize::min(1, results.len());
            results.insert(insert_at, monitor);
        }
        results.truncate(limit);
        results
    }

    fn rank_apps(&self, query: &str, now: u64, limit: usize) -> Vec<LaunchResult> {
        let mut scored: Vec<(i64, &AppCandidate)> = Vec::new();
        for app in &self.apps {
            let Some(base) = Self::app_score(query, app) else {
                continue;
            };
            let favorite_boost = if self.is_favorite_app(app) { 40 } else { 0 };
            let score =
                base + self.usage.boost(KIND_APP, app_identifier(app), now) + favorite_boost;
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
                pinned: None,
            };
            scored.push((score, result));
        }
        scored.sort_by(|a, b| compare_results(&a.1, &b.1));
        scored.truncate(limit);
        scored.into_iter().map(|(_, result)| result).collect()
    }
}

fn normalize_date(raw: &str, now: u64) -> String {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let valid = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
    if valid {
        trimmed.to_string()
    } else {
        utc_date_from_epoch(now)
    }
}

fn compare_results(a: &LaunchResult, b: &LaunchResult) -> std::cmp::Ordering {
    b.score
        .cmp(&a.score)
        .then_with(|| lower_key(&a.title).cmp(&lower_key(&b.title)))
        .then_with(|| a.id.cmp(&b.id))
}

fn compare_ranked_results(a: &RankedResult, b: &RankedResult) -> std::cmp::Ordering {
    a.priority
        .cmp(&b.priority)
        .then_with(|| compare_results(&a.result, &b.result))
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
            date: String::new(),
        }
    }

    #[test]
    fn calculator_routes_to_shared_engine_contract() {
        let mut session = session_with_apps();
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
        let mut session = session_with_apps();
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
        let mut session = session_with_apps();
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
        let mut session = session_with_apps();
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
        let mut session = session_with_apps();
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
        let mut session = session_with_apps();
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

    fn temp_session(name: &str) -> (LauncherSession, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-session-{}-{}-{}",
            name,
            std::process::id(),
            now_epoch_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let usage = dir.join("usage.json");
        (LauncherSession::new(Some(usage)), dir)
    }

    #[test]
    fn favorites_aliases_and_snippets_route_and_persist_locally() {
        let (mut session, dir) = temp_session("personal");
        let monitor_id = crate::ports::model::MONITOR_COMMAND_ID;
        session.set_catalog(vec![
            app("com.apple.Safari", "Safari", &["browser"]),
            AppCandidate {
                id: monitor_id.to_string(),
                name: "Keyriven Monitor".to_string(),
                subtitle: "Command".to_string(),
                keywords: vec!["monitor".to_string()],
                icon_ref: "symbol:waveform.path.ecg".to_string(),
                launch_target: String::new(),
            },
            app("com.apple.Notes", "Notes", &["memo"]),
        ]);
        session
            .set_personalization(Personalization {
                favorites: vec![
                    crate::ports::personal::Favorite {
                        kind: "app".to_string(),
                        key: "/Applications/Safari.app".to_string(),
                    },
                    crate::ports::personal::Favorite {
                        kind: "quicklink".to_string(),
                        key: "https://github.com".to_string(),
                    },
                    crate::ports::personal::Favorite {
                        kind: "snippet".to_string(),
                        key: "sig".to_string(),
                    },
                ],
                quicklinks: vec![Quicklink {
                    label: "GitHub".to_string(),
                    url: "https://github.com".to_string(),
                    alias: "gh".to_string(),
                }],
                snippets: vec![Snippet {
                    name: "sig".to_string(),
                    text: "Regards, Prakhar {date}".to_string(),
                }],
                clipboard_enabled: false,
                clipboard_paused: false,
                clipboard_exclusions: vec!["secret-marker".to_string()],
                clipboard_retention_days: 7,
            })
            .unwrap();

        // Empty palette lists favorites first and preserves Monitor's second slot.
        let empty = session.search(request("", vec![], true));
        assert_eq!(empty.results[0].kind, KIND_APP);
        assert_eq!(empty.results[0].title, "Safari");
        assert_eq!(empty.results[1].id, format!("app:{monitor_id}"));
        assert_eq!(empty.results[1].title, "Keyriven Monitor");
        assert_eq!(
            empty
                .results
                .iter()
                .filter(|row| row.id == format!("app:{monitor_id}"))
                .count(),
            1
        );
        assert!(empty
            .results
            .iter()
            .any(|row| row.kind == KIND_QUICKLINK && row.title == "GitHub"));
        assert!(empty
            .results
            .iter()
            .any(|row| row.kind == KIND_SNIPPET && row.title == "!sig"));

        // Quicklink alias `gh` resolves to the configured URL; aliases/fuzzy match.
        let alias = session.search(request("gh", vec![], true));
        assert_eq!(alias.results[0].kind, KIND_QUICKLINK);
        assert_eq!(alias.results[0].title, "GitHub");
        assert_eq!(alias.results[0].action, ACTION_OPEN_URL);
        assert_eq!(alias.results[0].value, "https://github.com");

        // `!sig` expands {date}, never runs a shell or touches files.
        let mut snippet_req = request("!sig", vec![], true);
        snippet_req.date = "2026-12-22".to_string();
        let snippet = session.search(snippet_req);
        assert_eq!(snippet.mode, MODE_SNIPPET);
        assert_eq!(snippet.results.len(), 1);
        assert_eq!(snippet.results[0].kind, KIND_SNIPPET);
        assert_eq!(snippet.results[0].action, ACTION_COPY);
        assert_eq!(snippet.results[0].value, "Regards, Prakhar 2026-12-22");
        assert!(snippet.file_query.is_none());

        let bare = session.search(request("!", vec![], true));
        assert_eq!(bare.mode, MODE_SNIPPET);
        assert_eq!(bare.results.len(), 1);
        let missing = session.search(request("!nope", vec![], true));
        assert_eq!(missing.mode, MODE_SNIPPET);
        assert!(!missing.results[0].actionable);

        // Favorites toggle persists across a fresh session; invalid config errors.
        let (favorite, _) = session
            .toggle_favorite("app", "/Applications/Safari.app")
            .unwrap();
        assert!(!favorite);
        let mut bad = Personalization::default();
        bad.quicklinks.push(Quicklink {
            label: "Bad".to_string(),
            url: "javascript:alert(1)".to_string(),
            alias: "bad".to_string(),
        });
        assert!(session.set_personalization(bad).is_err());
        // Failed set keeps the previous valid data.
        assert!(session
            .personalization()
            .is_favorite("quicklink", "https://github.com"));
        std::fs::write(dir.join("personalization.json"), b"{corrupt").unwrap();
        let (fresh, _) = load_personalization(Some(&dir.join("usage.json")));
        assert!(fresh.favorites.is_empty());
        let raw = std::fs::read_to_string(dir.join("personalization.json")).unwrap();
        assert!(!raw.contains("Hello"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clipboard_search_respects_opt_in_bounds_and_pin() {
        let (mut session, dir) = temp_session("clipboard");
        // Disabled by default: launcher `~` shows an honest hint.
        let disabled = session.search(request("~ hello", vec![], true));
        assert_eq!(disabled.mode, MODE_CLIPBOARD);
        assert!(!disabled.results[0].actionable);
        assert!(disabled.results[0].title.contains("off"));

        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_exclusions: vec!["password=".to_string()],
            ..Personalization::default()
        };
        session.set_personalization(prefs.clone()).unwrap();
        let rejected = session.clipboard_record("password=hunter2", "linux", false, 1_760_000_000);
        assert!(!rejected.recorded);
        assert_eq!(rejected.reason, Some("excluded"));
        let sensitive = session.clipboard_record("top secret", "linux", true, 1_760_000_000);
        assert_eq!(sensitive.reason, Some("platform-sensitive"));
        let recorded =
            session.clipboard_record("hello clipboard local note", "linux", false, 1_760_000_000);
        assert!(recorded.recorded);
        let id = recorded.id.unwrap();

        let found = session.search(request("~ clipboard", vec![], true));
        assert_eq!(found.mode, MODE_CLIPBOARD);
        assert_eq!(found.results.len(), 1);
        assert_eq!(found.results[0].kind, KIND_CLIPBOARD);
        assert_eq!(found.results[0].action, ACTION_COPY);
        assert_eq!(found.results[0].value, "hello clipboard local note");
        assert_eq!(found.results[0].id, format!("clipboard:{id}"));

        session.clipboard_pin(&id, true, 1_760_000_001).unwrap();
        let pinned = session.search(request("~ clipboard", vec![], true));
        assert!(pinned.results[0].subtitle.contains("pinned"));
        // Pause blocks new captures but leaves existing entries searchable.
        let mut paused = prefs.clone();
        paused.clipboard_paused = true;
        session.set_personalization(paused).unwrap();
        let skipped = session.clipboard_record("new while paused", "linux", false, 1_760_000_002);
        assert_eq!(skipped.reason, Some("paused"));
        assert_eq!(
            session
                .search(request("~ clipboard", vec![], true))
                .results
                .len(),
            1
        );
        assert!(session
            .clipboard_list_json("", 1_760_000_003)
            .contains("hello clipboard"));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn explicit_commands_are_searchable_exact_aliases_win_and_normal_queries_stay_normal() {
        let mut session = session_with_apps();
        session.set_catalog(vec![
            app("com.example.cb", "CB Report", &[]),
            app("com.example.cbm", "CBM", &[]),
            app("com.example.snap", "Snap", &[]),
            app("com.apple.calculator", "Calculator", &["math"]),
        ]);

        let cb = session.search(request("cb", vec![], true));
        assert_eq!(cb.results[0].id, "command:clipboard-history");
        assert_eq!(cb.results[0].kind, KIND_COMMAND);
        assert_eq!(cb.results[0].action, ACTION_OPEN_COMMAND);
        assert_eq!(cb.results[0].value, "~");
        let sn = session.search(request("sn", vec![], true));
        assert_eq!(sn.results[0].id, "command:snippets");
        assert_eq!(sn.results[0].value, "!");

        // Discoverable by full/partial command title.
        for (query, expected_id) in [
            ("clipboard", "command:clipboard-history"),
            ("clipboard history", "command:clipboard-history"),
            ("snippets", "command:snippets"),
        ] {
            let response = session.search(request(query, vec![], true));
            assert!(
                response
                    .results
                    .iter()
                    .any(|row| row.id == expected_id && row.kind == KIND_COMMAND),
                "missing command for {query:?}: {:?}",
                response.results
            );
        }

        // Queries starting with cb/sn (or with extra words) remain normal app
        // searches and never invoke the command shortcut.
        let cbm = session.search(request("cbm", vec![], true));
        assert_eq!(cbm.results[0].id, "app:com.example.cbm");
        assert!(cbm.results.iter().all(|row| row.kind != KIND_COMMAND));
        let snap = session.search(request("snap", vec![], true));
        assert_eq!(snap.results[0].id, "app:com.example.snap");
        assert!(snap.results.iter().all(|row| row.kind != KIND_COMMAND));
        for query in ["cb report", "cb something", "sn something", "cbx", "snx"] {
            let response = session.search(request(query, vec![], true));
            assert!(
                response.results.iter().all(|row| row.kind != KIND_COMMAND),
                "unexpected command for {query:?}: {:?}",
                response.results
            );
        }
        let cb_report = session.search(request("cb report", vec![], true));
        assert_eq!(cb_report.results[0].id, "app:com.example.cb");

        // Existing `!sig`/`~` routes are preserved; commands never see clipboard text.
        let prefs = Personalization {
            clipboard_enabled: true,
            snippets: vec![Snippet {
                name: "sig".to_string(),
                text: "Regards {date}".to_string(),
            }],
            quicklinks: vec![Quicklink {
                label: "CB Link".to_string(),
                url: "https://example.com/cb".to_string(),
                alias: "cb".to_string(),
            }],
            ..Personalization::default()
        };
        session.set_personalization(prefs).unwrap();
        let alias = session.search(request("cb", vec![], true));
        assert_eq!(alias.results[0].kind, KIND_QUICKLINK);
        assert_eq!(alias.results[0].value, "https://example.com/cb");
        assert!(
            alias.results.iter().all(|row| row.kind != KIND_COMMAND),
            "a user quicklink alias must win over the command shortcut"
        );

        let recorded =
            session.clipboard_record("private clipboard alpha", "test", false, 1_760_000_000);
        assert!(recorded.recorded);
        let plain = session.search(request("private alpha", vec![], true));
        assert!(plain.results.iter().all(|row| row.kind != KIND_CLIPBOARD));
        assert!(
            plain
                .results
                .iter()
                .all(|row| !row.value.contains("private clipboard"))
                && !plain
                    .results
                    .iter()
                    .any(|row| row.title.contains("private"))
        );
        let command_only = session.search(request("clipboard", vec![], true));
        assert!(command_only
            .results
            .iter()
            .all(|row| row.kind != KIND_CLIPBOARD));
        let clip_mode = session.search(request("~ private", vec![], true));
        assert_eq!(clip_mode.results[0].kind, KIND_CLIPBOARD);
        let mut snippet_req = request("!sig", vec![], true);
        snippet_req.date = "2026-12-22".to_string();
        assert_eq!(
            session.search(snippet_req).results[0].value,
            "Regards 2026-12-22"
        );
    }

    #[test]
    fn usage_ranking_is_bounded_relevant_deterministic_private_and_persists_for_commands() {
        let (mut session, dir) = temp_session("usage-ranking");
        session.set_catalog(vec![
            AppCandidate {
                id: "strong".to_string(),
                name: "Report".to_string(),
                subtitle: "Application".to_string(),
                keywords: Vec::new(),
                icon_ref: "/Applications/Report.app".to_string(),
                launch_target: "/Applications/Report.app".to_string(),
            },
            AppCandidate {
                id: "weak".to_string(),
                name: "Rxxexxpxxoxxrxt".to_string(),
                subtitle: "Application".to_string(),
                keywords: Vec::new(),
                icon_ref: "/Applications/Weak.app".to_string(),
                launch_target: "/Applications/Weak.app".to_string(),
            },
        ]);
        let now = 1_760_000_000u64;
        for _ in 0..100 {
            session
                .record_use(KIND_APP, "/Applications/Weak.app", now)
                .unwrap();
        }
        let mut ranged = request("report", vec![], true);
        ranged.now = now + 10;
        let first = session.search(ranged.clone());
        let second = session.search(ranged.clone());
        assert_eq!(
            first.results, second.results,
            "ranking must be deterministic"
        );
        assert_eq!(
            first.results[0].id, "app:strong",
            "bounded usage must not let a weak fuzzy match beat exact text relevance"
        );
        assert!(first.results[0].score > first.results[1].score);
        assert!(first.results[1].score <= 260, "usage boost is bounded");

        // Command use is hashed-only, bounded frequency/recency, persists.
        for _ in 0..100 {
            session
                .record_use(KIND_COMMAND, "command:clipboard-history", now)
                .unwrap();
        }
        let mut cb_req = request("cb", vec![], true);
        cb_req.now = now + 10;
        let cb = session.search(cb_req.clone());
        assert_eq!(cb.results[0].id, "command:clipboard-history");
        assert_eq!(
            cb.results[0].score, 350,
            "10 uses*4 + fresh recency 10 capped at 50"
        );
        let mut old_req = cb_req.clone();
        old_req.now = now + 45 * 86_400;
        let old = session.search(old_req);
        assert_eq!(
            old.results[0].score, 340,
            "expired recency leaves capped uses boost"
        );

        let raw = std::fs::read_to_string(dir.join("usage.json")).unwrap();
        assert!(!raw.contains("clipboard-history"));
        assert!(!raw.contains("Report"));
        assert!(!raw.contains("report"));
        assert!(raw.contains(&UsageStore::key(KIND_COMMAND, "command:clipboard-history")));

        let mut reloaded = LauncherSession::new(Some(dir.join("usage.json")));
        reloaded.set_catalog(vec![AppCandidate {
            id: "command".to_string(),
            name: "Report".to_string(),
            subtitle: "Application".to_string(),
            keywords: Vec::new(),
            icon_ref: String::new(),
            launch_target: String::new(),
        }]);
        let persisted = reloaded.search(request("cb", vec![], true));
        assert_eq!(persisted.results[0].id, "command:clipboard-history");
        assert!(persisted.results[0].score > 300);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn temp_state_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-session-{}-{}-{}",
            name,
            std::process::id(),
            now_epoch_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn clipboard_retention_prunes_on_startup_history_and_change_even_paused() {
        let now0 = 2_000_000u64;
        let day = 86_400u64;

        // (A) Shortening then extending retention uses the stricter window;
        // the expired entry never resurfaces, including after a restart with
        // no new captures.
        let dir = temp_state_dir("retention-change");
        let usage = dir.join("usage.json");
        let clipboard_path = dir.join("clipboard-history.json");
        let mut session = LauncherSession::new_at(Some(usage.clone()), now0);
        let mut prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 30,
            ..Personalization::default()
        };
        session.set_personalization_at(prefs.clone(), now0).unwrap();
        session.clipboard_record("expired old secret text", "test", false, now0);
        let pinned = session
            .clipboard_record("pinned keepsake text", "test", false, now0)
            .id
            .unwrap();
        session.clipboard_pin(&pinned, true, now0).unwrap();

        let later = now0 + 10 * day + 1;
        prefs.clipboard_retention_days = 1;
        session
            .set_personalization_at(prefs.clone(), later)
            .unwrap();
        let raw = std::fs::read_to_string(&clipboard_path).unwrap();
        assert!(!raw.contains("expired old secret text"));
        assert!(raw.contains("pinned keepsake text"));

        prefs.clipboard_retention_days = 30;
        session
            .set_personalization_at(prefs.clone(), later)
            .unwrap();
        let raw = std::fs::read_to_string(&clipboard_path).unwrap();
        assert!(!raw.contains("expired old secret text"));
        let mut req = request("~", vec![], true);
        req.now = later;
        let rows = session.search(req);
        assert_eq!(rows.results.len(), 1);
        assert_eq!(rows.results[0].pinned, Some(true));
        let listed: Value = serde_json::from_str(&session.clipboard_list_json("", later)).unwrap();
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["entries"].as_array().unwrap().len(), 1);
        assert_eq!(listed["entries"][0]["pinned"], true);

        let restarted = LauncherSession::new_at(Some(usage.clone()), later + day);
        assert_eq!(restarted.clipboard().len(), 1);
        assert!(restarted.clipboard().visible_entries("", later + day, 30)[0].pinned);
        let raw = std::fs::read_to_string(&clipboard_path).unwrap();
        assert!(!raw.contains("expired old secret text"));
        let _ = std::fs::remove_dir_all(&dir);

        // (B) Startup prunes persisted expired entries even when paused and
        // preserves pinned rows; no new captures are required.
        let dir = temp_state_dir("startup-prune");
        let usage = dir.join("usage.json");
        let clipboard_path = dir.join("clipboard-history.json");
        let mut session = LauncherSession::new_at(Some(usage.clone()), now0);
        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 1,
            ..Personalization::default()
        };
        session.set_personalization_at(prefs.clone(), now0).unwrap();
        session.clipboard_record("stale startup secret", "test", false, now0);
        let pinned = session
            .clipboard_record("pinned startup keep", "test", false, now0)
            .id
            .unwrap();
        session.clipboard_pin(&pinned, true, now0).unwrap();
        let paused = Personalization {
            clipboard_paused: true,
            ..prefs.clone()
        };
        session.set_personalization_at(paused, now0).unwrap();
        drop(session);

        let restart_time = now0 + 2 * day + 1;
        let mut restarted = LauncherSession::new_at(Some(usage.clone()), restart_time);
        assert!(restarted.personalization().clipboard_paused);
        let raw = std::fs::read_to_string(&clipboard_path).unwrap();
        assert!(!raw.contains("stale startup secret"));
        assert!(raw.contains("pinned startup keep"));
        let mut req = request("~", vec![], true);
        req.now = restart_time;
        let rows = restarted.search(req);
        assert_eq!(rows.results.len(), 1);
        assert_eq!(rows.results[0].pinned, Some(true));
        let _ = std::fs::remove_dir_all(&dir);

        // (C) History access persists pruning even while capture is paused.
        let dir = temp_state_dir("history-prune");
        let usage = dir.join("usage.json");
        let clipboard_path = dir.join("clipboard-history.json");
        let mut session = LauncherSession::new_at(Some(usage), now0);
        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 7,
            ..Personalization::default()
        };
        session.set_personalization_at(prefs.clone(), now0).unwrap();
        session.clipboard_record("history expired text", "test", false, now0);
        let pinned = session
            .clipboard_record("history pinned keep", "test", false, now0)
            .id
            .unwrap();
        session.clipboard_pin(&pinned, true, now0).unwrap();
        session
            .set_personalization_at(
                Personalization {
                    clipboard_paused: true,
                    ..prefs
                },
                now0,
            )
            .unwrap();
        let after_week = now0 + 8 * day;
        let mut req = request("~", vec![], true);
        req.now = after_week;
        let rows = session.search(req);
        assert_eq!(rows.results.len(), 1);
        assert_eq!(rows.results[0].pinned, Some(true));
        let raw = std::fs::read_to_string(&clipboard_path).unwrap();
        assert!(!raw.contains("history expired text"));
        assert!(raw.contains("history pinned keep"));
        let _ = std::fs::remove_dir_all(&dir);

        // (D) Prune write errors surface on history access/list and later
        // retry once the path is writable again.
        let dir = temp_state_dir("prune-error");
        let usage = dir.join("usage.json");
        let mut session = LauncherSession::new_at(Some(usage), now0);
        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 1,
            ..Personalization::default()
        };
        session.set_personalization_at(prefs, now0).unwrap();
        session.clipboard_record("prune error secret", "test", false, now0);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"blocked").unwrap();
        let fail_time = now0 + 2 * day + 1;
        let mut req = request("~", vec![], true);
        req.now = fail_time;
        let failed = session.search(req);
        assert!(failed.error.is_some());
        let listed: Value =
            serde_json::from_str(&session.clipboard_list_json("", fail_time)).unwrap();
        assert_eq!(listed["ok"], false);
        assert!(listed["error"].is_string());
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let listed: Value =
            serde_json::from_str(&session.clipboard_list_json("", fail_time)).unwrap();
        assert_eq!(listed["ok"], true);
        assert!(listed["entries"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);

        // (E) Retention change surfaces prune errors and leaves preferences
        // unchanged until the write can succeed.
        let dir = temp_state_dir("retention-error");
        let usage = dir.join("usage.json");
        let mut session = LauncherSession::new_at(Some(usage), now0);
        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 30,
            ..Personalization::default()
        };
        session.set_personalization_at(prefs.clone(), now0).unwrap();
        session.clipboard_record("change error secret", "test", false, now0);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"blocked").unwrap();
        let tightened = Personalization {
            clipboard_retention_days: 1,
            ..prefs
        };
        assert!(session
            .set_personalization_at(tightened.clone(), now0 + 10 * day)
            .is_err());
        assert_eq!(session.personalization().clipboard_retention_days, 30);
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let saved = session
            .set_personalization_at(tightened, now0 + 10 * day)
            .unwrap();
        assert_eq!(saved.clipboard_retention_days, 1);
        let raw = std::fs::read_to_string(dir.join("clipboard-history.json")).unwrap();
        assert!(!raw.contains("change error secret"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn startup_prune_write_error_is_reported_and_retried_on_history_access() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_state_dir("startup-prune-error");
        let usage = dir.join("usage.json");
        let clipboard_path = dir.join("clipboard-history.json");
        let now0 = 5_000u64;
        let mut session = LauncherSession::new_at(Some(usage.clone()), now0);
        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 1,
            ..Personalization::default()
        };
        session.set_personalization_at(prefs, now0).unwrap();
        session.clipboard_record("startup error old text", "test", false, now0);
        drop(session);

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let later = now0 + 2 * 86_400 + 1;
        let mut restarted = LauncherSession::new_at(Some(usage), later);
        assert!(restarted.clipboard_startup_error().is_some());
        assert!(restarted.clipboard().is_empty());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let listed: Value =
            serde_json::from_str(&restarted.clipboard_list_json("", later)).unwrap();
        assert_eq!(listed["ok"], true);
        assert!(restarted.clipboard_startup_error().is_none());
        let raw = std::fs::read_to_string(&clipboard_path).unwrap();
        assert!(!raw.contains("startup error old text"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exact_user_aliases_and_builtin_aliases_are_explicit_priority_tiers() {
        let now = 1_760_000_000u64;
        let long_alias = "my-long-quicklink-alias-123456";
        let launch_target = format!("/Applications/{long_alias}.app");
        let mut session = LauncherSession::new(None);
        session.set_catalog(vec![app("com.example.long", long_alias, &[])]);
        session
            .set_personalization(Personalization {
                favorites: vec![
                    crate::ports::personal::Favorite {
                        kind: "app".to_string(),
                        key: launch_target.clone(),
                    },
                    crate::ports::personal::Favorite {
                        kind: "quicklink".to_string(),
                        key: "https://example.com/long".to_string(),
                    },
                ],
                quicklinks: (0..7)
                    .map(|index| Quicklink {
                        label: format!("{long_alias} extra {index}"),
                        url: format!("https://example.com/extra-{index}"),
                        alias: String::new(),
                    })
                    .chain(std::iter::once(Quicklink {
                        label: "Long alias link".to_string(),
                        url: "https://example.com/long".to_string(),
                        alias: long_alias.to_string(),
                    }))
                    .collect(),
                ..Personalization::default()
            })
            .unwrap();
        for _ in 0..100 {
            session.record_use(KIND_APP, &launch_target, now).unwrap();
        }
        let mut req = request(long_alias, vec![], true);
        req.now = now + 10;
        req.max_results = 1;
        let top = session.search(req.clone());
        assert_eq!(top.results.len(), 1);
        assert_eq!(
            top.results[0].kind, KIND_QUICKLINK,
            "exact user alias must beat a favorite/frequent same-name app"
        );
        assert_eq!(top.results[0].title, "Long alias link");
        let mut wide = req;
        wide.max_results = 6;
        let rows = session.search(wide);
        assert_eq!(rows.results[0].kind, KIND_QUICKLINK);
        assert_eq!(
            rows.results
                .iter()
                .filter(|row| row.kind == KIND_QUICKLINK && row.title == "Long alias link")
                .count(),
            1,
            "promoted exact alias must not duplicate in normal results"
        );

        // Exact user aliases cb/sn win over same-name favorite/frequent apps
        // and suppress the built-in command shortcut.
        let mut claimed = LauncherSession::new(None);
        claimed.set_catalog(vec![
            app("com.example.cb", "CB", &[]),
            app("com.example.sn", "SN", &[]),
        ]);
        claimed
            .set_personalization(Personalization {
                favorites: vec![
                    crate::ports::personal::Favorite {
                        kind: "app".to_string(),
                        key: "/Applications/CB.app".to_string(),
                    },
                    crate::ports::personal::Favorite {
                        kind: "app".to_string(),
                        key: "/Applications/SN.app".to_string(),
                    },
                ],
                quicklinks: vec![
                    Quicklink {
                        label: "CB Link".to_string(),
                        url: "https://example.com/cb".to_string(),
                        alias: "cb".to_string(),
                    },
                    Quicklink {
                        label: "SN Link".to_string(),
                        url: "https://example.com/sn".to_string(),
                        alias: "sn".to_string(),
                    },
                ],
                ..Personalization::default()
            })
            .unwrap();
        for _ in 0..100 {
            claimed
                .record_use(KIND_APP, "/Applications/CB.app", now)
                .unwrap();
            claimed
                .record_use(KIND_APP, "/Applications/SN.app", now)
                .unwrap();
        }
        for (query, expected_title, expected_url) in [
            ("cb", "CB Link", "https://example.com/cb"),
            ("sn", "SN Link", "https://example.com/sn"),
        ] {
            let mut req = request(query, vec![], true);
            req.now = now + 10;
            req.max_results = 1;
            let rows = claimed.search(req);
            assert_eq!(rows.results.len(), 1);
            assert_eq!(rows.results[0].kind, KIND_QUICKLINK);
            assert_eq!(rows.results[0].title, expected_title);
            assert_eq!(rows.results[0].value, expected_url);
            assert!(rows.results.iter().all(|row| row.kind != KIND_COMMAND));
        }

        // Unclaimed built-in cb/sn is its own priority tier above high-scoring
        // favorite/frequently used prefix apps.
        let mut builtin = LauncherSession::new(None);
        builtin.set_catalog(vec![
            app("com.example.cbm", "CB Manager", &["cb", "clipboard"]),
            app("com.example.snap", "SN Manager", &["sn", "snippets"]),
        ]);
        builtin
            .set_personalization(Personalization {
                favorites: vec![
                    crate::ports::personal::Favorite {
                        kind: "app".to_string(),
                        key: "/Applications/CB Manager.app".to_string(),
                    },
                    crate::ports::personal::Favorite {
                        kind: "app".to_string(),
                        key: "/Applications/SN Manager.app".to_string(),
                    },
                ],
                ..Personalization::default()
            })
            .unwrap();
        for _ in 0..100 {
            builtin
                .record_use(KIND_APP, "/Applications/CB Manager.app", now)
                .unwrap();
            builtin
                .record_use(KIND_APP, "/Applications/SN Manager.app", now)
                .unwrap();
        }
        for (query, expected_title, expected_id) in [
            ("cb", "Clipboard History", "command:clipboard-history"),
            ("sn", "Snippets", "command:snippets"),
        ] {
            let mut req = request(query, vec![], true);
            req.now = now + 10;
            req.max_results = 1;
            let rows = builtin.search(req);
            assert_eq!(rows.results.len(), 1);
            assert_eq!(rows.results[0].kind, KIND_COMMAND);
            assert_eq!(rows.results[0].id, expected_id);
            assert_eq!(rows.results[0].title, expected_title);
        }
    }

    #[test]
    fn clipboard_retention_management_actions_and_clear_pinned_semantics() {
        let (mut session, dir) = temp_session("clipboard-management");
        let prefs = Personalization {
            clipboard_enabled: true,
            clipboard_retention_days: 1,
            ..Personalization::default()
        };
        session.set_personalization(prefs.clone()).unwrap();
        let expired = session
            .clipboard_record("expired unpinned note", "test", false, 1_000)
            .id
            .unwrap();
        let pinned = session
            .clipboard_record("pinned keep note", "test", false, 1_000)
            .id
            .unwrap();
        session.clipboard_pin(&pinned, true, 1_000).unwrap();

        let after_two_days = 1_000 + 2 * 86_400 + 1;
        let mut req = request("~", vec![], true);
        req.now = after_two_days;
        let rows = session.search(req);
        assert_eq!(rows.mode, MODE_CLIPBOARD);
        assert_eq!(rows.results.len(), 1);
        assert_eq!(rows.results[0].id, format!("clipboard:{pinned}"));
        assert_eq!(rows.results[0].pinned, Some(true));
        assert!(rows
            .results
            .iter()
            .all(|row| row.id != format!("clipboard:{expired}")));
        let listed: Value =
            serde_json::from_str(&session.clipboard_list_json("", after_two_days)).unwrap();
        assert_eq!(listed["retentionDays"], 1);
        assert_eq!(listed["entries"].as_array().unwrap().len(), 1);
        assert_eq!(listed["entries"][0]["pinned"], true);

        let pinned_actions: Value = serde_json::from_str(
            &session.context_actions_json(
                &serde_json::json!({
                    "kind": KIND_CLIPBOARD,
                    "action": ACTION_COPY,
                    "favorite": false,
                    "pinned": true
                })
                .to_string(),
            ),
        )
        .unwrap();
        let ids: Vec<&str> = pinned_actions["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|action| action["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"unpin_clipboard"));
        assert!(ids.contains(&"delete_clipboard"));
        assert!(ids.contains(&"clear_clipboard"));
        assert!(!ids.contains(&"pin_clipboard"));
        let unpinned_actions: Value = serde_json::from_str(
            &session.context_actions_json(
                &serde_json::json!({
                    "kind": KIND_CLIPBOARD,
                    "action": ACTION_COPY,
                    "favorite": false,
                    "pinned": false
                })
                .to_string(),
            ),
        )
        .unwrap();
        assert!(unpinned_actions["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["id"] == "pin_clipboard"));

        // Retention is configurable/persisted; invalid values are rejected.
        let mut custom = prefs.clone();
        custom.clipboard_retention_days = 30;
        let saved = session.set_personalization(custom).unwrap();
        assert_eq!(saved.clipboard_retention_days, 30);
        let listed: Value = serde_json::from_str(&session.clipboard_list_json("", 1_000)).unwrap();
        assert_eq!(listed["retentionDays"], 30);
        let mut invalid = prefs.clone();
        invalid.clipboard_retention_days = 0;
        assert!(session.set_personalization(invalid).is_err());
        assert_eq!(session.personalization().clipboard_retention_days, 30);

        // Clear history removes all entries, including pinned ones, and the
        // removal persists after restart.
        assert_eq!(session.clipboard_clear().unwrap(), 1);
        let reloaded = LauncherSession::new(Some(dir.join("usage.json")));
        assert_eq!(reloaded.personalization().clipboard_retention_days, 30);
        assert!(reloaded.clipboard().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
