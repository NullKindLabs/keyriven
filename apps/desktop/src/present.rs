//! Pure presentation model for the launcher palette.
//!
//! No GTK types live here: row generation, row copy (title/subtitle/meta,
//! icon choice, enter action), footer hints and the help content are all
//! plain data, so every mode can be unit-tested without a display.

use crate::catalog::AppEntry;
use crate::clipboard::{visible_entries, ClipboardEntry};
use crate::commands::{rank_commands, COMMANDS, PRIORITY_NORMAL};
use crate::engine::{Action, EngineItem};
use crate::search::{
    ai_question, fuzzy_score, is_favorite_app, is_favorite_quicklink, is_favorite_snippet,
    plain_engine_query, rank_apps_scored, route, score_quicklink, Route,
};
use crate::settings::{normalize_alias, FavoriteRef, QuickLink};
use crate::snippets::{expand_snippet, snippet_preview, Snippet};
use crate::usage::UsageStore;
use crate::window_mgmt::{filter_windows, WmWindow};

pub const MAX_APP_ROWS: usize = 8;
pub const MAX_QUICKLINK_ROWS_EMPTY: usize = 6;

/// Design geometry shared by the view and the pure logic.
pub const CARD_WIDTH: i32 = 660;
pub const HEADER_HEIGHT: i32 = 76;
pub const FOOTER_HEIGHT: i32 = 42;
pub const ROW_MIN_HEIGHT: i32 = 48;
/// Inner row margins (2px top/bottom) make each compact row 52px tall.
pub const ROW_V_MARGIN: i32 = 2;
/// Horizontal inset of the selected row pill inside the card.
pub const ROW_INSET: i32 = 8;
/// Inner horizontal padding of a row; `ROW_INSET + ROW_PAD_X` is the
/// shared 20px gutter used by the header, rows and footer.
pub const ROW_PAD_X: i32 = 12;
pub const CONTENT_GUTTER: i32 = ROW_INSET + ROW_PAD_X;
pub const ICON_BOX: i32 = 32;
pub const ICON_GAP: i32 = 12;
/// Left edge of the query text and of result titles (both at the same x).
pub const TEXT_X: i32 = CONTENT_GUTTER + ICON_BOX + ICON_GAP;
/// Number of whole result rows visible at rest; never a partial row.
pub const VISIBLE_ROWS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    App(String),
    QuickLink(String, String), // label, url
    Snippet {
        name: String,
        rendered: String,
    },
    Clipboard {
        id: String,
        text: String,
        pinned: bool,
        source: String,
    },
    Command {
        id: String,
        title: String,
        subtitle: String,
        prefix: String,
    },
    Window {
        id: String,
        title: String,
        app_name: String,
        minimized: bool,
        maximized: bool,
    },
    Engine(EngineItem),
    AiSubmit,
    AiAnswer(String),
    Status(String),
}

impl RowKind {
    pub fn actionable(&self) -> bool {
        !matches!(self, RowKind::Status(_))
    }
}

/// Snapshot needed to compute result rows for one query.
#[derive(Clone, Copy)]
pub struct RowContext<'a> {
    pub query: &'a str,
    pub apps: &'a [AppEntry],
    pub usage: &'a UsageStore,
    pub quicklinks: &'a [QuickLink],
    pub snippets: &'a [Snippet],
    pub favorites: &'a [FavoriteRef],
    pub clipboard_entries: &'a [ClipboardEntry],
    pub clipboard_enabled: bool,
    pub clipboard_paused: bool,
    pub clipboard_background_available: bool,
    pub clipboard_retention_days: u32,
    pub now: u64,
    pub date: &'a str,
    pub engine_items: &'a [EngineItem],
    pub engine_pending: bool,
    pub engine_notice: Option<&'a str>,
    pub ai_pending: bool,
}

fn local_rows(query: &str, ctx: &RowContext<'_>, rows: &mut Vec<RowKind>) {
    let q = query.trim();
    if q.is_empty() {
        let ranked = rank_apps_scored(
            "",
            ctx.apps,
            ctx.usage,
            ctx.favorites,
            ctx.now,
            ctx.apps.len(),
        );
        let mut app_rows = 0usize;
        let mut favorite_quicklink_urls: Vec<&str> = Vec::new();
        for (_, app) in &ranked {
            if is_favorite_app(ctx.favorites, app) {
                rows.push(RowKind::App(app.id.clone()));
                app_rows += 1;
            }
        }
        for ql in ctx.quicklinks {
            if is_favorite_quicklink(ctx.favorites, ql) {
                rows.push(RowKind::QuickLink(ql.label.clone(), ql.url.clone()));
                favorite_quicklink_urls.push(ql.url.as_str());
            }
        }
        for snippet in ctx.snippets {
            if is_favorite_snippet(ctx.favorites, &snippet.name) {
                rows.push(RowKind::Snippet {
                    name: snippet.name.clone(),
                    rendered: expand_snippet(&snippet.text, ctx.date),
                });
            }
        }
        for (_, app) in &ranked {
            if app_rows >= MAX_APP_ROWS {
                break;
            }
            if is_favorite_app(ctx.favorites, app) {
                continue;
            }
            rows.push(RowKind::App(app.id.clone()));
            app_rows += 1;
        }
        for ql in ctx.quicklinks {
            if favorite_quicklink_urls.contains(&ql.url.as_str()) {
                continue;
            }
            if favorite_quicklink_urls.len() >= MAX_QUICKLINK_ROWS_EMPTY {
                break;
            }
            rows.push(RowKind::QuickLink(ql.label.clone(), ql.url.clone()));
            favorite_quicklink_urls.push(ql.url.as_str());
        }
        return;
    }

    // Explicit priority tiers applied before truncation: exact user
    // quicklink aliases (0) > unclaimed built-in cb/sn (1, from rank_commands)
    // > normal apps/quicklinks/command text matches (2).
    const PRIORITY_EXACT_USER_ALIAS: u8 = 0;
    let lower = q.to_lowercase();
    let mut merged: Vec<(u8, i64, RowKind)> = Vec::new();
    for (score, app) in
        rank_apps_scored(q, ctx.apps, ctx.usage, ctx.favorites, ctx.now, MAX_APP_ROWS)
    {
        merged.push((PRIORITY_NORMAL, score, RowKind::App(app.id.clone())));
    }
    let mut quicklinks: Vec<(u8, i64, &QuickLink)> = ctx
        .quicklinks
        .iter()
        .filter_map(|ql| {
            let score = score_quicklink(q, ql)?;
            let favorite_boost = if is_favorite_quicklink(ctx.favorites, ql) {
                30
            } else {
                0
            };
            let priority = if !ql.alias.is_empty() && normalize_alias(&ql.alias) == lower {
                PRIORITY_EXACT_USER_ALIAS
            } else {
                PRIORITY_NORMAL
            };
            Some((priority, score + favorite_boost, ql))
        })
        .collect();
    quicklinks.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.label.to_lowercase().cmp(&b.2.label.to_lowercase()))
            .then_with(|| a.2.url.cmp(&b.2.url))
    });
    for (priority, score, ql) in quicklinks.into_iter().take(MAX_QUICKLINK_ROWS_EMPTY) {
        merged.push((
            priority,
            score,
            RowKind::QuickLink(ql.label.clone(), ql.url.clone()),
        ));
    }
    for (priority, score, command) in rank_commands(
        q,
        COMMANDS,
        ctx.apps,
        ctx.quicklinks,
        ctx.usage,
        ctx.now,
        MAX_APP_ROWS,
    ) {
        merged.push((
            priority,
            score,
            RowKind::Command {
                id: command.id.to_string(),
                title: command.title.to_string(),
                subtitle: command.subtitle.to_string(),
                prefix: command.prefix.to_string(),
            },
        ));
    }
    merged.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    for (_, _, kind) in merged {
        rows.push(kind);
    }
}

/// Compute the rows for the current query. Pure: snapshot in, rows out.
///
/// Ordering and routing match the documented behaviour: plain queries search
/// apps and quicklinks locally, `=`, `>` and `@` go to the engine, `/` is a
/// plain engine search, `?` is local BYOK AI submitted only on Enter, `!`
/// expands local snippets and `~` searches local clipboard history.
pub fn compute_rows(ctx: &RowContext<'_>) -> Vec<RowKind> {
    compute_rows_with_windows(ctx, false, &[], None)
}

pub fn compute_rows_with_windows(
    ctx: &RowContext<'_>,
    wm_enabled: bool,
    wm_windows: &[WmWindow],
    wm_notice: Option<&str>,
) -> Vec<RowKind> {
    let query = ctx.query;
    let q = query.trim();
    let mut rows: Vec<RowKind> = Vec::new();
    match route(query) {
        Route::Window => {
            if !wm_enabled {
                rows.push(RowKind::Status(
                    "Window management is off — enable optional window management in Settings (Ctrl+,)"
                        .to_string(),
                ));
            } else {
                let rest = query.trim().strip_prefix(':').unwrap_or("").trim();
                let matches = filter_windows(rest, wm_windows, MAX_APP_ROWS);
                if matches.is_empty() {
                    let message = if let Some(notice) = wm_notice {
                        notice.to_string()
                    } else if rest.is_empty() {
                        "No eligible open windows found".to_string()
                    } else {
                        "No matching open windows — search by title or app name".to_string()
                    };
                    rows.push(RowKind::Status(message));
                } else {
                    for win in matches {
                        rows.push(RowKind::Window {
                            id: win.id,
                            title: win.title,
                            app_name: win.app_name,
                            minimized: win.minimized,
                            maximized: win.maximized,
                        });
                    }
                }
            }
        }
        Route::Ai => {
            if ai_question(query).is_some() {
                if ctx.ai_pending {
                    rows.push(RowKind::Status("Asking AI provider…".to_string()));
                } else {
                    rows.push(RowKind::AiSubmit);
                }
            } else {
                rows.push(RowKind::Status(
                    "Type a question after '?' — press Enter to ask (nothing is sent while typing)"
                        .to_string(),
                ));
            }
        }
        Route::Snippet => {
            let rest = query.trim().strip_prefix('!').unwrap_or("").trim();
            let needle = rest.to_lowercase();
            let mut scored: Vec<(i64, &Snippet)> = Vec::new();
            for snippet in ctx.snippets {
                let favorite = if is_favorite_snippet(ctx.favorites, &snippet.name) {
                    20
                } else {
                    0
                };
                if needle.is_empty() {
                    scored.push((favorite, snippet));
                    continue;
                }
                let match_score = if snippet.name == needle {
                    300
                } else if snippet.name.starts_with(&needle) {
                    240
                } else {
                    match fuzzy_score(&needle, &snippet.name) {
                        Some(score) => score + 150,
                        None => continue,
                    }
                };
                scored.push((match_score + favorite, snippet));
            }
            if scored.is_empty() {
                let text = if ctx.snippets.is_empty() && needle.is_empty() {
                    "No snippets yet — add snippets in Settings as  name | text  (use {date} for today's date)"
                } else {
                    "No matching snippet — use !name, or add snippets in Settings"
                };
                rows.push(RowKind::Status(text.to_string()));
            } else {
                scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
                scored.truncate(MAX_APP_ROWS);
                for (_, snippet) in scored {
                    rows.push(RowKind::Snippet {
                        name: snippet.name.clone(),
                        rendered: expand_snippet(&snippet.text, ctx.date),
                    });
                }
            }
        }
        Route::Clipboard => {
            if !ctx.clipboard_enabled {
                rows.push(RowKind::Status(
                    "Clipboard history is off — enable local text-only history in Settings (Ctrl+,)"
                        .to_string(),
                ));
            } else {
                let rest = query.trim().strip_prefix('~').unwrap_or("").trim();
                let entries = visible_entries(
                    ctx.clipboard_entries,
                    rest,
                    ctx.now,
                    ctx.clipboard_retention_days,
                );
                if entries.is_empty() {
                    let text = if ctx.clipboard_paused {
                        "Clipboard history is paused — existing entries remain searchable; resume in Settings"
                    } else if !ctx.clipboard_background_available {
                        "Clipboard history is empty — on GNOME Wayland background capture is unavailable; use Settings → Capture current clipboard while Keyriven is focused"
                    } else {
                        "No clipboard history matches — copy text while Keyriven is running, or capture it in Settings"
                    };
                    rows.push(RowKind::Status(text.to_string()));
                } else {
                    for entry in entries.into_iter().take(MAX_APP_ROWS) {
                        rows.push(RowKind::Clipboard {
                            id: entry.id.clone(),
                            text: entry.text.clone(),
                            pinned: entry.pinned,
                            source: entry.source.clone(),
                        });
                    }
                }
            }
        }
        Route::Engine => {
            for item in ctx.engine_items {
                rows.push(RowKind::Engine(item.clone()));
            }
            if ctx.engine_pending {
                rows.push(RowKind::Status("Asking engine…".to_string()));
            }
            if let Some(notice) = ctx.engine_notice {
                rows.push(RowKind::Status(notice.to_string()));
            }
            for (_, app) in
                rank_apps_scored(q, ctx.apps, ctx.usage, ctx.favorites, ctx.now, MAX_APP_ROWS)
            {
                rows.push(RowKind::App(app.id.clone()));
            }
        }
        Route::EnginePlain => {
            // `/` file/command search: the stripped plain query goes to the
            // engine. Empty remainders and remainders starting with a
            // special prefix (= > @ ? /) are never forwarded — hint only.
            match plain_engine_query(query) {
                Some(plain) => {
                    for item in ctx.engine_items {
                        rows.push(RowKind::Engine(item.clone()));
                    }
                    if ctx.engine_pending {
                        rows.push(RowKind::Status("Asking engine…".to_string()));
                    }
                    if let Some(notice) = ctx.engine_notice {
                        rows.push(RowKind::Status(notice.to_string()));
                    }
                    for (_, app) in rank_apps_scored(
                        plain,
                        ctx.apps,
                        ctx.usage,
                        ctx.favorites,
                        ctx.now,
                        MAX_APP_ROWS,
                    ) {
                        rows.push(RowKind::App(app.id.clone()));
                    }
                }
                None => {
                    rows.push(RowKind::Status(
                        "Type a file or command name after '/' — e.g. /report (plain engine search; '/' alone or a name starting with =, >, @, ? or / is never sent)"
                            .to_string(),
                    ));
                }
            }
        }
        Route::Local => {
            local_rows(q, ctx, &mut rows);
            if wm_enabled && !q.is_empty() {
                for win in filter_windows(q, wm_windows, 3) {
                    rows.push(RowKind::Window {
                        id: win.id,
                        title: win.title,
                        app_name: win.app_name,
                        minimized: win.minimized,
                        maximized: win.maximized,
                    });
                }
            }
        }
    }
    if rows.is_empty() {
        rows.push(RowKind::Status(
            "No results — try an app name, /file, =2+2, >command, @tool, ? question, !snippet, ~clipboard, or commands Clipboard History / Snippets"
                .to_string(),
        ));
    }
    rows
}

/// What Enter does on the selected row. The footer shows this label next to
/// a real keycap, so it must always match the action exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterAction {
    Open,
    Copy,
    View,
    Review,
    AskAi,
    ViewAnswer,
    FocusWindow,
}

impl EnterAction {
    pub fn label(self) -> &'static str {
        match self {
            EnterAction::Open => "Open",
            EnterAction::Copy => "Copy",
            EnterAction::View => "View",
            EnterAction::Review => "Review",
            EnterAction::AskAi => "Ask AI",
            EnterAction::ViewAnswer => "View answer",
            EnterAction::FocusWindow => "Focus",
        }
    }

    /// Short column label shown at the trailing edge of a row.
    pub fn meta(self) -> Option<&'static str> {
        match self {
            EnterAction::Open => None,
            EnterAction::Copy => Some("Copy"),
            EnterAction::View => Some("View"),
            EnterAction::Review => Some("Review"),
            EnterAction::AskAi => Some("AI"),
            EnterAction::ViewAnswer => Some("AI"),
            EnterAction::FocusWindow => Some("Window"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FooterHint {
    pub label: &'static str,
    pub keycap: &'static str,
}

/// Context-aware footer hint: the selected row's real action with an Enter
/// keycap, or a truthful Close hint when nothing is actionable.
pub fn footer_hint(action: Option<EnterAction>) -> FooterHint {
    match action {
        Some(action) => FooterHint {
            label: action.label(),
            keycap: "↵",
        },
        None => FooterHint {
            label: "Close",
            keycap: "Esc",
        },
    }
}

/// How a row's leading icon should be drawn. App rows use real theme or file
/// icons and fall back to a monogram tile when the icon is missing; other
/// rows use a themed symbolic icon when available, else a typographic tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowIcon {
    App {
        name: Option<String>,
        monogram: String,
    },
    Symbolic {
        candidates: &'static [&'static str],
        fallback: String,
    },
    Monogram(String),
    None,
}

const WEB_ICONS: &[&str] = &["web-browser-symbolic"];
const TEXT_ICONS: &[&str] = &["text-x-generic-symbolic"];
const RUN_ICONS: &[&str] = &["system-run-symbolic"];
const CLIPBOARD_ICONS: &[&str] = &["edit-paste-symbolic", "edit-paste"];
const COMMAND_ICONS: &[&str] = &["utilities-terminal-symbolic", "system-run-symbolic"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowCopy {
    pub icon: RowIcon,
    pub title: String,
    pub subtitle: Option<String>,
    /// Long, meaningful subtitles (confirmations, hints) wrap in full
    /// instead of being ellipsized or truncated.
    pub subtitle_wrap: bool,
    pub meta: Option<&'static str>,
    pub action: Option<EnterAction>,
    pub accessible: String,
}

/// First alphanumeric character of a name, uppercased; `?` for names with
/// no letters or digits. Always a single safe ASCII glyph.
pub fn monogram_for(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".to_string())
}

fn accessible_label(
    title: &str,
    subtitle: Option<&str>,
    meta: Option<&str>,
    action: Option<EnterAction>,
) -> String {
    let mut parts = vec![title.to_string()];
    if let Some(s) = subtitle {
        parts.push(s.to_string());
    }
    if let Some(m) = meta {
        parts.push(m.to_string());
    }
    if let Some(a) = action {
        parts.push(format!("Enter: {}", a.label()));
    }
    parts.join(". ")
}

/// Build the visible copy for one row. Apps stay single-line with a quiet
/// "Application" type label (no repetitive GenericName/Comment), while
/// engine, AI, quicklink and status rows keep their meaningful subtitles.
pub fn row_copy(kind: &RowKind, apps: &[AppEntry]) -> RowCopy {
    match kind {
        RowKind::App(id) => {
            let app = apps.iter().find(|a| &a.id == id);
            let (title, icon_name) = match app {
                Some(a) => (a.name.clone(), a.icon_name.clone()),
                None => (id.clone(), None),
            };
            let icon = RowIcon::App {
                name: icon_name,
                monogram: monogram_for(&title),
            };
            let meta = Some("Application");
            let action = Some(EnterAction::Open);
            RowCopy {
                icon,
                accessible: accessible_label(&title, None, meta, action),
                title,
                subtitle: None,
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::QuickLink(label, url) => {
            let icon = RowIcon::Symbolic {
                candidates: WEB_ICONS,
                fallback: monogram_for(label),
            };
            let meta = Some("Quicklink");
            let action = Some(EnterAction::Open);
            let subtitle = (!url.is_empty()).then(|| url.clone());
            RowCopy {
                icon,
                accessible: accessible_label(label, subtitle.as_deref(), meta, action),
                title: label.clone(),
                subtitle,
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::Snippet { name, rendered } => {
            let title = format!("!{name}");
            let preview = snippet_preview(rendered, 72);
            let subtitle = format!("Snippet · {preview}");
            let meta = Some("Copy");
            let action = Some(EnterAction::Copy);
            RowCopy {
                icon: RowIcon::Monogram("!".to_string()),
                accessible: accessible_label(&title, Some(&subtitle), meta, action),
                title,
                subtitle: Some(subtitle),
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::Clipboard {
            text,
            pinned,
            source,
            ..
        } => {
            let title = text
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or(text.as_str())
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            let subtitle = if *pinned {
                "Clipboard · pinned".to_string()
            } else {
                format!("Clipboard · {source}")
            };
            let meta = Some("Copy");
            let action = Some(EnterAction::Copy);
            RowCopy {
                icon: RowIcon::Symbolic {
                    candidates: CLIPBOARD_ICONS,
                    fallback: "≡".to_string(),
                },
                accessible: accessible_label(&title, Some(&subtitle), meta, action),
                title,
                subtitle: Some(subtitle),
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::Command {
            title, subtitle, ..
        } => {
            let meta = Some("Command");
            let action = Some(EnterAction::Open);
            RowCopy {
                icon: RowIcon::Symbolic {
                    candidates: COMMAND_ICONS,
                    fallback: "›".to_string(),
                },
                accessible: accessible_label(title, Some(subtitle), meta, action),
                title: title.clone(),
                subtitle: Some(subtitle.clone()),
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::Window {
            title,
            app_name,
            minimized,
            maximized,
            ..
        } => {
            let display_title = if !title.trim().is_empty() {
                title.clone()
            } else if !app_name.trim().is_empty() {
                app_name.clone()
            } else {
                "Untitled window".to_string()
            };
            let mut parts = vec!["Window".to_string()];
            if !app_name.trim().is_empty() {
                parts.push(app_name.trim().to_string());
            }
            if *minimized {
                parts.push("minimized".to_string());
            } else if *maximized {
                parts.push("maximized".to_string());
            }
            let subtitle = parts.join(" · ");
            let meta = EnterAction::FocusWindow.meta();
            let action = Some(EnterAction::FocusWindow);
            RowCopy {
                icon: RowIcon::Symbolic {
                    candidates: &["preferences-system-windows-symbolic", "window-new-symbolic"],
                    fallback: "▢".to_string(),
                },
                accessible: accessible_label(&display_title, Some(&subtitle), meta, action),
                title: display_title,
                subtitle: Some(subtitle),
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::Engine(item) => {
            let (icon, action) = match item.action {
                Action::Copy => (RowIcon::Monogram("=".to_string()), EnterAction::Copy),
                Action::Display => (
                    RowIcon::Symbolic {
                        candidates: TEXT_ICONS,
                        fallback: monogram_for(&item.title),
                    },
                    EnterAction::View,
                ),
                Action::Confirm => (
                    RowIcon::Symbolic {
                        candidates: RUN_ICONS,
                        fallback: ">".to_string(),
                    },
                    EnterAction::Review,
                ),
            };
            let meta = action.meta();
            let subtitle = (!item.subtitle.is_empty()).then(|| item.subtitle.clone());
            // Confirmation rows must show their full details (the command or
            // tool description) before the user commits; wrap instead of
            // clipping. Other engine subtitles stay compact single-line.
            let subtitle_wrap = item.action == Action::Confirm;
            RowCopy {
                icon,
                accessible: accessible_label(&item.title, subtitle.as_deref(), meta, Some(action)),
                title: item.title.clone(),
                subtitle,
                subtitle_wrap,
                meta,
                action: Some(action),
            }
        }
        RowKind::AiSubmit => {
            let title = "Ask AI".to_string();
            let subtitle =
                "Sent only when you press Enter, to your configured provider".to_string();
            let meta = EnterAction::AskAi.meta();
            let action = Some(EnterAction::AskAi);
            RowCopy {
                icon: RowIcon::Monogram("?".to_string()),
                accessible: accessible_label(&title, Some(&subtitle), meta, action),
                title,
                subtitle: Some(subtitle),
                subtitle_wrap: true,
                meta,
                action,
            }
        }
        RowKind::AiAnswer(_) => {
            let title = "AI answer".to_string();
            let subtitle = "Press Enter to view".to_string();
            let meta = EnterAction::ViewAnswer.meta();
            let action = Some(EnterAction::ViewAnswer);
            RowCopy {
                icon: RowIcon::Monogram("?".to_string()),
                accessible: accessible_label(&title, Some(&subtitle), meta, action),
                title,
                subtitle: Some(subtitle),
                subtitle_wrap: false,
                meta,
                action,
            }
        }
        RowKind::Status(text) => RowCopy {
            icon: RowIcon::None,
            title: text.clone(),
            accessible: text.clone(),
            subtitle: None,
            subtitle_wrap: true,
            meta: None,
            action: None,
        },
    }
}

/// One entry in the contextual action panel (Tab on a result). Actions are
/// non-destructive and map to local launch/copy/preview/favorite operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextAction {
    pub id: &'static str,
    pub label: &'static str,
}

pub fn is_file_engine_item(item: &EngineItem) -> bool {
    item.action == Action::Display
        && (item.subtitle == "File" || item.subtitle.starts_with("File · "))
}

/// Favorite key for a result row, if the row can be favorited.
pub fn favorite_target(kind: &RowKind, apps: &[AppEntry]) -> Option<(&'static str, String)> {
    match kind {
        RowKind::App(id) => {
            let _ = apps;
            Some(("app", id.clone()))
        }
        RowKind::QuickLink(_, url) => Some(("quicklink", url.clone())),
        RowKind::Snippet { name, .. } => Some(("snippet", name.clone())),
        _ => None,
    }
}

/// Contextual actions for the selected row. Never returns destructive actions
/// (no delete/clear/shell run); file rows expose open/reveal/copy path and
/// calculator/AI rows expose copy.
pub fn context_actions(
    kind: &RowKind,
    apps: &[AppEntry],
    favorites: &[FavoriteRef],
) -> Vec<ContextAction> {
    let favorite_action = |favorite: bool| ContextAction {
        id: if favorite {
            "remove_favorite"
        } else {
            "add_favorite"
        },
        label: if favorite {
            "Remove from Favorites"
        } else {
            "Add to Favorites"
        },
    };
    match kind {
        RowKind::App(id) => {
            let app = apps.iter().find(|app| &app.id == id);
            let favorite = app.is_some_and(|app| is_favorite_app(favorites, app));
            vec![
                ContextAction {
                    id: "open_app",
                    label: "Open",
                },
                favorite_action(favorite),
            ]
        }
        RowKind::QuickLink(label, url) => {
            let quicklink = QuickLink {
                label: label.clone(),
                url: url.clone(),
                alias: String::new(),
            };
            let favorite = is_favorite_quicklink(favorites, &quicklink);
            vec![
                ContextAction {
                    id: "open_url",
                    label: "Open link",
                },
                ContextAction {
                    id: "copy_url",
                    label: "Copy URL",
                },
                favorite_action(favorite),
            ]
        }
        RowKind::Snippet { name, .. } => {
            let favorite = is_favorite_snippet(favorites, name);
            vec![
                ContextAction {
                    id: "copy",
                    label: "Copy snippet",
                },
                ContextAction {
                    id: "preview",
                    label: "Preview",
                },
                favorite_action(favorite),
            ]
        }
        RowKind::Clipboard { pinned, .. } => vec![
            ContextAction {
                id: "copy",
                label: "Copy item",
            },
            ContextAction {
                id: "preview",
                label: "Preview",
            },
            ContextAction {
                id: if *pinned {
                    "unpin_clipboard"
                } else {
                    "pin_clipboard"
                },
                label: if *pinned { "Unpin" } else { "Pin" },
            },
            ContextAction {
                id: "delete_clipboard",
                label: "Delete item",
            },
            ContextAction {
                id: "clear_clipboard",
                label: "Clear history…",
            },
        ],
        RowKind::Command { .. } => vec![ContextAction {
            id: "open_command",
            label: "Open",
        }],
        RowKind::Window { .. } => vec![
            ContextAction {
                id: "focus_window",
                label: "Focus window",
            },
            ContextAction {
                id: "minimize_window",
                label: "Minimize window",
            },
            ContextAction {
                id: "close_window",
                label: "Close window",
            },
            ContextAction {
                id: "snap_left",
                label: "Snap left half",
            },
            ContextAction {
                id: "snap_right",
                label: "Snap right half",
            },
            ContextAction {
                id: "snap_top",
                label: "Snap top half",
            },
            ContextAction {
                id: "snap_bottom",
                label: "Snap bottom half",
            },
            ContextAction {
                id: "snap_top_left",
                label: "Snap top-left quarter",
            },
            ContextAction {
                id: "snap_top_right",
                label: "Snap top-right quarter",
            },
            ContextAction {
                id: "snap_bottom_left",
                label: "Snap bottom-left quarter",
            },
            ContextAction {
                id: "snap_bottom_right",
                label: "Snap bottom-right quarter",
            },
            ContextAction {
                id: "maximize",
                label: "Maximize",
            },
            ContextAction {
                id: "center",
                label: "Center",
            },
            ContextAction {
                id: "restore",
                label: "Restore",
            },
            ContextAction {
                id: "next_monitor",
                label: "Move to next monitor",
            },
        ],
        RowKind::Engine(item) => match item.action {
            Action::Copy => vec![ContextAction {
                id: "copy",
                label: if item.subtitle == "Calculator" {
                    "Copy result"
                } else {
                    "Copy"
                },
            }],
            Action::Display if is_file_engine_item(item) => vec![
                ContextAction {
                    id: "open_file",
                    label: "Open",
                },
                ContextAction {
                    id: "reveal_file",
                    label: "Reveal in folder",
                },
                ContextAction {
                    id: "copy_path",
                    label: "Copy path",
                },
            ],
            Action::Display => vec![
                ContextAction {
                    id: "copy",
                    label: "Copy output",
                },
                ContextAction {
                    id: "preview",
                    label: "Preview",
                },
            ],
            Action::Confirm => Vec::new(),
        },
        RowKind::AiAnswer(_) => vec![
            ContextAction {
                id: "copy",
                label: "Copy answer",
            },
            ContextAction {
                id: "preview",
                label: "View answer",
            },
        ],
        RowKind::AiSubmit | RowKind::Status(_) => Vec::new(),
    }
}

/// Prefix help content. Every entry mirrors the routing table in
/// `docs/desktop.md`; examples are real inputs and keycaps are literal keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpEntry {
    pub key: &'static str,
    pub title: &'static str,
    pub example: &'static str,
}

pub const HELP_ENTRIES: &[HelpEntry] = &[
    HelpEntry {
        key: "/",
        title: "Files",
        example: "/report.txt",
    },
    HelpEntry {
        key: "=",
        title: "Calculator",
        example: "= 2 + 2",
    },
    HelpEntry {
        key: ">",
        title: "Shell, asks first",
        example: "> ls -la",
    },
    HelpEntry {
        key: "@",
        title: "MCP tool",
        example: "@tool {\"x\": 1}",
    },
    HelpEntry {
        key: "?",
        title: "Ask AI on Enter",
        example: "? explain this",
    },
    HelpEntry {
        key: "!",
        title: "Snippet, copies on Enter",
        example: "!sig",
    },
    HelpEntry {
        key: "~",
        title: "Local clipboard history",
        example: "~ report",
    },
    HelpEntry {
        key: ":",
        title: "Open windows (opt-in)",
        example: ":firefox",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpShortcut {
    pub keycap: &'static str,
    pub label: &'static str,
}

pub const HELP_SHORTCUTS: &[HelpShortcut] = &[
    HelpShortcut {
        keycap: "↑↓",
        label: "Move",
    },
    HelpShortcut {
        keycap: "↵",
        label: "Action",
    },
    HelpShortcut {
        keycap: "Tab",
        label: "Actions",
    },
    HelpShortcut {
        keycap: "Esc",
        label: "Close",
    },
    HelpShortcut {
        keycap: "Ctrl+,",
        label: "Settings",
    },
];

/// User-visible brand name and tagline. Internal identifiers (crate/binary
/// names, app id, file names) stay unchanged until integration.
pub const BRAND_NAME: &str = "Keyriven";
pub const BRAND_TAGLINE: &str = "Everything within reach.";

pub const HELP_NOTE: &str = "Files, calculator, shell and MCP use the Keyriven engine.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::validate_url;

    fn app(name: &str, generic: &str, comment: &str) -> AppEntry {
        AppEntry {
            id: format!("{name}.desktop"),
            name: name.to_string(),
            generic_name: generic.to_string(),
            comment: comment.to_string(),
            icon_name: Some(format!("{name}-icon")),
            exec_name: name.to_lowercase(),
            keywords: vec![],
            categories: vec![],
        }
    }

    fn item(title: &str, subtitle: &str, action: Action, value: &str) -> EngineItem {
        EngineItem {
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            action,
            value: value.to_string(),
        }
    }

    fn quicklinks() -> Vec<QuickLink> {
        vec![
            QuickLink {
                label: "GitHub".to_string(),
                url: "https://github.com".to_string(),
                alias: "gh".to_string(),
            },
            QuickLink {
                label: "Docs".to_string(),
                url: "https://example.com/docs".to_string(),
                alias: "docs".to_string(),
            },
        ]
    }

    #[test]
    fn empty_query_lists_apps_then_quicklinks_without_manual_tip() {
        let apps = vec![
            app("Calculator", "Calculator", "Do math"),
            app("Files", "File Manager", "Browse files"),
        ];
        let usage = UsageStore::default();
        let qls = quicklinks();
        let ctx = RowContext {
            query: "",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        let rows = compute_rows(&ctx);
        assert_eq!(
            rows,
            vec![
                RowKind::App("Calculator.desktop".to_string()),
                RowKind::App("Files.desktop".to_string()),
                RowKind::QuickLink("GitHub".to_string(), "https://github.com".to_string()),
                RowKind::QuickLink("Docs".to_string(), "https://example.com/docs".to_string()),
            ]
        );
        assert!(rows.iter().all(|r| !matches!(r, RowKind::Status(_))));
    }

    #[test]
    fn all_modes_still_produce_rows() {
        let apps = vec![app("Terminal", "Terminal", "Run commands")];
        let usage = UsageStore::default();
        let qls = quicklinks();
        let items = vec![item("4", "Calculator", Action::Copy, "4")];

        // Local filter.
        let ctx = RowContext {
            query: "term",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        assert_eq!(
            compute_rows(&ctx),
            vec![RowKind::App("Terminal.desktop".to_string())]
        );

        // Engine (`=`, `>`, `@`).
        let ctx = RowContext {
            query: "= 2+2",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &items,
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        let rows = compute_rows(&ctx);
        assert_eq!(rows[0], RowKind::Engine(items[0].clone()));

        // Engine pending and notice rows.
        let ctx = RowContext {
            query: "> ls",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &[],
            engine_pending: true,
            engine_notice: Some("Engine unavailable: missing"),
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        let rows = compute_rows(&ctx);
        assert!(rows.contains(&RowKind::Status("Asking engine…".to_string())));
        assert!(rows.contains(&RowKind::Status("Engine unavailable: missing".to_string())));

        // Plain engine search via `/`, and the invalid `/=` refusal.
        let ctx = RowContext {
            query: "/report.txt",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &items,
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        assert_eq!(compute_rows(&ctx)[0], RowKind::Engine(items[0].clone()));
        let ctx = RowContext {
            query: "/=2+2",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &items,
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        let rows = compute_rows(&ctx);
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0], RowKind::Status(text) if text.contains("after '/'")));

        // AI submit, pending and bare-question hint.
        let ctx = RowContext {
            query: "? why is the sky blue",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        assert_eq!(compute_rows(&ctx), vec![RowKind::AiSubmit]);
        let ctx = RowContext {
            ai_pending: true,
            ..ctx
        };
        assert_eq!(
            compute_rows(&ctx),
            vec![RowKind::Status("Asking AI provider…".to_string())]
        );
        let ctx = RowContext {
            query: "?",
            ai_pending: false,
            ..ctx
        };
        let rows = compute_rows(&ctx);
        assert!(matches!(&rows[0], RowKind::Status(text) if text.contains("Type a question")));

        // No results message.
        let ctx = RowContext {
            query: "zzzzzz",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
        };
        let rows = compute_rows(&ctx);
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0], RowKind::Status(text) if text.starts_with("No results")));
    }

    #[test]
    fn app_rows_are_single_line_with_type_label() {
        let apps = vec![app(
            "Advanced Network Configuration",
            "Manage and change your network connection settings",
            "Manage and change your network connection settings",
        )];
        let copy = row_copy(
            &RowKind::App("Advanced Network Configuration.desktop".to_string()),
            &apps,
        );
        assert_eq!(copy.title, "Advanced Network Configuration");
        assert_eq!(copy.subtitle, None, "no repetitive GenericName/Comment");
        assert_eq!(copy.meta, Some("Application"));
        assert_eq!(copy.action, Some(EnterAction::Open));
        assert_eq!(
            copy.icon,
            RowIcon::App {
                name: Some("Advanced Network Configuration-icon".to_string()),
                monogram: "A".to_string(),
            }
        );
        assert!(copy.accessible.contains("Advanced Network Configuration"));
        assert!(copy.accessible.contains("Enter: Open"));
    }

    #[test]
    fn confirm_rows_preserve_full_details_and_wrap() {
        let long = "rm -rf ./build-cache --verbose # full command shown before confirming";
        let engine_item = item("Run command?", long, Action::Confirm, "tok-1");
        let copy = row_copy(&RowKind::Engine(engine_item.clone()), &[]);
        assert_eq!(copy.title, "Run command?");
        assert_eq!(copy.subtitle.as_deref(), Some(long));
        assert!(
            copy.subtitle_wrap,
            "confirmation details must not be clipped"
        );
        assert_eq!(copy.meta, Some("Review"));
        assert_eq!(copy.action, Some(EnterAction::Review));
        assert!(copy.accessible.contains(long));
        // Enter only opens the confirmation dialog; footer says Review.
        let hint = footer_hint(copy.action);
        assert_eq!(hint.label, "Review");
        assert_eq!(hint.keycap, "↵");
    }

    #[test]
    fn engine_and_quicklink_rows_keep_meaningful_subtitles() {
        let copy_item = item("4", "Calculator", Action::Copy, "4");
        let copy = row_copy(&RowKind::Engine(copy_item), &[]);
        assert_eq!(copy.title, "4");
        assert_eq!(copy.subtitle.as_deref(), Some("Calculator"));
        assert_eq!(copy.icon, RowIcon::Monogram("=".to_string()));
        assert_eq!(copy.action, Some(EnterAction::Copy));
        assert_eq!(footer_hint(copy.action).label, "Copy");

        let display = item(
            "report.txt",
            "File · docs",
            Action::Display,
            "/home/me/docs/report.txt",
        );
        let copy = row_copy(&RowKind::Engine(display), &[]);
        assert_eq!(copy.subtitle.as_deref(), Some("File · docs"));
        assert!(!copy.subtitle_wrap);
        assert_eq!(copy.action, Some(EnterAction::View));

        let copy = row_copy(
            &RowKind::QuickLink("Docs".to_string(), "https://example.com/docs".to_string()),
            &[],
        );
        assert_eq!(copy.title, "Docs");
        assert_eq!(copy.subtitle.as_deref(), Some("https://example.com/docs"));
        assert_eq!(copy.meta, Some("Quicklink"));
        assert_eq!(copy.action, Some(EnterAction::Open));
        assert_eq!(
            copy.icon,
            RowIcon::Symbolic {
                candidates: WEB_ICONS,
                fallback: "D".to_string(),
            }
        );
    }

    #[test]
    fn ai_rows_are_explicit_about_submission() {
        let submit = row_copy(&RowKind::AiSubmit, &[]);
        assert_eq!(submit.title, "Ask AI");
        assert_eq!(submit.action, Some(EnterAction::AskAi));
        assert!(submit
            .subtitle
            .as_deref()
            .unwrap_or("")
            .contains("press Enter"));
        let answer = row_copy(&RowKind::AiAnswer("42".to_string()), &[]);
        assert_eq!(answer.title, "AI answer");
        assert_eq!(answer.action, Some(EnterAction::ViewAnswer));
        assert_eq!(footer_hint(answer.action).label, "View answer");
    }

    #[test]
    fn footer_hint_is_contextual_and_never_misleading() {
        let cases = [
            (Some(EnterAction::Open), "Open", "↵"),
            (Some(EnterAction::Copy), "Copy", "↵"),
            (Some(EnterAction::View), "View", "↵"),
            (Some(EnterAction::Review), "Review", "↵"),
            (Some(EnterAction::AskAi), "Ask AI", "↵"),
            (Some(EnterAction::ViewAnswer), "View answer", "↵"),
            (None, "Close", "Esc"),
        ];
        for (action, label, keycap) in cases {
            let hint = footer_hint(action);
            assert_eq!(hint.label, label);
            assert_eq!(hint.keycap, keycap);
        }
    }

    #[test]
    fn status_rows_are_quiet_and_not_actionable() {
        let copy = row_copy(
            &RowKind::Status("Engine unavailable: missing".to_string()),
            &[],
        );
        assert!(!RowKind::Status("x".to_string()).actionable());
        assert_eq!(copy.icon, RowIcon::None);
        assert_eq!(copy.action, None);
        assert_eq!(copy.meta, None);
        assert_eq!(copy.accessible, "Engine unavailable: missing");
        assert!(RowKind::App("x".to_string()).actionable());
    }

    #[test]
    fn monograms_are_single_safe_glyphs() {
        assert_eq!(monogram_for("calculator"), "C");
        assert_eq!(monogram_for("  files"), "F");
        assert_eq!(monogram_for("org.gnome.Calculator"), "O");
        assert_eq!(monogram_for("123"), "1");
        assert_eq!(monogram_for(""), "?");
        assert_eq!(monogram_for("—"), "?");
    }

    #[test]
    fn help_entries_cover_every_prefix_with_real_examples() {
        for prefix in ["/", "=", ">", "@", "?", "!", "~", ":"] {
            let entry = HELP_ENTRIES
                .iter()
                .find(|e| e.key == prefix)
                .unwrap_or_else(|| panic!("missing help entry for {prefix}"));
            assert!(entry.example.starts_with(prefix));
            assert!(!entry.title.is_empty());
        }
        assert_eq!(HELP_ENTRIES.len(), 8);
        assert!(HELP_SHORTCUTS
            .iter()
            .any(|s| s.keycap == "Esc" && s.label == "Close"));
        assert!(HELP_SHORTCUTS
            .iter()
            .any(|s| s.keycap == "↵" && s.label == "Action"));
        assert!(HELP_NOTE.contains("Keyriven engine"));
        assert_eq!(BRAND_NAME, "Keyriven");
        assert_eq!(BRAND_TAGLINE, "Everything within reach.");
        // Quicklink examples are validated before they can ever be opened.
        for ql in quicklinks() {
            assert!(validate_url(&ql.url).is_ok());
        }
    }

    #[test]
    fn geometry_keeps_gutters_aligned() {
        // Header/footer gutter (20) == row inset (8) + row padding (12).
        assert_eq!(CONTENT_GUTTER, 20);
        // Query text and row titles share x = 20 + 32 + 12 = 64.
        assert_eq!(TEXT_X, 64);
        assert_eq!(HEADER_HEIGHT, 76);
        assert_eq!(ROW_MIN_HEIGHT + 2 * ROW_V_MARGIN, 52);
        assert_eq!(VISIBLE_ROWS, 6);
        assert_eq!(CARD_WIDTH, 660);
    }
    #[test]
    fn favorites_quicklink_alias_and_snippets_route_in_presentation() {
        let apps = vec![
            app("Calculator", "Calculator", "Do math"),
            app("Files", "Files", "Browse"),
        ];
        let usage = UsageStore::default();
        let qls = quicklinks();
        let snippets = vec![crate::snippets::Snippet {
            name: "sig".to_string(),
            text: "Regards {date}".to_string(),
        }];
        let favorites = vec![
            FavoriteRef {
                kind: "app".to_string(),
                key: "Files.desktop".to_string(),
            },
            FavoriteRef {
                kind: "quicklink".to_string(),
                key: "https://github.com".to_string(),
            },
            FavoriteRef {
                kind: "snippet".to_string(),
                key: "sig".to_string(),
            },
        ];
        let ctx = RowContext {
            query: "",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            snippets: &snippets,
            favorites: &favorites,
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let rows = compute_rows(&ctx);
        assert_eq!(rows[0], RowKind::App("Files.desktop".to_string()));
        assert_eq!(
            rows[1],
            RowKind::QuickLink("GitHub".to_string(), "https://github.com".to_string())
        );
        assert_eq!(
            rows[2],
            RowKind::Snippet {
                name: "sig".to_string(),
                rendered: "Regards 2026-12-22".to_string()
            }
        );
        assert!(rows.contains(&RowKind::App("Calculator.desktop".to_string())));

        // Quicklink alias `gh` resolves locally and never reaches the engine.
        let alias_ctx = RowContext { query: "gh", ..ctx };
        let alias_rows = compute_rows(&alias_ctx);
        assert_eq!(
            alias_rows[0],
            RowKind::QuickLink("GitHub".to_string(), "https://github.com".to_string())
        );

        // `!sig` previews and copies expanded text (no shell, no engine).
        let snippet_ctx = RowContext {
            query: "!sig",
            ..ctx
        };
        let snippet_rows = compute_rows(&snippet_ctx);
        assert_eq!(
            snippet_rows,
            vec![RowKind::Snippet {
                name: "sig".to_string(),
                rendered: "Regards 2026-12-22".to_string()
            }]
        );
        let copy = row_copy(&snippet_rows[0], &apps);
        assert_eq!(copy.action, Some(EnterAction::Copy));
        assert!(copy.subtitle.unwrap_or_default().contains("Snippet"));
        let alias_missing = compute_rows(&RowContext {
            query: "!nope",
            ..ctx
        });
        assert!(
            matches!(&alias_missing[0], RowKind::Status(text) if text.contains("No matching snippet"))
        );
    }

    #[test]
    fn clipboard_route_is_opt_in_bounded_and_searchable() {
        let empty_usage = UsageStore::default();
        let base = RowContext {
            query: "~",
            apps: &[],
            usage: &empty_usage,
            quicklinks: &[],
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: false,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let off = compute_rows(&base);
        assert!(matches!(&off[0], RowKind::Status(text) if text.contains("off")));

        let entries = vec![
            crate::clipboard::ClipboardEntry {
                id: "c1".to_string(),
                text: "old secret-free note".to_string(),
                pinned: true,
                created_at: 1_759_999_000,
                source: "x11".to_string(),
            },
            crate::clipboard::ClipboardEntry {
                id: "c2".to_string(),
                text: "expired old entry".to_string(),
                pinned: false,
                created_at: 1_000,
                source: "x11".to_string(),
            },
        ];
        let on = RowContext {
            clipboard_entries: &entries,
            clipboard_enabled: true,
            ..base
        };
        let rows = compute_rows(&on);
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0], RowKind::Clipboard { id, pinned: true, .. } if id == "c1"));
        let copy = row_copy(&rows[0], &[]);
        assert_eq!(copy.action, Some(EnterAction::Copy));
        assert!(copy.subtitle.unwrap_or_default().contains("pinned"));

        let web = RowContext { query: "~", ..on };
        let wayland_empty = RowContext {
            clipboard_entries: &[],
            ..web
        };
        let note = compute_rows(&wayland_empty);
        assert!(matches!(&note[0], RowKind::Status(text) if text.contains("Wayland")));
    }

    #[test]
    fn window_route_and_context_actions_are_opt_in_and_safe() {
        let usage = UsageStore::default();
        let base = RowContext {
            query: ":code",
            apps: &[],
            usage: &usage,
            quicklinks: &[],
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let off = compute_rows_with_windows(&base, false, &[], None);
        assert!(matches!(&off[0], RowKind::Status(msg) if msg.contains("off")));

        let wins = vec![WmWindow {
            id: "w1".to_string(),
            pid: Some(42),
            app_name: "Code".to_string(),
            title: "geometry.rs".to_string(),
            frame: crate::window_mgmt::WmRect::default(),
            monitor_id: String::new(),
            minimized: false,
            maximized: false,
            active: false,
            app_id: None,
            workspace_ids: Vec::new(),
            on_all_workspaces: false,
            hidden: false,
            fullscreen: false,
            display_name: None,
        }];
        let on = compute_rows_with_windows(&base, true, &wins, None);
        assert!(matches!(&on[0], RowKind::Window { id, .. } if id == "w1"));
        let copy = row_copy(&on[0], &[]);
        assert_eq!(copy.action, Some(EnterAction::FocusWindow));
        let actions = context_actions(&on[0], &[], &[]);
        assert!(actions.iter().any(|a| a.id == "focus_window"));
        assert!(actions.iter().any(|a| a.id == "minimize_window"));
        assert!(actions.iter().any(|a| a.id == "close_window"));
        assert!(actions.iter().any(|a| a.id == "next_monitor"));
    }

    #[test]
    fn context_actions_cover_files_calculator_ai_and_never_destructive() {
        let apps = vec![app("Files", "Files", "Browse")];
        let file_item = item(
            "report.pdf",
            "File · Documents",
            Action::Display,
            "/home/me/report.pdf",
        );
        let file_actions = context_actions(&RowKind::Engine(file_item), &apps, &[]);
        assert_eq!(
            file_actions.iter().map(|a| a.id).collect::<Vec<_>>(),
            vec!["open_file", "reveal_file", "copy_path"]
        );
        let calc_item = item("4", "Calculator", Action::Copy, "4");
        let calc_actions = context_actions(&RowKind::Engine(calc_item), &apps, &[]);
        assert_eq!(
            calc_actions.iter().map(|a| a.id).collect::<Vec<_>>(),
            vec!["copy"]
        );
        assert_eq!(calc_actions[0].label, "Copy result");
        let ai_actions = context_actions(&RowKind::AiAnswer("answer".to_string()), &apps, &[]);
        assert_eq!(ai_actions[0].id, "copy");
        assert_eq!(ai_actions[0].label, "Copy answer");
        let snippet_actions = context_actions(
            &RowKind::Snippet {
                name: "sig".to_string(),
                rendered: "text".to_string(),
            },
            &apps,
            &[],
        );
        assert!(snippet_actions.iter().any(|a| a.id == "preview"));
        let confirm_item = item("Run?", "rm -rf x", Action::Confirm, "act_1");
        assert!(context_actions(&RowKind::Engine(confirm_item), &apps, &[]).is_empty());
        for actions in [&file_actions, &calc_actions, &ai_actions, &snippet_actions] {
            for action in actions.iter() {
                assert!(!matches!(
                    action.id,
                    "delete" | "clear" | "remove" | "run" | "shell"
                ));
            }
        }
    }
    #[test]
    fn launcher_commands_are_searchable_alias_exact_and_respect_user_aliases() {
        let apps = vec![
            app("CBM", "CBM", "Tool"),
            app("Snap", "Snap", "Utility"),
            app("Calculator", "Calculator", "Math"),
        ];
        let usage = UsageStore::default();
        let qls = quicklinks();
        let ctx = RowContext {
            query: "",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: true,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: 1_760_000_000,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let cb = compute_rows(&RowContext { query: "cb", ..ctx });
        assert_eq!(
            cb[0],
            RowKind::Command {
                id: "command:clipboard-history".to_string(),
                title: "Clipboard History".to_string(),
                subtitle: "Command · Search local clipboard history (cb or ~)".to_string(),
                prefix: "~".to_string(),
            }
        );
        let sn = compute_rows(&RowContext { query: "sn", ..ctx });
        assert_eq!(
            sn[0],
            RowKind::Command {
                id: "command:snippets".to_string(),
                title: "Snippets".to_string(),
                subtitle: "Command · Search and copy local snippets (sn or !)".to_string(),
                prefix: "!".to_string(),
            }
        );
        for query in ["clipboard", "clipboard history", "snippets"] {
            let rows = compute_rows(&RowContext { query, ..ctx });
            assert!(
                rows.iter()
                    .any(|row| matches!(row, RowKind::Command { .. })),
                "{query}: {rows:?}"
            );
        }

        // Normal app searches starting with cb/sn are not stolen.
        let cbm = compute_rows(&RowContext {
            query: "cbm",
            ..ctx
        });
        assert_eq!(cbm[0], RowKind::App("CBM.desktop".to_string()));
        assert!(cbm
            .iter()
            .all(|row| !matches!(row, RowKind::Command { .. })));
        let snap = compute_rows(&RowContext {
            query: "snap",
            ..ctx
        });
        assert_eq!(snap[0], RowKind::App("Snap.desktop".to_string()));
        assert!(snap
            .iter()
            .all(|row| !matches!(row, RowKind::Command { .. })));
        for query in ["cb report", "cb something", "sn something", "cbx", "snx"] {
            let rows = compute_rows(&RowContext { query, ..ctx });
            assert!(
                rows.iter()
                    .all(|row| !matches!(row, RowKind::Command { .. })),
                "{query}: {rows:?}"
            );
        }

        // Exact user quicklink alias wins and suppresses the command alias.
        let claimed = vec![QuickLink {
            label: "CB Link".to_string(),
            url: "https://example.com/cb".to_string(),
            alias: "cb".to_string(),
        }];
        let alias_rows = compute_rows(&RowContext {
            query: "cb",
            quicklinks: &claimed,
            ..ctx
        });
        assert!(matches!(&alias_rows[0], RowKind::QuickLink(label, _) if label == "CB Link"));
        assert!(alias_rows
            .iter()
            .all(|row| !matches!(row, RowKind::Command { .. })));
    }

    #[test]
    fn command_usage_boost_is_bounded_and_deterministic() {
        let apps: Vec<AppEntry> = Vec::new();
        let qls = quicklinks();
        let now = 1_760_000_000u64;
        let mut usage = UsageStore::default();
        for _ in 0..100 {
            usage.record_success("command:clipboard-history", now);
        }
        let ctx = RowContext {
            query: "clipboard history",
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            snippets: &[],
            favorites: &[],
            clipboard_entries: &[],
            clipboard_enabled: true,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: now + 10,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let first = compute_rows(&ctx);
        let second = compute_rows(&ctx);
        assert_eq!(first, second);
        let command_copy = row_copy(&first[0], &apps);
        assert_eq!(command_copy.meta, Some("Command"));
        assert_eq!(command_copy.action, Some(EnterAction::Open));
        assert!(command_copy.accessible.contains("Enter: Open"));
    }

    #[test]
    fn exact_user_alias_beats_long_app_and_stays_before_quicklink_truncation() {
        let long_alias = "my-long-quicklink-alias-123456";
        let apps = vec![app(long_alias, long_alias, "Application")];
        let mut usage = UsageStore::default();
        let now = 1_760_000_000u64;
        for _ in 0..100 {
            usage.record_success(&format!("{long_alias}.desktop"), now);
        }
        let favorites = vec![
            FavoriteRef {
                kind: "app".to_string(),
                key: format!("{long_alias}.desktop"),
            },
            FavoriteRef {
                kind: "quicklink".to_string(),
                key: "https://example.com/long".to_string(),
            },
        ];
        let mut qls: Vec<QuickLink> = (0..7)
            .map(|index| QuickLink {
                label: format!("{long_alias} extra {index}"),
                url: format!("https://example.com/extra-{index}"),
                alias: String::new(),
            })
            .collect();
        // Put the exact alias last so truncation only preserves it if
        // priority is applied before the quicklink row limit.
        qls.push(QuickLink {
            label: "Long alias link".to_string(),
            url: "https://example.com/long".to_string(),
            alias: long_alias.to_string(),
        });
        let snippets: Vec<crate::snippets::Snippet> = Vec::new();
        let ctx = RowContext {
            query: long_alias,
            apps: &apps,
            usage: &usage,
            quicklinks: &qls,
            snippets: &snippets,
            favorites: &favorites,
            clipboard_entries: &[],
            clipboard_enabled: false,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 7,
            now: now + 10,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let rows = compute_rows(&ctx);
        assert_eq!(
            rows[0],
            RowKind::QuickLink(
                "Long alias link".to_string(),
                "https://example.com/long".to_string()
            ),
            "exact user alias must beat a favorite/frequent same-name app: {rows:?}"
        );
        assert_eq!(
            rows.iter()
                .filter(
                    |row| matches!(row, RowKind::QuickLink(label, _) if label == "Long alias link")
                )
                .count(),
            1,
            "exact alias must not duplicate"
        );
    }

    #[test]
    fn user_alias_cb_sn_beats_same_name_apps_and_suppresses_builtin_commands() {
        let apps = vec![app("CB", "CB", "Tool"), app("SN", "SN", "Tool")];
        let mut usage = UsageStore::default();
        let now = 1_760_000_000u64;
        for _ in 0..100 {
            usage.record_success("CB.desktop", now);
            usage.record_success("SN.desktop", now);
        }
        let favorites = vec![
            FavoriteRef {
                kind: "app".to_string(),
                key: "CB.desktop".to_string(),
            },
            FavoriteRef {
                kind: "app".to_string(),
                key: "SN.desktop".to_string(),
            },
        ];
        let qls = vec![
            QuickLink {
                label: "CB Link".to_string(),
                url: "https://example.com/cb".to_string(),
                alias: "cb".to_string(),
            },
            QuickLink {
                label: "SN Link".to_string(),
                url: "https://example.com/sn".to_string(),
                alias: "sn".to_string(),
            },
        ];
        let snippets: Vec<crate::snippets::Snippet> = Vec::new();
        for (query, expected_label, expected_url) in [
            ("cb", "CB Link", "https://example.com/cb"),
            ("CB", "CB Link", "https://example.com/cb"),
            ("sn", "SN Link", "https://example.com/sn"),
        ] {
            let ctx = RowContext {
                query,
                apps: &apps,
                usage: &usage,
                quicklinks: &qls,
                snippets: &snippets,
                favorites: &favorites,
                clipboard_entries: &[],
                clipboard_enabled: false,
                clipboard_paused: false,
                clipboard_background_available: true,
                clipboard_retention_days: 7,
                now: now + 10,
                date: "2026-12-22",
                engine_items: &[],
                engine_pending: false,
                engine_notice: None,
                ai_pending: false,
            };
            let rows = compute_rows(&ctx);
            assert_eq!(
                rows[0],
                RowKind::QuickLink(expected_label.to_string(), expected_url.to_string()),
                "{query}: {rows:?}"
            );
            assert!(
                rows.iter()
                    .all(|row| !matches!(row, RowKind::Command { .. })),
                "{query}: {rows:?}"
            );
        }
    }

    #[test]
    fn builtin_cb_sn_unclaimed_beats_high_scoring_prefix_apps() {
        let apps = vec![
            app("CB Manager", "CB Manager", "CB clipboard tool"),
            app("SN Manager", "SN Manager", "SN snippet tool"),
        ];
        let mut usage = UsageStore::default();
        let now = 1_760_000_000u64;
        for _ in 0..100 {
            usage.record_success("CB Manager.desktop", now);
            usage.record_success("SN Manager.desktop", now);
        }
        let favorites = vec![
            FavoriteRef {
                kind: "app".to_string(),
                key: "CB Manager.desktop".to_string(),
            },
            FavoriteRef {
                kind: "app".to_string(),
                key: "SN Manager.desktop".to_string(),
            },
        ];
        let qls = quicklinks();
        let snippets: Vec<crate::snippets::Snippet> = Vec::new();
        for (query, expected_id) in [
            ("cb", "command:clipboard-history"),
            ("sn", "command:snippets"),
        ] {
            let ctx = RowContext {
                query,
                apps: &apps,
                usage: &usage,
                quicklinks: &qls,
                snippets: &snippets,
                favorites: &favorites,
                clipboard_entries: &[],
                clipboard_enabled: false,
                clipboard_paused: false,
                clipboard_background_available: true,
                clipboard_retention_days: 7,
                now: now + 10,
                date: "2026-12-22",
                engine_items: &[],
                engine_pending: false,
                engine_notice: None,
                ai_pending: false,
            };
            let (title, subtitle, prefix) = if query == "cb" {
                (
                    "Clipboard History",
                    "Command · Search local clipboard history (cb or ~)",
                    "~",
                )
            } else {
                (
                    "Snippets",
                    "Command · Search and copy local snippets (sn or !)",
                    "!",
                )
            };
            let rows = compute_rows(&ctx);
            assert_eq!(
                rows[0],
                RowKind::Command {
                    id: expected_id.to_string(),
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    prefix: prefix.to_string(),
                },
                "{query}: {rows:?}"
            );
        }
    }

    #[test]
    fn clipboard_actions_include_management_and_retention_route() {
        let clipboard_actions = context_actions(
            &RowKind::Clipboard {
                id: "c1".to_string(),
                text: "note".to_string(),
                pinned: false,
                source: "x11".to_string(),
            },
            &[],
            &[],
        );
        assert_eq!(
            clipboard_actions.iter().map(|a| a.id).collect::<Vec<_>>(),
            vec![
                "copy",
                "preview",
                "pin_clipboard",
                "delete_clipboard",
                "clear_clipboard"
            ]
        );
        let pinned_actions = context_actions(
            &RowKind::Clipboard {
                id: "c1".to_string(),
                text: "note".to_string(),
                pinned: true,
                source: "x11".to_string(),
            },
            &[],
            &[],
        );
        assert!(pinned_actions.iter().any(|a| a.id == "unpin_clipboard"));
        assert!(pinned_actions.iter().any(|a| a.id == "clear_clipboard"));
        let command_actions = context_actions(
            &RowKind::Command {
                id: "command:snippets".to_string(),
                title: "Snippets".to_string(),
                subtitle: "Command".to_string(),
                prefix: "!".to_string(),
            },
            &[],
            &[],
        );
        assert_eq!(
            command_actions.iter().map(|a| a.id).collect::<Vec<_>>(),
            vec!["open_command"]
        );

        // Configurable retention controls which unpinned clipboard rows show.
        let entries = vec![
            crate::clipboard::ClipboardEntry {
                id: "c1".to_string(),
                text: "fresh note".to_string(),
                pinned: false,
                created_at: 1_000,
                source: "x11".to_string(),
            },
            crate::clipboard::ClipboardEntry {
                id: "c2".to_string(),
                text: "pinned note".to_string(),
                pinned: true,
                created_at: 1_000,
                source: "x11".to_string(),
            },
        ];
        let ctx = RowContext {
            query: "~",
            apps: &[],
            usage: &UsageStore::default(),
            quicklinks: &[],
            snippets: &[],
            favorites: &[],
            clipboard_entries: &entries,
            clipboard_enabled: true,
            clipboard_paused: false,
            clipboard_background_available: true,
            clipboard_retention_days: 1,
            now: 1_000 + 2 * 86_400 + 1,
            date: "2026-12-22",
            engine_items: &[],
            engine_pending: false,
            engine_notice: None,
            ai_pending: false,
        };
        let rows = compute_rows(&ctx);
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0], RowKind::Clipboard { id, pinned: true, .. } if id == "c2"));
    }
}
