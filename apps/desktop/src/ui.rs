//! GTK4 window: single-instance toggle launcher.
//!
//! `GtkApplication` makes the app single-instance, so launching `keyriven`
//! again (e.g. from the configured global toggle shortcut) forwards an
//! `activate` to the running instance, which toggles the window.
//!
//! The palette is built from plain GTK4 widgets (no libadwaita dependency)
//! and styled with a `CssProvider`. Design tokens and the stylesheet live in
//! `theme.rs`; row/footer/help copy lives in `present.rs`. This module wires
//! widgets, keyboard handling, engine/AI polling and existing dialogs.

use crate::ai::{self, AiConfig, AiTracker};
use crate::autostart::{resolve_from_env, AutostartOutcome, Executable};
use crate::catalog::{launch_app, load_apps, AppEntry};
use crate::clipboard::{self, ClipboardStore};
use crate::engine::{Action, EngineClient, EngineEvent, EngineItem, PendingKind};
use crate::first_run::{
    apply_autostart_choice, apply_shortcut_choice, current_shortcut_status, mark_welcome_done,
    preferred_availability, reconcile_after_launch, run_first_launch, stored_shortcut_label,
    welcome_outcome, SessionContext,
};
use crate::present::{
    self, context_actions, favorite_target, footer_hint, is_file_engine_item, row_copy,
    ContextAction, RowContext, RowCopy, RowIcon, RowKind, CARD_WIDTH, CONTENT_GUTTER,
    FOOTER_HEIGHT, HEADER_HEIGHT, ICON_BOX, VISIBLE_ROWS,
};
use crate::search::{ai_question, engine_query};
use crate::settings::{
    Accent, ColorScheme, FavoriteRef, Settings, MAX_CLIPBOARD_RETENTION_DAYS,
    MIN_CLIPBOARD_RETENTION_DAYS,
};
use crate::shortcut::{Chord, ConflictState, ProcessGSettings, SetupOutcome};
use crate::snippets::{parse_snippet_line, snippet_to_line, today_date};
use crate::theme::{self, PaletteMode};
use crate::usage::{load_usage, save_usage, UsageStore};
use crate::window_mgmt::{
    self, collect_system_occupied, sync_gnome_wm_shortcuts, WmClient, WmSettings,
    WmSwitcherDecision, WmWindow,
};
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const APP_ID: &str = "io.github.prakhar-1005.keyriven";
/// Transparent margin inside the window used for the card's soft shadow.
const SHADOW_MARGIN: i32 = 16;
const WINDOW_WIDTH: i32 = CARD_WIDTH + 2 * SHADOW_MARGIN;

struct Launcher {
    window: gtk4::ApplicationWindow,
    card: gtk4::Box,
    entry: gtk4::Entry,
    search_icon: gtk4::Image,
    list: gtk4::ListBox,
    scroller: gtk4::ScrolledWindow,
    detail: gtk4::Box,
    detail_text: gtk4::TextView,
    status: gtk4::Label,
    help_btn: gtk4::Button,
    help_popover: gtk4::Popover,
    actions_popover: gtk4::Popover,
    actions_box: gtk4::Box,
    context_open: bool,
    context_kind: Option<RowKind>,
    context_actions: Vec<ContextAction>,
    context_index: usize,
    context_buttons: Vec<gtk4::Button>,
    footer_action: gtk4::Label,
    footer_keycap: gtk4::Label,
    css: gtk4::CssProvider,
    icon_theme: gtk4::IconTheme,

    apps: Vec<AppEntry>,
    settings: Settings,
    usage: UsageStore,
    clipboard: ClipboardStore,
    clipboard_background_available: bool,
    system_dark: bool,

    rows: Vec<RowKind>,
    engine: Rc<EngineClient>,
    engine_items: Vec<EngineItem>,
    // Engine request id + start time + kind (the deadline depends on the
    // kind: a confirmed `run` legitimately takes far longer than a `search`).
    pending: Option<(u64, Instant, PendingKind)>,
    engine_notice: Option<String>,
    debounce: Option<glib::SourceId>,
    ai_tx: Sender<(u64, Result<String, String>)>,
    ai_rx: Receiver<(u64, Result<String, String>)>,
    ai_tracker: AiTracker,
    open_dialogs: usize,
    help_open: bool,
    session: SessionContext,
    executable: Executable,
    wm: WmClient,
    wm_enabled: bool,
    wm_windows: Vec<WmWindow>,
    wm_notice: Option<String>,
}

pub fn run() -> ExitCode {
    let mut raw_args = std::env::args();
    let program = raw_args.next().unwrap_or_else(|| "keyriven".to_string());
    let args: Vec<String> = raw_args.collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: keyriven [--autostart|--hidden|--wm-switch|--wm-switch-prev|--wm-action <action>]\n\n\
Keyriven keyboard-first launcher. On the first normal Ubuntu GNOME launch it\n\
configures a free global toggle shortcut and login autostart. Use Settings\n\
(Ctrl+,) to change the shortcut, opt out of starting on login, or enable\n\
optional window management.\n\n\
--autostart, --hidden     Start hidden for the login autostart entry (no setup)\n\
--wm-action <action>      Run one window action (focus/minimize/close/snap_*/maximize/center/restore/next_monitor)\n\
--wm-switch               Open the opt-in MRU window switcher\n\
--wm-switch-prev          Open the opt-in MRU window switcher in reverse\n\
Environment: KEYRIVEN_SKIP_FIRST_RUN_SETUP=1 disables automatic setup.\n\
Only Ubuntu GNOME is supported for global shortcut setup."
        );
        return ExitCode::SUCCESS;
    }
    if let Some(idx) = args.iter().position(|a| a == "--wm-action") {
        let Some(action) = args.get(idx + 1) else {
            eprintln!("error: --wm-action requires an action name");
            return ExitCode::from(2);
        };
        let window_id = args
            .windows(2)
            .find(|pair| pair[0] == "--window-id")
            .map(|pair| pair[1].as_str());
        return match window_mgmt::run_action_cli(action, window_id) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("keyriven: {err}");
                ExitCode::FAILURE
            }
        };
    }
    if args
        .iter()
        .any(|a| a == "--wm-switch" || a == "--wm-switch-prev")
    {
        let reverse = args.iter().any(|a| a == "--wm-switch-prev");
        return run_wm_switcher_app(program, reverse);
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("keyriven {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let hidden_launch = args.iter().any(|a| a == "--autostart" || a == "--hidden");
    let app = gtk4::Application::new(Some(APP_ID), gio::ApplicationFlags::empty());
    let state: Rc<RefCell<Option<Rc<RefCell<Launcher>>>>> = Rc::new(RefCell::new(None));
    let hold_guard: Rc<RefCell<Option<gio::ApplicationHoldGuard>>> = Rc::new(RefCell::new(None));
    let app_ref = app.clone();
    app.connect_activate(move |_| {
        let existing = state.borrow().clone();
        match existing {
            None => {
                let launcher = build_launcher(&app_ref, hidden_launch);
                *state.borrow_mut() = Some(launcher.clone());
                if hidden_launch {
                    // `--autostart` keeps the single instance alive hidden so
                    // the global shortcut activates instantly at login.
                    *hold_guard.borrow_mut() = Some(app_ref.hold());
                } else {
                    show_launcher(&launcher);
                    maybe_show_first_run(&launcher);
                }
            }
            Some(launcher) => {
                // Any later activation (for example the global shortcut
                // launching `keyriven` while the hidden --autostart instance
                // is running) toggles the window open/closed.
                let visible = launcher.borrow().window.is_visible();
                if visible {
                    hide_launcher(&launcher);
                } else {
                    show_launcher(&launcher);
                }
            }
        }
    });
    app.run_with_args(&[program]).into()
}

fn build_launcher(app: &gtk4::Application, hidden_launch: bool) -> Rc<RefCell<Launcher>> {
    let (settings, _warnings) = Settings::load();
    let window = gtk4::ApplicationWindow::new(app);
    window.set_title(Some("Keyriven"));
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_default_size(WINDOW_WIDTH, -1);
    window.add_css_class("keyriven-window");

    let display = gtk4::prelude::RootExt::display(&window);
    let icon_theme = gtk4::IconTheme::for_display(&display);
    let gtk_settings = gtk4::Settings::for_display(&display);
    let system_dark = detect_system_dark(&gtk_settings);

    // --- search row: [search icon | query | help | settings] 64px ----------
    let search_icon = match resolve_symbolic(
        &icon_theme,
        &["system-search-symbolic", "edit-find-symbolic"],
    ) {
        Some(name) => {
            let img = gtk4::Image::from_icon_name(&name);
            img.set_pixel_size(18);
            img
        }
        None => gtk4::Image::new(),
    };
    search_icon.add_css_class("keyriven-search-icon");
    search_icon.set_accessible_role(gtk4::AccessibleRole::Presentation);
    search_icon.set_halign(gtk4::Align::Center);
    search_icon.set_valign(gtk4::Align::Center);
    search_icon.set_can_target(false);
    // 32px icon column aligned with the result icons; the overlay keeps the
    // glyph centered without marking the column as horizontally expanding.
    let search_icon_box = gtk4::Overlay::new();
    search_icon_box.set_size_request(ICON_BOX, ICON_BOX);
    search_icon_box.set_halign(gtk4::Align::Start);
    search_icon_box.set_valign(gtk4::Align::Center);
    let search_icon_base = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    search_icon_base.set_size_request(ICON_BOX, ICON_BOX);
    search_icon_base.set_can_target(false);
    search_icon_box.set_child(Some(&search_icon_base));
    search_icon_box.add_overlay(&search_icon);

    let entry = gtk4::Entry::new();
    entry.set_placeholder_text(Some("Search apps and commands…"));
    entry.add_css_class("keyriven-entry");
    entry.set_hexpand(true);
    entry.set_valign(gtk4::Align::Center);
    entry.set_width_chars(8);
    gtk4::prelude::EditableExt::set_alignment(&entry, 0.0);
    entry.update_property(&[gtk4::accessible::Property::Label(
        "Search apps and commands",
    )]);

    let help_btn = ghost_button(
        "Help",
        &["help-about-symbolic", "help-browser-symbolic"],
        &icon_theme,
        "Search prefixes & shortcuts (F1)",
        "Help: search prefixes and keyboard shortcuts",
    );
    let settings_btn = ghost_button(
        "Settings",
        &[
            "emblem-system-symbolic",
            "preferences-system-symbolic",
            "settings-symbolic",
        ],
        &icon_theme,
        "Open settings (Ctrl+,)",
        "Settings",
    );
    entry.set_margin_start(12);
    help_btn.set_margin_start(8);
    settings_btn.set_margin_start(4);

    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    header.add_css_class("keyriven-header");
    header.set_size_request(-1, HEADER_HEIGHT);
    header.append(&search_icon_box);
    header.append(&entry);
    header.append(&help_btn);
    header.append(&settings_btn);

    // --- results: list inside a bounded, overlay-scrolled viewport --------
    let list = gtk4::ListBox::new();
    list.set_selection_mode(gtk4::SelectionMode::Single);
    list.set_activate_on_single_click(true);
    list.set_can_focus(false);
    list.add_css_class("keyriven-list");
    list.update_property(&[gtk4::accessible::Property::Label("Results")]);

    let scroller = gtk4::ScrolledWindow::new();
    scroller.add_css_class("keyriven-scroller");
    scroller.set_child(Some(&list));
    scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scroller.set_overlay_scrolling(true);
    scroller.set_propagate_natural_height(true);
    scroller.set_hexpand(true);

    // --- detail area for `display` results and AI answers (selectable) ----
    let detail = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    detail.add_css_class("keyriven-detail");
    detail.set_visible(false);
    let detail_title = gtk4::Label::new(Some("Result"));
    detail_title.add_css_class("keyriven-detail-title");
    detail_title.set_halign(gtk4::Align::Start);
    let detail_text = gtk4::TextView::new();
    detail_text.add_css_class("keyriven-detail-text");
    detail_text.set_editable(false);
    detail_text.set_cursor_visible(false);
    detail_text.set_wrap_mode(gtk4::WrapMode::WordChar);
    detail_text.set_hexpand(true);
    let detail_scroll = gtk4::ScrolledWindow::new();
    detail_scroll.set_child(Some(&detail_text));
    detail_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    detail_scroll.set_overlay_scrolling(true);
    detail_scroll.set_propagate_natural_height(true);
    detail_scroll.set_max_content_height(160);
    detail.append(&detail_title);
    detail.append(&detail_scroll);

    // --- transient status line (hidden at rest) ---------------------------
    let status = gtk4::Label::new(None);
    status.add_css_class("keyriven-status");
    status.set_xalign(0.0);
    status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    status.set_margin_start(CONTENT_GUTTER);
    status.set_margin_end(CONTENT_GUTTER);
    status.set_margin_bottom(6);
    status.set_visible(false);

    // --- footer: [small Keyriven name | context action + real keycap] 42px --
    let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    footer.add_css_class("keyriven-footer");
    footer.set_size_request(-1, FOOTER_HEIGHT);
    let footer_name = gtk4::Label::new(Some(present::BRAND_NAME));
    footer_name.add_css_class("keyriven-footer-name");
    footer_name.set_halign(gtk4::Align::Start);
    footer_name.set_valign(gtk4::Align::Center);
    let footer_tagline = gtk4::Label::new(Some(present::BRAND_TAGLINE));
    footer_tagline.add_css_class("keyriven-footer-tagline");
    footer_tagline.set_halign(gtk4::Align::Start);
    footer_tagline.set_valign(gtk4::Align::Center);
    let footer_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    footer_spacer.set_hexpand(true);
    let footer_action = gtk4::Label::new(Some("Open"));
    footer_action.add_css_class("keyriven-footer-action");
    footer_action.set_valign(gtk4::Align::Center);
    let footer_keycap = gtk4::Label::new(Some("↵"));
    footer_keycap.add_css_class("keyriven-keycap");
    footer_keycap.set_valign(gtk4::Align::Center);
    footer.append(&footer_name);
    footer.append(&footer_tagline);
    footer.append(&footer_spacer);
    footer.append(&footer_action);
    footer.append(&footer_keycap);

    // --- one continuous rounded card --------------------------------------
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    card.add_css_class("keyriven-card");
    card.set_size_request(CARD_WIDTH, -1);
    card.set_margin_top(SHADOW_MARGIN);
    card.set_margin_bottom(SHADOW_MARGIN);
    card.set_margin_start(SHADOW_MARGIN);
    card.set_margin_end(SHADOW_MARGIN);
    card.append(&header);
    card.append(&scroller);
    card.append(&detail);
    card.append(&status);
    card.append(&footer);
    window.set_child(Some(&card));

    // --- contextual action panel (Tab on a result) --------------------------
    let actions_popover = gtk4::Popover::new();
    actions_popover.add_css_class("keyriven-actions");
    actions_popover.set_has_arrow(false);
    actions_popover.set_focusable(true);
    let actions_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    actions_box.set_size_request(240, -1);
    actions_box.set_margin_top(10);
    actions_box.set_margin_bottom(10);
    actions_box.set_margin_start(10);
    actions_box.set_margin_end(10);
    actions_popover.set_child(Some(&actions_box));
    actions_popover.set_parent(&list);

    // --- discoverable help popover for prefixes & real shortcuts ----------
    let help_popover = build_help_popover(&help_btn);

    let wayland = clipboard::is_wayland_session();
    let (mut clipboard, _clipboard_diag) =
        ClipboardStore::load(crate::settings::state_dir().join("clipboard-history.json"));
    // Startup retention pruning persists before any new capture can occur,
    // even when capture is paused or disabled; pinned entries are preserved.
    let startup_clipboard_error = clipboard
        .prune(
            clipboard::now_epoch_secs(),
            settings.clipboard_retention_days,
        )
        .err();
    let (ai_tx, ai_rx) = channel::<(u64, Result<String, String>)>();
    let launcher = Rc::new(RefCell::new(Launcher {
        window: window.clone(),
        card: card.clone(),
        entry: entry.clone(),
        search_icon: search_icon.clone(),
        list: list.clone(),
        scroller: scroller.clone(),
        detail,
        detail_text,
        status,
        help_btn: help_btn.clone(),
        help_popover: help_popover.clone(),
        actions_popover: actions_popover.clone(),
        actions_box: actions_box.clone(),
        context_open: false,
        context_kind: None,
        context_actions: Vec::new(),
        context_index: 0,
        context_buttons: Vec::new(),
        footer_action: footer_action.clone(),
        footer_keycap: footer_keycap.clone(),
        css: gtk4::CssProvider::new(),
        icon_theme,
        apps: load_apps(),
        settings,
        usage: load_usage(),
        clipboard,
        clipboard_background_available: !wayland,
        system_dark,
        rows: Vec::new(),
        engine: Rc::new(EngineClient::new()),
        engine_items: Vec::new(),
        pending: None,
        engine_notice: None,
        debounce: None,
        ai_tx,
        ai_rx,
        ai_tracker: AiTracker::new(),
        open_dialogs: 0,
        help_open: false,
        session: SessionContext::detect(hidden_launch),
        executable: resolve_from_env(),
        wm: WmClient::new(),
        wm_enabled: false,
        wm_windows: Vec::new(),
        wm_notice: None,
    }));
    {
        let mut l = launcher.borrow_mut();
        if let Ok((wm_settings, _, _)) = l.wm.settings_get() {
            l.wm_enabled = wm_settings.enabled;
        }
    }

    apply_appearance(&launcher.borrow());
    if let Some(err) = startup_clipboard_error {
        set_status(
            &launcher.borrow(),
            Some(&format!("Clipboard history could not be saved: {err}")),
        );
    }

    // --- wiring ----------------------------------------------------------
    {
        let st = launcher.clone();
        entry.connect_changed(move |e| on_query_changed(&st, &e.text()));
    }
    {
        let st = launcher.clone();
        entry.connect_activate(move |_| on_enter(&st));
    }
    {
        // Visible keyboard focus: the search glyph turns lavender while the
        // query entry owns focus; quiet header buttons get a lavender ring.
        let focus = gtk4::EventControllerFocus::new();
        let st = launcher.clone();
        focus.connect_enter(move |_| {
            st.borrow().search_icon.add_css_class("is-active");
        });
        let st = launcher.clone();
        focus.connect_leave(move |_| {
            st.borrow().search_icon.remove_css_class("is-active");
        });
        entry.add_controller(focus);
    }
    {
        // Capture navigation keys at the window level so arrows/Esc/F1 keep
        // working even when Tab has moved focus onto Help or Settings.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let st = launcher.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| on_key(&st, key, modifiers).into());
        window.add_controller(keys);
    }
    {
        let st = launcher.clone();
        help_btn.connect_clicked(move |_| toggle_help(&st));
    }
    {
        let st = launcher.clone();
        settings_btn.connect_clicked(move |_| {
            close_help(&st);
            open_settings(&st);
        });
    }
    {
        let st = launcher.clone();
        list.connect_row_activated(move |_, row| {
            let idx = row.index() as usize;
            activate_row(&st, idx);
        });
    }
    {
        let st = launcher.clone();
        list.connect_row_selected(move |list, row| on_row_selected(&st, list, row));
    }
    {
        let st = launcher.clone();
        help_popover.connect_closed(move |_| on_help_closed(&st));
    }
    {
        let st = launcher.clone();
        actions_popover.connect_closed(move |_| on_actions_closed(&st));
    }
    {
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let st = launcher.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            on_actions_key(&st, key, modifiers).into()
        });
        actions_popover.add_controller(keys);
    }
    if !wayland {
        // X11 clipboard change notifications are event-driven (no polling).
        // The callback checks opt-in/pause state and skips sensitive formats.
        let st = launcher.clone();
        let display_clipboard = display.clipboard();
        display_clipboard.connect_changed(move |clip| {
            let want = {
                let l = st.borrow();
                l.settings.clipboard_history_enabled && !l.settings.clipboard_history_paused
            };
            if !want {
                return;
            }
            capture_clipboard_from(st.clone(), clip.clone(), "x11", None);
        });
    }
    {
        // The popover owns the keyboard grab while open, so it must keep the
        // palette keyboard-first: F1/Esc/Enter dismiss it, arrows keep moving
        // the selection, and typing continues seamlessly in the query entry.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let st = launcher.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            on_help_key(&st, key, modifiers).into()
        });
        help_popover.add_controller(keys);
    }
    {
        // Hide when focus is lost (and no dialog/popover is open). No borrow
        // is held across set_text/hide: both synchronously fire callbacks
        // that re-enter this state.
        let st = launcher.clone();
        window.connect_is_active_notify(move |w| {
            if !w.is_active() && w.is_visible() {
                let (entry, open_dialogs, help_open) = {
                    let l = st.borrow();
                    (l.entry.clone(), l.open_dialogs, l.help_open)
                };
                if open_dialogs == 0 && !help_open {
                    close_help(&st);
                    entry.set_text("");
                    st.borrow().window.hide();
                }
            }
        });
    }
    {
        // Follow external light/dark theme changes while in System mode.
        let weak = Rc::downgrade(&launcher);
        gtk_settings.connect_gtk_theme_name_notify(move |s| {
            let Some(st) = weak.upgrade() else { return };
            let dark = detect_system_dark(s);
            let mut l = st.borrow_mut();
            if l.system_dark != dark {
                l.system_dark = dark;
                if l.settings.color_scheme == ColorScheme::System {
                    apply_appearance(&l);
                }
            }
        });
    }
    {
        // Re-evaluate translucency if the display gains/loses a compositor.
        let weak = Rc::downgrade(&launcher);
        display.connect_composited_notify(move |_| {
            if let Some(st) = weak.upgrade() {
                apply_appearance(&st.borrow());
            }
        });
    }
    {
        // Poll engine + AI channels so the UI never blocks on either.
        let st = launcher.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            poll_channels(&st);
            glib::ControlFlow::Continue
        });
    }
    launcher
}

// --- first launch / shortcut / autostart UI --------------------------------

fn shortcut_status_from_outcome(outcome: &SetupOutcome) -> String {
    match outcome {
        SetupOutcome::Configured { label, warning, .. } => match warning {
            Some(w) => format!("{label} (verified; {w})"),
            None => format!("{label} (verified)"),
        },
        SetupOutcome::Disabled => "Disabled".to_string(),
        SetupOutcome::NotConfigured => "Not set".to_string(),
        other => other.message(),
    }
}

fn welcome_shortcut_text(outcome: &SetupOutcome, settings: &Settings) -> String {
    match outcome {
        SetupOutcome::Configured {
            binding,
            label,
            warning,
            ..
        } => {
            let mut text = format!(
                "Toggle shortcut: {label}  ({binding}) — verified in GNOME settings."
            );
            if let Some(w) = warning {
                text.push_str(&format!("\nNote: {w}"));
            }
            text
        }
        SetupOutcome::Disabled => "Toggle shortcut: Disabled".to_string(),
        SetupOutcome::NotConfigured => format!(
            "Toggle shortcut: not set ({}). Use Change shortcut to choose one.",
            stored_shortcut_label(settings)
        ),
        SetupOutcome::AllTaken { conflicts } => {
            let list = conflicts
                .iter()
                .map(|c| format!("• {} — {}", c.label, c.source))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "No preferred shortcut was free:\n{list}\n\nUse Change shortcut to choose one manually."
            )
        }
        SetupOutcome::Unknown { message } => format!(
            "Automatic setup paused: {message}\nNo shortcut was changed. Use Change shortcut to pick and verify one manually."
        ),
        SetupOutcome::Denied { message } => format!(
            "{message}\nNo shortcut was changed. Check desktop permissions and try Change shortcut."
        ),
        SetupOutcome::Unsupported { message } => format!(
            "{message}\nYou can still configure a shortcut manually in your desktop's keyboard settings."
        ),
        SetupOutcome::Failed { message } => {
            format!("{message}\nUse Change shortcut to try again.")
        }
        SetupOutcome::Conflict { .. } => outcome.message(),
    }
}

fn apply_autostart_from_ui(st: &Rc<RefCell<Launcher>>, enabled: bool) -> AutostartOutcome {
    let (session, executable) = {
        let l = st.borrow();
        (l.session.clone(), l.executable.clone())
    };
    let settings_path = crate::settings::settings_path();
    let mut settings = {
        let l = st.borrow();
        l.settings.clone()
    };
    let outcome = apply_autostart_choice(
        &mut settings,
        &settings_path,
        &session,
        &executable,
        enabled,
    );
    if matches!(
        outcome,
        AutostartOutcome::Enabled { .. }
            | AutostartOutcome::Disabled { .. }
            | AutostartOutcome::AlreadyDisabled
    ) {
        st.borrow_mut().settings.autostart_enabled = settings.autostart_enabled;
    }
    outcome
}

fn apply_shortcut_from_ui(st: &Rc<RefCell<Launcher>>, chord: Option<&Chord>) -> SetupOutcome {
    let (session, executable) = {
        let l = st.borrow();
        (l.session.clone(), l.executable.clone())
    };
    let runner = ProcessGSettings::new();
    let settings_path = crate::settings::settings_path();
    let mut settings = {
        let l = st.borrow();
        l.settings.clone()
    };
    let outcome = apply_shortcut_choice(
        &mut settings,
        &settings_path,
        &session,
        &runner,
        &executable,
        chord,
    );
    if matches!(
        outcome,
        SetupOutcome::Configured { .. } | SetupOutcome::Disabled
    ) {
        {
            let mut l = st.borrow_mut();
            l.settings = settings;
        }
        refresh(st);
    }
    outcome
}

fn mark_welcome_done_ui(st: &Rc<RefCell<Launcher>>) {
    let settings_path = crate::settings::settings_path();
    let mut settings = {
        let l = st.borrow();
        l.settings.clone()
    };
    if settings.welcome_done {
        return;
    }
    let _ = mark_welcome_done(&mut settings, &settings_path);
    st.borrow_mut().settings.welcome_done = true;
}

fn maybe_show_first_run(st: &Rc<RefCell<Launcher>>) {
    let (session, executable) = {
        let l = st.borrow();
        (l.session.clone(), l.executable.clone())
    };
    if !session.interactive {
        return;
    }
    let runner = ProcessGSettings::new();
    let settings_path = crate::settings::settings_path();
    let mut settings = {
        let l = st.borrow();
        l.settings.clone()
    };
    let report = run_first_launch(
        &mut settings,
        &settings_path,
        &session,
        &runner,
        &executable,
    );
    let mut note = None;
    let outcome = if report.skipped {
        // Already completed on an earlier launch: keep the stored command
        // path current (e.g. moved AppImage) without re-adding a shortcut
        // removed outside Keyriven.
        let _ = reconcile_after_launch(&settings, &session, &runner, &executable);
        if settings.welcome_done {
            return;
        }
        welcome_outcome(&settings, &session, &runner, &executable)
    } else {
        let mut notes: Vec<String> = Vec::new();
        if let Some(err) = report.save_error {
            notes.push(format!("Settings could not be saved: {err}"));
        }
        if let Some(AutostartOutcome::Failed { message }) = &report.autostart {
            notes.push(format!("Start on login was not enabled: {message}"));
        }
        if !notes.is_empty() {
            note = Some(notes.join("\n"));
        }
        report.shortcut
    };
    {
        let mut l = st.borrow_mut();
        l.settings = settings;
    }
    refresh(st);
    show_welcome_dialog(st, outcome, note);
}

fn show_welcome_dialog(st: &Rc<RefCell<Launcher>>, outcome: SetupOutcome, note: Option<String>) {
    let (window, settings) = {
        let mut l = st.borrow_mut();
        l.open_dialogs += 1;
        (l.window.clone(), l.settings.clone())
    };
    let dialog = gtk4::Dialog::new();
    dialog.set_transient_for(Some(&window));
    dialog.set_modal(true);
    dialog.set_title(Some("Welcome to Keyriven"));
    dialog.set_default_size(600, -1);
    let content = dialog.content_area();
    content.set_margin_start(20);
    content.set_margin_end(20);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_spacing(10);

    let title = gtk4::Label::new(Some("Welcome to Keyriven"));
    title.add_css_class("title-1");
    title.set_xalign(0.0);
    let intro = gtk4::Label::new(Some(
        "Keyriven is ready. Toggle it anywhere with your global shortcut, or open Settings with Ctrl+,",
    ));
    intro.set_wrap(true);
    intro.set_xalign(0.0);

    let shortcut_status = gtk4::Label::new(Some(&welcome_shortcut_text(&outcome, &settings)));
    shortcut_status.set_wrap(true);
    shortcut_status.set_xalign(0.0);
    shortcut_status.set_selectable(true);

    let chooser_btn = gtk4::Button::with_label(match outcome {
        SetupOutcome::Configured { .. } | SetupOutcome::Disabled => "Change shortcut",
        _ => "Choose shortcut…",
    });
    let chooser_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    chooser_row.append(&chooser_btn);
    chooser_row.set_visible(!matches!(outcome, SetupOutcome::Unsupported { .. }));

    let autostart_check =
        gtk4::CheckButton::with_label("Start Keyriven with my desktop session (login)");
    autostart_check.set_active(settings.autostart_enabled);
    let wm_btn = gtk4::Button::with_label("Window Management…");
    {
        let st_wm = st.clone();
        wm_btn.connect_clicked(move |_| open_window_mgmt_settings(&st_wm));
    }
    let autostart_hint = gtk4::Label::new(Some(
        "Starts hidden at login so the toggle shortcut responds immediately. You can turn this off anytime.",
    ));
    autostart_hint.set_wrap(true);
    autostart_hint.set_xalign(0.0);
    autostart_hint.add_css_class("dim-label");

    let note_label = gtk4::Label::new(note.as_deref());
    note_label.set_wrap(true);
    note_label.set_xalign(0.0);
    note_label.add_css_class("error");
    note_label.set_visible(note.is_some());

    let warning = gtk4::Label::new(None);
    warning.set_wrap(true);
    warning.set_xalign(0.0);
    warning.add_css_class("error");
    warning.set_visible(false);

    content.append(&title);
    content.append(&intro);
    content.append(&shortcut_status);
    content.append(&chooser_row);
    content.append(&autostart_check);
    content.append(&autostart_hint);
    content.append(&note_label);
    content.append(&warning);
    dialog.add_button("Done", gtk4::ResponseType::Ok);

    {
        let st_btn = st.clone();
        let status_label = shortcut_status.clone();
        let btn_clone = chooser_btn.clone();
        chooser_btn.connect_clicked(move |_| {
            let st_cb = st_btn.clone();
            let status_cb = status_label.clone();
            let btn_cb = btn_clone.clone();
            let cb: ShortcutChanged = Rc::new(move |new_outcome| {
                let settings = {
                    let l = st_cb.borrow();
                    l.settings.clone()
                };
                status_cb.set_text(&welcome_shortcut_text(new_outcome, &settings));
                btn_cb.set_label("Change shortcut");
            });
            open_shortcut_chooser(&st_btn, Some(cb));
        });
    }
    {
        let st_a = st.clone();
        let warning_a = warning.clone();
        let check_a = autostart_check.clone();
        let guard = Rc::new(Cell::new(false));
        autostart_check.connect_toggled(move |btn| {
            if guard.get() {
                return;
            }
            let enabled = btn.is_active();
            let result = apply_autostart_from_ui(&st_a, enabled);
            match result {
                AutostartOutcome::Enabled { .. }
                | AutostartOutcome::Disabled { .. }
                | AutostartOutcome::AlreadyDisabled => {
                    warning_a.set_visible(false);
                }
                AutostartOutcome::Failed { message } => {
                    warning_a.set_text(&format!("Start on login was not changed: {message}"));
                    warning_a.set_visible(true);
                    guard.set(true);
                    check_a.set_active(!enabled);
                    guard.set(false);
                }
            }
        });
    }

    let st_done = st.clone();
    dialog.connect_response(move |d, _| {
        mark_welcome_done_ui(&st_done);
        d.close();
    });
    let st_destroy = st.clone();
    dialog.connect_destroy(move |_| {
        mark_welcome_done_ui(&st_destroy);
        let mut l = st_destroy.borrow_mut();
        l.open_dialogs = l.open_dialogs.saturating_sub(1);
    });
    dialog.present();
}

type ShortcutChanged = Rc<dyn Fn(&SetupOutcome)>;

fn open_shortcut_chooser(st: &Rc<RefCell<Launcher>>, on_changed: Option<ShortcutChanged>) {
    let (window, session, executable, settings) = {
        let mut l = st.borrow_mut();
        l.open_dialogs += 1;
        (
            l.window.clone(),
            l.session.clone(),
            l.executable.clone(),
            l.settings.clone(),
        )
    };
    let runner = ProcessGSettings::new();
    let availability = preferred_availability(&session, &runner, &executable);
    let choices = crate::shortcut::preferred_choices();
    let current_chord = if settings.shortcut_enabled {
        Chord::parse(&settings.shortcut_binding)
    } else {
        None
    };

    let dialog = gtk4::Dialog::new();
    dialog.set_transient_for(Some(&window));
    dialog.set_modal(true);
    dialog.set_title(Some("Change Shortcut"));
    dialog.set_default_size(520, -1);
    let content = dialog.content_area();
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    content.set_spacing(10);

    let info = gtk4::Label::new(Some(
        "Choose a toggle shortcut. Occupied built-in, custom and input-method shortcuts are never overwritten.",
    ));
    info.set_wrap(true);
    info.set_xalign(0.0);
    content.append(&info);

    let states = match &availability {
        Ok(items) => Some(
            items
                .iter()
                .map(|(_, state)| state.clone())
                .collect::<Vec<_>>(),
        ),
        Err(_) => None,
    };
    if let Err(message) = &availability {
        let unavailable = gtk4::Label::new(Some(message));
        unavailable.set_wrap(true);
        unavailable.set_xalign(0.0);
        unavailable.add_css_class("error");
        content.append(&unavailable);
    }

    let radios_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let mut preset_radios: Vec<gtk4::CheckButton> = Vec::new();
    for (idx, choice) in choices.iter().enumerate() {
        let text = match states.as_ref().and_then(|s| s.get(idx)) {
            Some(ConflictState::Free) => format!("{} — available", choice.label),
            Some(ConflictState::Taken(source)) => {
                format!("{} — in use by {source}", choice.label)
            }
            Some(ConflictState::Unknown(message)) => {
                format!("{} — availability unknown ({message})", choice.label)
            }
            None => choice.label.clone(),
        };
        let radio = gtk4::CheckButton::with_label(&text);
        if let Some(first) = preset_radios.first() {
            radio.set_group(Some(first));
        }
        preset_radios.push(radio);
    }
    for radio in &preset_radios {
        radios_box.append(radio);
    }
    let custom_radio = gtk4::CheckButton::with_label("Custom shortcut:");
    if let Some(first) = preset_radios.first() {
        custom_radio.set_group(Some(first));
    }
    let custom_entry = gtk4::Entry::new();
    custom_entry.set_placeholder_text(Some("<Super>k or Ctrl+Alt+Space"));
    custom_entry.set_hexpand(true);
    let custom_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    custom_row.append(&custom_radio);
    custom_row.append(&custom_entry);
    radios_box.append(&custom_row);
    content.append(&radios_box);

    let warning = gtk4::Label::new(None);
    warning.set_wrap(true);
    warning.set_xalign(0.0);
    warning.add_css_class("error");
    warning.set_visible(false);
    content.append(&warning);

    // Initial selection: current stored chord if present, else first free
    // preference, else the custom entry.
    if settings.shortcut_enabled && !settings.shortcut_binding.trim().is_empty() {
        if let Some(chord) = &current_chord {
            if let Some(idx) = choices
                .iter()
                .position(|c| Chord::parse(&c.binding).as_ref() == Some(chord))
            {
                preset_radios[idx].set_active(true);
            } else {
                custom_radio.set_active(true);
                custom_entry.set_text(&settings.shortcut_binding);
            }
        } else {
            custom_radio.set_active(true);
            custom_entry.set_text(&settings.shortcut_binding);
        }
    } else if let Some(states) = &states {
        if let Some(idx) = states
            .iter()
            .position(|state| matches!(state, ConflictState::Free))
        {
            preset_radios[idx].set_active(true);
        } else {
            custom_radio.set_active(true);
        }
    } else if let Some(first) = preset_radios.first() {
        first.set_active(true);
    } else {
        custom_radio.set_active(true);
    }

    dialog.add_button("Disable shortcut", gtk4::ResponseType::Other(1));
    dialog.add_button("Cancel", gtk4::ResponseType::Cancel);
    dialog.add_button("Apply", gtk4::ResponseType::Ok);

    {
        let st_resp = st.clone();
        let preset_radios = preset_radios.clone();
        let choices = choices.clone();
        let custom_radio = custom_radio.clone();
        let custom_entry = custom_entry.clone();
        let warning = warning.clone();
        let on_changed = on_changed.clone();
        dialog.connect_response(move |d, response| {
            if response == gtk4::ResponseType::Cancel || response == gtk4::ResponseType::DeleteEvent
            {
                d.close();
                return;
            }
            if response == gtk4::ResponseType::Other(1) {
                let outcome = apply_shortcut_from_ui(&st_resp, None);
                if outcome == SetupOutcome::Disabled {
                    if let Some(cb) = &on_changed {
                        cb(&outcome);
                    }
                    d.close();
                } else {
                    warning.set_text(&format!("Shortcut was not disabled: {}", outcome.message()));
                    warning.set_visible(true);
                }
                return;
            }
            if response != gtk4::ResponseType::Ok {
                d.close();
                return;
            }
            let chord = if custom_radio.is_active() {
                let raw = custom_entry.text().to_string();
                match Chord::parse(raw.trim()) {
                    Some(chord) => chord,
                    None => {
                        warning.set_text(
                            "Enter a valid shortcut, for example <Super>k or Ctrl+Alt+Space",
                        );
                        warning.set_visible(true);
                        return;
                    }
                }
            } else {
                let selected = preset_radios.iter().position(|r| r.is_active());
                match selected
                    .and_then(|idx| choices.get(idx))
                    .and_then(|choice| Chord::parse(&choice.binding))
                {
                    Some(chord) => chord,
                    None => {
                        warning.set_text("Choose a shortcut first");
                        warning.set_visible(true);
                        return;
                    }
                }
            };
            let outcome = apply_shortcut_from_ui(&st_resp, Some(&chord));
            if matches!(outcome, SetupOutcome::Configured { .. }) {
                if let Some(cb) = &on_changed {
                    cb(&outcome);
                }
                d.close();
            } else {
                warning.set_text(&outcome.message());
                warning.set_visible(true);
            }
        });
    }
    let st_destroy = st.clone();
    dialog.connect_destroy(move |_| {
        let mut l = st_destroy.borrow_mut();
        l.open_dialogs = l.open_dialogs.saturating_sub(1);
    });
    dialog.present();
}

// --- icons & small widget builders ------------------------------------------

fn resolve_symbolic(icon_theme: &gtk4::IconTheme, candidates: &[&str]) -> Option<String> {
    candidates
        .iter()
        .find(|name| icon_theme.has_icon(name))
        .map(|name| (*name).to_string())
}

fn ghost_button(
    label: &str,
    icon_candidates: &[&str],
    icon_theme: &gtk4::IconTheme,
    tooltip: &str,
    accessible: &str,
) -> gtk4::Button {
    let btn = gtk4::Button::new();
    btn.add_css_class("keyriven-ghost-btn");
    // Clicking a header control must not steal the query focus.
    btn.set_focus_on_click(false);
    btn.set_valign(gtk4::Align::Center);
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    if let Some(name) = resolve_symbolic(icon_theme, icon_candidates) {
        let img = gtk4::Image::from_icon_name(&name);
        img.set_pixel_size(15);
        img.set_valign(gtk4::Align::Center);
        img.set_accessible_role(gtk4::AccessibleRole::Presentation);
        content.append(&img);
    }
    let text = gtk4::Label::new(Some(label));
    text.set_valign(gtk4::Align::Center);
    content.append(&text);
    btn.set_child(Some(&content));
    btn.set_tooltip_text(Some(tooltip));
    btn.update_property(&[gtk4::accessible::Property::Label(accessible)]);
    btn
}

fn icon_tile(child: &impl IsA<gtk4::Widget>) -> gtk4::Overlay {
    let tile = gtk4::Overlay::new();
    tile.add_css_class("keyriven-monogram");
    tile.set_size_request(ICON_BOX, ICON_BOX);
    tile.set_halign(gtk4::Align::Center);
    tile.set_valign(gtk4::Align::Center);
    tile.set_accessible_role(gtk4::AccessibleRole::Presentation);
    let base = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    base.set_size_request(ICON_BOX, ICON_BOX);
    base.set_can_target(false);
    tile.set_child(Some(&base));
    let widget = child.upcast_ref::<gtk4::Widget>();
    widget.set_halign(gtk4::Align::Center);
    widget.set_valign(gtk4::Align::Center);
    widget.set_can_target(false);
    tile.add_overlay(child);
    tile
}

fn monogram_tile(glyph: &str) -> gtk4::Widget {
    let label = gtk4::Label::new(Some(glyph));
    label.set_xalign(0.5);
    label.set_yalign(0.5);
    icon_tile(&label).upcast()
}

fn symbolic_tile(name: &str) -> gtk4::Widget {
    let img = gtk4::Image::from_icon_name(name);
    img.set_pixel_size(17);
    img.set_accessible_role(gtk4::AccessibleRole::Presentation);
    icon_tile(&img).upcast()
}

/// Real theme/file icon for apps; monogram tile when the icon is missing.
/// Never returns a broken-image glyph.
fn build_row_icon(icon: &RowIcon, icon_theme: &gtk4::IconTheme) -> Option<gtk4::Widget> {
    match icon {
        RowIcon::App { name, monogram } => {
            if let Some(name) = name {
                if name.starts_with('/') {
                    if std::path::Path::new(name).is_file() {
                        let img = gtk4::Image::from_file(name);
                        img.set_pixel_size(ICON_BOX);
                        img.set_size_request(ICON_BOX, ICON_BOX);
                        img.set_halign(gtk4::Align::Center);
                        img.set_valign(gtk4::Align::Center);
                        img.set_accessible_role(gtk4::AccessibleRole::Presentation);
                        return Some(img.upcast());
                    }
                } else if icon_theme.has_icon(name) {
                    let img = gtk4::Image::from_icon_name(name);
                    img.set_pixel_size(ICON_BOX);
                    img.set_size_request(ICON_BOX, ICON_BOX);
                    img.set_halign(gtk4::Align::Center);
                    img.set_valign(gtk4::Align::Center);
                    img.set_accessible_role(gtk4::AccessibleRole::Presentation);
                    return Some(img.upcast());
                }
            }
            Some(monogram_tile(monogram))
        }
        RowIcon::Symbolic {
            candidates,
            fallback,
        } => match resolve_symbolic(icon_theme, candidates) {
            Some(name) => Some(symbolic_tile(&name)),
            None => Some(monogram_tile(fallback)),
        },
        RowIcon::Monogram(glyph) => Some(monogram_tile(glyph)),
        RowIcon::None => None,
    }
}

fn build_help_popover(help_btn: &gtk4::Button) -> gtk4::Popover {
    let popover = gtk4::Popover::new();
    popover.add_css_class("keyriven-help");
    popover.set_has_arrow(false);
    // The palette is keyboard-first: opening help must not steal focus from
    // the query entry, so typing or Esc continues to work while it is shown.
    popover.set_focusable(false);
    // Keep the panel inside the palette's right gutter instead of centering
    // it on the Help button and spilling past the card edge.
    popover.set_halign(gtk4::Align::End);

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    body.set_size_request(388, -1);

    let title = gtk4::Label::new(Some("Search prefixes"));
    title.add_css_class("keyriven-help-title");
    title.set_xalign(0.0);
    let sub = gtk4::Label::new(Some("Type one at the start of a query."));
    sub.add_css_class("keyriven-help-sub");
    sub.set_xalign(0.0);
    body.append(&title);
    body.append(&sub);

    let grid = gtk4::Grid::new();
    grid.set_column_spacing(12);
    grid.set_row_spacing(7);
    grid.set_margin_top(10);
    grid.set_hexpand(true);
    for (i, entry) in present::HELP_ENTRIES.iter().enumerate() {
        let chip = gtk4::Label::new(Some(entry.key));
        chip.add_css_class("keyriven-chip");
        chip.set_halign(gtk4::Align::Center);
        chip.set_valign(gtk4::Align::Center);
        let name = gtk4::Label::new(Some(entry.title));
        name.add_css_class("keyriven-help-name");
        name.set_xalign(0.0);
        name.set_hexpand(true);
        let example = gtk4::Label::new(Some(entry.example));
        example.add_css_class("keyriven-help-example");
        example.set_xalign(1.0);
        grid.attach(&chip, 0, i as i32, 1, 1);
        grid.attach(&name, 1, i as i32, 1, 1);
        grid.attach(&example, 2, i as i32, 1, 1);
    }
    body.append(&grid);

    let sep = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    sep.add_css_class("keyriven-help-sep");
    sep.set_size_request(-1, 1);
    body.append(&sep);

    let kbd = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    for shortcut in present::HELP_SHORTCUTS {
        let item = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        item.set_valign(gtk4::Align::Center);
        let key = gtk4::Label::new(Some(shortcut.keycap));
        key.add_css_class("keyriven-keycap");
        key.set_valign(gtk4::Align::Center);
        let label = gtk4::Label::new(Some(shortcut.label));
        label.add_css_class("keyriven-help-kbd");
        label.set_valign(gtk4::Align::Center);
        item.append(&key);
        item.append(&label);
        kbd.append(&item);
    }
    body.append(&kbd);

    let note = gtk4::Label::new(Some(present::HELP_NOTE));
    note.add_css_class("keyriven-help-note");
    note.set_xalign(0.0);
    note.set_margin_top(8);
    body.append(&note);

    popover.set_child(Some(&body));
    popover.set_parent(help_btn);
    popover
}

// --- appearance -----------------------------------------------------------

/// System dark preference from the active GTK theme name, falling back to
/// GTK's prefer-dark flag when the theme name carries no explicit variant.
fn detect_system_dark(settings: &gtk4::Settings) -> bool {
    let name = settings
        .gtk_theme_name()
        .map(|name| name.to_ascii_lowercase())
        .unwrap_or_default();
    if name.contains("dark") || name.contains("inverse") {
        return true;
    }
    if name.contains("light") || name == "highcontrast" {
        return false;
    }
    settings.is_gtk_application_prefer_dark_theme()
}

fn apply_appearance(l: &Launcher) {
    let mode = theme::resolve_mode(l.settings.color_scheme, l.system_dark);
    let display = gtk4::prelude::RootExt::display(&l.window);
    // Only the card surface is subtly translucent (84-85% opaque), and only
    // when a compositor can blend it; otherwise fall back to an opaque
    // rectangle with no transparent margins.
    let composited = display.is_composited();
    let palette = theme::palette(mode, l.settings.accent, composited);
    let prefer_dark = match l.settings.color_scheme {
        ColorScheme::Dark => true,
        ColorScheme::Light => false,
        ColorScheme::System => mode == PaletteMode::Dark,
    };
    {
        let gtk_settings = gtk4::Settings::for_display(&display);
        gtk_settings.set_property("gtk-application-prefer-dark-theme", prefer_dark);
    }
    let margin = if composited { SHADOW_MARGIN } else { 0 };
    l.card.set_margin_top(margin);
    l.card.set_margin_bottom(margin);
    l.card.set_margin_start(margin);
    l.card.set_margin_end(margin);
    l.window.set_default_size(CARD_WIDTH + 2 * margin, -1);
    l.window.queue_resize();
    l.css.load_from_data(&theme::css(&palette));
    gtk4::style_context_remove_provider_for_display(&display, &l.css);
    gtk4::style_context_add_provider_for_display(
        &display,
        &l.css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

// --- show / hide / help -----------------------------------------------------

/// Return keyboard focus to the query entry, including after GTK finishes
/// its own focus restoration when a popover or dialog closes.
fn focus_entry(st: &Rc<RefCell<Launcher>>) {
    let entry = st.borrow().entry.clone();
    entry.grab_focus();
    entry.set_position(-1);
    let entry_idle = entry.clone();
    glib::idle_add_local_once(move || {
        if entry_idle.is_realized() {
            entry_idle.grab_focus();
            entry_idle.set_position(-1);
        }
    });
}

fn refresh_wm_snapshot(l: &mut Launcher) {
    if !l.wm_enabled {
        l.wm_windows.clear();
        l.wm_notice = None;
        return;
    }
    match l.wm.snapshot(std::process::id()) {
        Ok((windows, caps)) => {
            l.wm_windows = windows;
            if caps
                .operations
                .iter()
                .any(|op| op.op == "enumerate" && op.status != "supported")
            {
                l.wm_notice = Some(format!("{} {}", caps.summary, caps.setup_guidance));
            } else {
                l.wm_notice = None;
            }
        }
        Err(err) => {
            l.wm_windows.clear();
            l.wm_notice = Some(err);
        }
    }
}

fn show_launcher(st: &Rc<RefCell<Launcher>>) {
    {
        let mut l = st.borrow_mut();
        if l.wm_enabled {
            refresh_wm_snapshot(&mut l);
        }
    }
    refresh(st);
    let l = st.borrow();
    l.window.present();
    l.entry.grab_focus();
}

/// Cancel a pending debounce timer, if any. Safe to call after the timer
/// already fired: the callback clears the handle before doing its work, so
/// a stored `SourceId` here always refers to a live source.
fn cancel_debounce(l: &mut Launcher) {
    if let Some(src) = l.debounce.take() {
        src.remove();
    }
}

fn hide_launcher(st: &Rc<RefCell<Launcher>>) {
    // Invalidate any in-flight AI request: its late result/error must not
    // pop up over the next query. (set_text("") below also invalidates via
    // on_query_changed; doing it here covers the already-empty case.)
    {
        let mut l = st.borrow_mut();
        l.ai_tracker.invalidate();
        cancel_debounce(&mut l);
    }
    close_help(st);
    close_actions_panel(st);
    // Extract the entry first so no borrow is held while set_text fires
    // the changed callback (which takes borrow_mut).
    let entry = st.borrow().entry.clone();
    entry.set_text("");
    let l = st.borrow();
    hide_detail(&l);
    set_status(&l, None);
    l.window.hide();
}

fn toggle_help(st: &Rc<RefCell<Launcher>>) {
    let (popover, visible) = {
        let l = st.borrow();
        (l.help_popover.clone(), l.help_popover.is_visible())
    };
    if visible {
        st.borrow_mut().help_open = false;
        popover.popdown();
    } else {
        st.borrow_mut().help_open = true;
        popover.popup();
    }
}

fn close_help(st: &Rc<RefCell<Launcher>>) {
    let (popover, visible) = {
        let l = st.borrow();
        (l.help_popover.clone(), l.help_popover.is_visible())
    };
    if visible {
        st.borrow_mut().help_open = false;
        popover.popdown();
    }
}

fn on_help_closed(st: &Rc<RefCell<Launcher>>) {
    let window = {
        let mut l = st.borrow_mut();
        l.help_open = false;
        // GTK can leave the popover's anchor stuck in its prelight state
        // after the popup surface goes away; clear it so Help stays quiet.
        l.help_btn.unset_state_flags(gtk4::StateFlags::PRELIGHT);
        l.window.clone()
    };
    if !window.is_visible() {
        return;
    }
    if !window.is_active() {
        // Focus left the launcher while the help popover was open.
        hide_launcher(st);
    } else {
        focus_entry(st);
    }
}

/// Keyboard handling while the help popover holds the grab. Typing closes the
/// popover and forwards the keystroke to the query entry so there is no dead
/// end; navigation keys keep working and Enter only dismisses (never runs the
/// selected action by surprise).
fn on_help_key(st: &Rc<RefCell<Launcher>>, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
    let alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
    let forward_char = |ch: Option<char>| -> bool {
        let Some(ch) = ch.filter(|c| !c.is_control()) else {
            return false;
        };
        close_help(st);
        let entry = st.borrow().entry.clone();
        let mut text = entry.text().to_string();
        text.push(ch);
        entry.set_text(&text);
        entry.set_position(-1);
        focus_entry(st);
        true
    };
    match key {
        gdk::Key::Escape | gdk::Key::F1 | gdk::Key::Return | gdk::Key::KP_Enter => {
            close_help(st);
            focus_entry(st);
            true
        }
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
            close_help(st);
            focus_entry(st);
            open_actions_panel(st);
            true
        }
        gdk::Key::Down | gdk::Key::KP_Down => {
            close_help(st);
            focus_entry(st);
            move_selection(st, 1);
            true
        }
        gdk::Key::Up | gdk::Key::KP_Up => {
            close_help(st);
            focus_entry(st);
            move_selection(st, -1);
            true
        }
        gdk::Key::Page_Down => {
            close_help(st);
            focus_entry(st);
            move_selection(st, 5);
            true
        }
        gdk::Key::Page_Up => {
            close_help(st);
            focus_entry(st);
            move_selection(st, -5);
            true
        }
        gdk::Key::comma if ctrl => {
            close_help(st);
            open_settings(st);
            true
        }
        gdk::Key::q if ctrl => {
            hide_launcher(st);
            true
        }
        gdk::Key::BackSpace if !ctrl && !alt => {
            close_help(st);
            let entry = st.borrow().entry.clone();
            let text = entry.text().to_string();
            let mut chars: Vec<char> = text.chars().collect();
            chars.pop();
            let trimmed: String = chars.into_iter().collect();
            entry.set_text(&trimmed);
            entry.set_position(-1);
            focus_entry(st);
            true
        }
        _ if !ctrl && !alt => forward_char(key.to_unicode()),
        _ => false,
    }
}

fn hide_detail(l: &Launcher) {
    l.detail.set_visible(false);
    l.detail_text.buffer().set_text("");
}

fn show_detail(l: &Launcher, text: &str) {
    l.detail_text.buffer().set_text(text);
    l.detail.set_visible(true);
}

fn set_status(l: &Launcher, text: Option<&str>) {
    match text {
        Some(t) => {
            l.status.set_text(t);
            l.status.set_visible(true);
        }
        None => l.status.set_visible(false),
    }
}

/// Clear a transient "in progress" status once its request settles, without
/// touching unrelated feedback such as "Copied to clipboard".
fn clear_progress_status(l: &Launcher) {
    let text = l.status.text();
    if text == "Asking engine…" || text == "Running…" {
        set_status(l, None);
    }
}

// --- query handling -----------------------------------------------------------

fn on_query_changed(st: &Rc<RefCell<Launcher>>, text: &str) {
    // Typing dismisses popovers; the query entry is the focus again.
    close_help(st);
    close_actions_panel(st);
    {
        let mut l = st.borrow_mut();
        cancel_debounce(&mut l);
        // Any keystroke invalidates an in-flight AI request: its result or
        // error belongs to the previous query and must be dropped on arrival.
        l.ai_tracker.invalidate();
        l.pending = None;
        l.engine_items.clear();
        l.engine_notice = None;
        hide_detail(&l);
        set_status(&l, None);
    }
    // Engine queries (=/>/@ unchanged, or `/` stripped to a plain search)
    // go through engine_query(); invalid `/` queries (empty remainder or a
    // remainder starting with a special prefix) return None and are never
    // forwarded — compute_rows shows a hint for them instead. Plain local
    // typing and `?` queries never touch the engine.
    if engine_query(text).is_some() {
        // Debounce engine searches.
        let st2 = st.clone();
        let query = text.to_string();
        let src = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            // The timer fired, so its SourceId is dead: clear the handle
            // BEFORE any other work, otherwise the next query change would
            // call remove() on an already-removed source and panic.
            st2.borrow_mut().debounce = None;
            // Re-resolve at fire time so only a validated query is sent.
            if let Some(engine_q) = engine_query(&query) {
                let engine_q = engine_q.to_string();
                engine_search(&st2, &engine_q);
            }
        });
        let mut l = st.borrow_mut();
        l.debounce = Some(src);
        set_status(&l, Some("Asking engine…"));
    }
    refresh(st);
}

fn on_enter(st: &Rc<RefCell<Launcher>>) {
    let (text, pending_ai_row) = {
        let l = st.borrow();
        (l.entry.text().to_string(), {
            let idx = l
                .list
                .selected_row()
                .map(|r| r.index() as usize)
                .unwrap_or(0);
            l.rows.get(idx).cloned()
        })
    };
    if ai_question(&text).is_some() {
        submit_ai(st, &text);
        return;
    }
    if let Some(row) = pending_ai_row {
        if matches!(row, RowKind::AiSubmit) {
            submit_ai(st, &text);
            return;
        }
    }
    let idx = {
        let l = st.borrow();
        l.list
            .selected_row()
            .map(|r| r.index() as usize)
            .unwrap_or(0)
    };
    activate_row(st, idx);
}

fn on_key(st: &Rc<RefCell<Launcher>>, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    if st.borrow().context_open {
        return on_actions_key(st, key, modifiers);
    }
    let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
    match key {
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
            if st.borrow().help_popover.is_visible() {
                close_help(st);
            }
            open_actions_panel(st)
        }
        gdk::Key::Escape => {
            if st.borrow().help_popover.is_visible() {
                close_help(st);
                focus_entry(st);
            } else {
                hide_launcher(st);
            }
            true
        }
        gdk::Key::F1 => {
            toggle_help(st);
            true
        }
        gdk::Key::Down | gdk::Key::KP_Down => {
            move_selection(st, 1);
            true
        }
        gdk::Key::Up | gdk::Key::KP_Up => {
            move_selection(st, -1);
            true
        }
        gdk::Key::Page_Down => {
            move_selection(st, 5);
            true
        }
        gdk::Key::Page_Up => {
            move_selection(st, -5);
            true
        }
        gdk::Key::comma if ctrl => {
            close_help(st);
            open_settings(st);
            true
        }
        gdk::Key::q if ctrl => {
            hide_launcher(st);
            true
        }
        gdk::Key::n if ctrl => {
            move_selection(st, 1);
            true
        }
        gdk::Key::p if ctrl => {
            move_selection(st, -1);
            true
        }
        _ => false,
    }
}

fn actionable_indices(l: &Launcher) -> Vec<usize> {
    l.rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.actionable())
        .map(|(i, _)| i)
        .collect()
}

fn move_selection(st: &Rc<RefCell<Launcher>>, delta: i32) {
    let l = st.borrow();
    let actions = actionable_indices(&l);
    if actions.is_empty() {
        return;
    }
    let current = l
        .list
        .selected_row()
        .map(|r| r.index() as usize)
        .unwrap_or(actions[0]);
    let pos = actions.iter().position(|&i| i == current).unwrap_or(0) as i32;
    let next = (pos + delta).clamp(0, actions.len() as i32 - 1) as usize;
    if let Some(row) = l.list.row_at_index(actions[next] as i32) {
        l.list.select_row(Some(&row));
    }
}

// --- row building ---------------------------------------------------------------

fn make_row(kind: &RowKind, copy: &RowCopy, icon_theme: &gtk4::IconTheme) -> gtk4::ListBoxRow {
    let row = gtk4::ListBoxRow::new();
    let actionable = kind.actionable();
    row.set_selectable(actionable);
    row.set_activatable(actionable);
    row.set_can_focus(false);
    row.set_focus_on_click(false);

    let pill = gtk4::Overlay::new();
    pill.add_css_class("keyriven-row");
    if !actionable {
        pill.add_css_class("is-status");
    }

    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, present::ICON_GAP);
    content.add_css_class("keyriven-row-content");
    content.set_valign(gtk4::Align::Center);

    if let Some(icon) = build_row_icon(&copy.icon, icon_theme) {
        content.append(&icon);
    }

    let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    text_col.set_hexpand(true);
    text_col.set_valign(gtk4::Align::Center);

    if actionable {
        let title = gtk4::Label::new(Some(&copy.title));
        title.add_css_class("keyriven-title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        // Cap natural width so long names never widen the 660px palette.
        title.set_max_width_chars(30);
        text_col.append(&title);
        if let Some(subtitle) = &copy.subtitle {
            let sub = gtk4::Label::new(Some(subtitle));
            sub.add_css_class("keyriven-subtitle");
            sub.set_xalign(0.0);
            sub.set_hexpand(true);
            if copy.subtitle_wrap {
                // Confirmation details and AI notes wrap in full.
                sub.set_wrap(true);
                sub.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                sub.set_max_width_chars(56);
            } else {
                sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                sub.set_max_width_chars(46);
            }
            text_col.append(&sub);
        }
    } else {
        let text = gtk4::Label::new(Some(&copy.title));
        text.add_css_class("keyriven-status-text");
        text.set_xalign(0.0);
        text.set_hexpand(true);
        text.set_wrap(true);
        text.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        text.set_max_width_chars(76);
        text_col.append(&text);
    }
    content.append(&text_col);

    if let Some(meta) = copy.meta {
        let meta_label = gtk4::Label::new(Some(meta));
        meta_label.add_css_class("keyriven-meta");
        meta_label.set_xalign(1.0);
        meta_label.set_halign(gtk4::Align::End);
        meta_label.set_valign(gtk4::Align::Center);
        content.append(&meta_label);
    }

    pill.set_child(Some(&content));
    if actionable {
        // Slim centered beam at the leading edge, revealed by `.is-selected`.
        let beam = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        beam.add_css_class("keyriven-beam");
        beam.set_size_request(3, 20);
        beam.set_halign(gtk4::Align::Start);
        beam.set_valign(gtk4::Align::Center);
        beam.set_can_target(false);
        pill.add_overlay(&beam);
    }
    row.set_child(Some(&pill));
    row.update_property(&[gtk4::accessible::Property::Label(&copy.accessible)]);
    row
}

fn prune_clipboard_for_query(
    clipboard: &mut ClipboardStore,
    query: &str,
    retention_days: u32,
    now: u64,
) -> Option<String> {
    if query.trim_start().starts_with('~') {
        clipboard.prune(now, retention_days).err()
    } else {
        None
    }
}

fn refresh(st: &Rc<RefCell<Launcher>>) {
    // History access (`~`) persists pruning before rendering rows and surfaces
    // any write failure in the status line.
    let prune_error = {
        let mut l = st.borrow_mut();
        let query = l.entry.text().to_string();
        let retention = l.settings.clipboard_retention_days;
        prune_clipboard_for_query(
            &mut l.clipboard,
            &query,
            retention,
            clipboard::now_epoch_secs(),
        )
    };
    if let Some(err) = prune_error {
        set_status(
            &st.borrow(),
            Some(&format!("Clipboard history could not be saved: {err}")),
        );
    }
    // Compute rows from a snapshot, store them, then render.
    let rows = {
        let l = st.borrow();
        compute_rows(&l)
    };
    {
        let mut l = st.borrow_mut();
        l.rows = rows;
    }
    let l = st.borrow();
    render_rows_snap(&l);
}

fn compute_rows(l: &Launcher) -> Vec<RowKind> {
    let query = l.entry.text();
    let date = today_date();
    let ctx = RowContext {
        query: query.as_str(),
        apps: &l.apps,
        usage: &l.usage,
        quicklinks: &l.settings.quicklinks,
        snippets: &l.settings.snippets,
        favorites: &l.settings.favorites,
        clipboard_entries: l.clipboard.entries(),
        clipboard_enabled: l.settings.clipboard_history_enabled,
        clipboard_paused: l.settings.clipboard_history_paused,
        clipboard_background_available: l.clipboard_background_available,
        clipboard_retention_days: l.settings.clipboard_retention_days,
        now: clipboard::now_epoch_secs(),
        date: date.as_str(),
        engine_items: &l.engine_items,
        engine_pending: l.pending.is_some(),
        engine_notice: l.engine_notice.as_deref(),
        ai_pending: l.ai_tracker.is_pending(),
    };
    present::compute_rows_with_windows(&ctx, l.wm_enabled, &l.wm_windows, l.wm_notice.as_deref())
}

/// Natural height of one row at the palette's inner width.
fn row_natural_height(row: &gtk4::ListBoxRow) -> i32 {
    let (_, natural, _, _) = row.measure(gtk4::Orientation::Vertical, CARD_WIDTH);
    natural.max(1)
}

/// Size the viewport to whole rows only: at most six rows, and never a
/// partially visible row at rest. Heights are measured so larger font
/// scales grow the rows (and window) instead of clipping text.
fn update_list_viewport(l: &Launcher) {
    let mut heights = Vec::new();
    let mut i = 0;
    while let Some(row) = l.list.row_at_index(i) {
        heights.push(row_natural_height(&row));
        i += 1;
    }
    let total: i32 = heights.iter().sum();
    let first_six: i32 = heights.iter().take(VISIBLE_ROWS).sum();
    let height = if heights.len() > VISIBLE_ROWS {
        first_six
    } else {
        total
    }
    .max(1);
    l.scroller.set_propagate_natural_height(true);
    l.scroller.set_min_content_height(height);
    l.scroller.set_max_content_height(height);
    l.window.queue_resize();
}

/// Vertical offset and height of row `idx` inside the list, measured with
/// the same widths used for the viewport sizing.
fn row_bounds(l: &Launcher, idx: usize) -> (f64, f64) {
    let mut y = 0.0;
    let mut height = 0.0;
    for i in 0..=idx {
        let Some(row) = l.list.row_at_index(i as i32) else {
            break;
        };
        let h = f64::from(row_natural_height(&row));
        if i == idx {
            height = h;
        } else {
            y += h;
        }
    }
    (y, height)
}

/// Keep the selected row fully visible (and only whole rows on screen).
fn ensure_row_visible(l: &Launcher, idx: usize) {
    let adj = l.scroller.vadjustment();
    if idx == 0 {
        if adj.value() > 0.5 {
            adj.set_value(0.0);
        }
        return;
    }
    let page = adj.page_size();
    if page <= 0.0 {
        return;
    }
    let (y, h) = row_bounds(l, idx);
    let upper = adj.upper().max(page);
    let max_value = (upper - page).max(0.0);
    let mut value = adj.value();
    if y < value {
        value = y;
    } else if y + h > value + page + 0.5 {
        value = y + h - page;
    }
    let value = value.clamp(0.0, max_value);
    if (value - adj.value()).abs() > 0.5 {
        adj.set_value(value);
    }
}

fn on_row_selected(
    st: &Rc<RefCell<Launcher>>,
    list: &gtk4::ListBox,
    selected: Option<&gtk4::ListBoxRow>,
) {
    // Keep `.is-selected` in sync (the beam and soft inset pill key off it).
    let mut child = list.first_child();
    while let Some(widget) = child {
        if let Some(row) = widget.downcast_ref::<gtk4::ListBoxRow>() {
            if let Some(pill) = row.child() {
                if selected == Some(row) {
                    pill.add_css_class("is-selected");
                } else {
                    pill.remove_css_class("is-selected");
                }
            }
        }
        child = widget.next_sibling();
    }
    let l = st.borrow();
    let idx = selected.map(|row| row.index() as usize);
    let action = idx
        .and_then(|i| l.rows.get(i))
        .and_then(|kind| row_copy(kind, &l.apps).action);
    let hint = footer_hint(action);
    l.footer_action.set_text(hint.label);
    l.footer_keycap.set_text(hint.keycap);
    if let Some(i) = idx {
        ensure_row_visible(&l, i);
    }
}

fn render_rows_snap(l: &Launcher) {
    while let Some(child) = l.list.first_child() {
        l.list.remove(&child);
    }
    let mut first: Option<gtk4::ListBoxRow> = None;
    for kind in &l.rows {
        let copy = row_copy(kind, &l.apps);
        let row = make_row(kind, &copy, &l.icon_theme);
        if kind.actionable() && first.is_none() {
            first = Some(row.clone());
        }
        l.list.append(&row);
    }
    update_list_viewport(l);
    match first {
        Some(row) => {
            l.list.select_row(Some(&row));
        }
        None => {
            let hint = footer_hint(None);
            l.footer_action.set_text(hint.label);
            l.footer_keycap.set_text(hint.keycap);
        }
    }
}

// --- contextual action panel --------------------------------------------------

fn close_actions_panel(st: &Rc<RefCell<Launcher>>) {
    let popover = {
        let l = st.borrow();
        if !l.context_open && !l.actions_popover.is_visible() {
            return;
        }
        l.actions_popover.clone()
    };
    popover.popdown();
}

fn on_actions_closed(st: &Rc<RefCell<Launcher>>) {
    let (visible, active) = {
        let mut l = st.borrow_mut();
        l.context_open = false;
        l.context_kind = None;
        l.context_actions.clear();
        l.context_buttons.clear();
        l.context_index = 0;
        (l.window.is_visible(), l.window.is_active())
    };
    if visible && active && !st.borrow().help_open {
        focus_entry(st);
    }
}

fn open_actions_panel(st: &Rc<RefCell<Launcher>>) -> bool {
    let (kind, title, actions) = {
        let l = st.borrow();
        let idx = l
            .list
            .selected_row()
            .map(|row| row.index() as usize)
            .unwrap_or(0);
        let Some(kind) = l.rows.get(idx).cloned() else {
            return false;
        };
        if !kind.actionable() {
            return false;
        }
        let actions = context_actions(&kind, &l.apps, &l.settings.favorites);
        if actions.is_empty() {
            set_status(&l, Some("No actions for this result"));
            return false;
        }
        let title = row_copy(&kind, &l.apps).title;
        (kind, title, actions)
    };

    let mut buttons = Vec::new();
    {
        let mut l = st.borrow_mut();
        while let Some(child) = l.actions_box.first_child() {
            l.actions_box.remove(&child);
        }
        let heading = gtk4::Label::new(Some(&title));
        heading.add_css_class("keyriven-help-title");
        heading.set_xalign(0.0);
        heading.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        heading.set_max_width_chars(32);
        l.actions_box.append(&heading);
        for action in &actions {
            let btn = gtk4::Button::with_label(action.label);
            btn.set_halign(gtk4::Align::Fill);
            btn.set_focus_on_click(true);
            btn.add_css_class("keyriven-action-btn");
            let st_cb = st.clone();
            let kind_cb = kind.clone();
            let id = action.id;
            btn.connect_clicked(move |_| {
                perform_context_action(&st_cb, kind_cb.clone(), id);
            });
            l.actions_box.append(&btn);
            buttons.push(btn);
        }
        l.context_kind = Some(kind);
        l.context_actions = actions;
        l.context_buttons = buttons.clone();
        l.context_index = 0;
        l.context_open = true;
        l.actions_popover.popup();
    }
    if let Some(first) = buttons.first() {
        let first = first.clone();
        glib::idle_add_local_once(move || {
            if first.is_realized() {
                first.grab_focus();
            }
        });
    }
    true
}

fn cycle_context_action(st: &Rc<RefCell<Launcher>>, delta: i32) {
    let (buttons, current) = {
        let l = st.borrow();
        (l.context_buttons.clone(), l.context_index)
    };
    if buttons.is_empty() {
        return;
    }
    let count = buttons.len() as i32;
    let next = ((current as i32 + delta).rem_euclid(count)) as usize;
    {
        let mut l = st.borrow_mut();
        l.context_index = next;
    }
    if let Some(btn) = buttons.get(next) {
        btn.grab_focus();
    }
}

fn activate_focused_action(st: &Rc<RefCell<Launcher>>) {
    let (kind, id) = {
        let l = st.borrow();
        let Some(kind) = l.context_kind.clone() else {
            return;
        };
        let Some(action) = l.context_actions.get(l.context_index) else {
            return;
        };
        (kind, action.id)
    };
    perform_context_action(st, kind, id);
}

fn on_actions_key(st: &Rc<RefCell<Launcher>>, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
    let alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
    let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
    let forward_char = |ch: Option<char>| -> bool {
        let Some(ch) = ch.filter(|c| !c.is_control()) else {
            return false;
        };
        close_actions_panel(st);
        let entry = st.borrow().entry.clone();
        let mut text = entry.text().to_string();
        text.push(ch);
        entry.set_text(&text);
        entry.set_position(-1);
        focus_entry(st);
        true
    };
    match key {
        gdk::Key::Escape => {
            close_actions_panel(st);
            focus_entry(st);
            true
        }
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
            let delta = if key == gdk::Key::ISO_Left_Tab || shift {
                -1
            } else {
                1
            };
            cycle_context_action(st, delta);
            true
        }
        gdk::Key::Down | gdk::Key::KP_Down | gdk::Key::Right | gdk::Key::KP_Right => {
            cycle_context_action(st, 1);
            true
        }
        gdk::Key::Up | gdk::Key::KP_Up | gdk::Key::Left | gdk::Key::KP_Left => {
            cycle_context_action(st, -1);
            true
        }
        gdk::Key::Return | gdk::Key::KP_Enter => {
            activate_focused_action(st);
            true
        }
        gdk::Key::comma if ctrl => {
            close_actions_panel(st);
            open_settings(st);
            true
        }
        gdk::Key::q if ctrl => {
            hide_launcher(st);
            true
        }
        gdk::Key::BackSpace if !ctrl && !alt => {
            close_actions_panel(st);
            let entry = st.borrow().entry.clone();
            let text = entry.text().to_string();
            let mut chars: Vec<char> = text.chars().collect();
            chars.pop();
            let trimmed: String = chars.into_iter().collect();
            entry.set_text(&trimmed);
            entry.set_position(-1);
            focus_entry(st);
            true
        }
        _ if !ctrl && !alt => forward_char(key.to_unicode()),
        _ => false,
    }
}

fn copy_launcher_text(l: &Launcher, text: &str) {
    let display = gtk4::prelude::RootExt::display(&l.window);
    display.clipboard().set_text(text);
}

fn open_path_with_default(path: &str) -> bool {
    let file = gio::File::for_path(path);
    gio::AppInfo::launch_default_for_uri(&file.uri(), gio::AppLaunchContext::NONE).is_ok()
}

fn reveal_path(path: &str) -> bool {
    let file = gio::File::for_path(path);
    let target = file.parent().unwrap_or(file);
    gio::AppInfo::launch_default_for_uri(&target.uri(), gio::AppLaunchContext::NONE).is_ok()
}

fn toggle_favorite_action(st: &Rc<RefCell<Launcher>>, kind: &RowKind, add: bool) {
    let target = {
        let l = st.borrow();
        favorite_target(kind, &l.apps)
    };
    let Some((fav_kind, key)) = target else {
        return;
    };
    let mut saved = true;
    {
        let mut l = st.borrow_mut();
        if add {
            if !l
                .settings
                .favorites
                .iter()
                .any(|fav| fav.kind == fav_kind && fav.key == key)
            {
                l.settings.favorites.push(FavoriteRef {
                    kind: fav_kind.to_string(),
                    key: key.clone(),
                });
            }
        } else {
            l.settings
                .favorites
                .retain(|fav| !(fav.kind == fav_kind && fav.key == key));
        }
        if l.settings.save().is_err() {
            saved = false;
        }
    }
    refresh(st);
    let l = st.borrow();
    let text = if !saved {
        "Could not save favorites".to_string()
    } else if add {
        "Added to Favorites".to_string()
    } else {
        "Removed from Favorites".to_string()
    };
    set_status(&l, Some(&text));
}

fn perform_context_action(st: &Rc<RefCell<Launcher>>, kind: RowKind, action_id: &str) {
    match action_id {
        "add_favorite" => {
            close_actions_panel(st);
            toggle_favorite_action(st, &kind, true);
            return;
        }
        "remove_favorite" => {
            close_actions_panel(st);
            toggle_favorite_action(st, &kind, false);
            return;
        }
        _ => {}
    }
    close_actions_panel(st);
    match kind {
        RowKind::App(_) => {
            if matches!(action_id, "open_app") {
                if let Some(idx) = st.borrow().rows.iter().position(|row| row == &kind) {
                    activate_row(st, idx);
                }
            }
        }
        RowKind::QuickLink(_, url) => match action_id {
            "open_url" => {
                let win = st.borrow().window.clone();
                gtk4::show_uri(Some(&win), &url, 0);
                hide_launcher(st);
            }
            "copy_url" => {
                let l = st.borrow();
                copy_launcher_text(&l, &url);
                set_status(&l, Some("Copied URL to clipboard"));
            }
            _ => {}
        },
        RowKind::Snippet { name, rendered } => match action_id {
            "copy" => {
                let l = st.borrow();
                copy_launcher_text(&l, &rendered);
                set_status(&l, Some(&format!("Copied snippet !{name} to clipboard")));
            }
            "preview" => {
                let l = st.borrow();
                show_detail(&l, &rendered);
                set_status(&l, Some(&format!("Snippet !{name}")));
            }
            _ => {}
        },
        RowKind::Clipboard { id, text, .. } => match action_id {
            "copy" => {
                let l = st.borrow();
                copy_launcher_text(&l, &text);
                set_status(&l, Some("Copied to clipboard"));
            }
            "preview" => {
                let l = st.borrow();
                show_detail(&l, &text);
                set_status(&l, Some("Clipboard entry"));
            }
            "pin_clipboard" | "unpin_clipboard" => {
                let pinned = action_id == "pin_clipboard";
                let result = {
                    let mut l = st.borrow_mut();
                    let retention = l.settings.clipboard_retention_days;
                    l.clipboard
                        .set_pinned(&id, pinned, clipboard::now_epoch_secs(), retention)
                };
                refresh(st);
                let l = st.borrow();
                let message = match result {
                    Ok(()) if pinned => "Pinned clipboard entry".to_string(),
                    Ok(()) => "Unpinned clipboard entry".to_string(),
                    Err(err) => err,
                };
                set_status(&l, Some(&message));
            }
            "delete_clipboard" => {
                let result = {
                    let mut l = st.borrow_mut();
                    l.clipboard.delete(&id)
                };
                let message = match result {
                    Ok(true) => "Deleted clipboard entry".to_string(),
                    Ok(false) => "Clipboard entry was already gone".to_string(),
                    Err(err) => err,
                };
                refresh(st);
                let l = st.borrow();
                set_status(&l, Some(&message));
            }
            "clear_clipboard" => open_clear_clipboard_confirm(st),
            _ => {}
        },
        RowKind::Command { id, prefix, .. } => {
            if action_id == "open_command" {
                activate_command(st, &id, &prefix);
            }
        }
        RowKind::Window { id, .. } => {
            let outcome = {
                let mut l = st.borrow_mut();
                l.wm.action(Some(&id), action_id, std::process::id())
            };
            match outcome {
                Ok(()) => {
                    if action_id == "focus_window" || action_id == "close_window" {
                        hide_launcher(st);
                    } else {
                        let mut l = st.borrow_mut();
                        refresh_wm_snapshot(&mut l);
                        drop(l);
                        refresh(st);
                    }
                }
                Err(err) => {
                    let l = st.borrow();
                    set_status(&l, Some(&err));
                }
            }
        }
        RowKind::Engine(item) => match action_id {
            "open_file" | "reveal_file" => {
                if action_id == "open_file" && !is_file_engine_item(&item) {
                    return;
                }
                let ok = if action_id == "reveal_file" {
                    reveal_path(&item.value)
                } else {
                    open_path_with_default(&item.value)
                };
                if ok {
                    hide_launcher(st);
                } else {
                    let l = st.borrow();
                    set_status(
                        &l,
                        Some(if action_id == "reveal_file" {
                            "Could not reveal that file in its folder"
                        } else {
                            "Could not open that file"
                        }),
                    );
                }
            }
            "copy_path" => {
                let l = st.borrow();
                copy_launcher_text(&l, &item.value);
                set_status(&l, Some("Copied path to clipboard"));
            }
            "copy" => {
                let l = st.borrow();
                copy_launcher_text(&l, &item.value);
                if item.subtitle == "Calculator" {
                    set_status(&l, Some(&format!("Copied to clipboard: {}", item.value)));
                } else {
                    set_status(&l, Some("Copied to clipboard"));
                }
            }
            "preview" => {
                let l = st.borrow();
                show_detail(&l, &item.value);
                set_status(&l, Some(&item.subtitle));
            }
            _ => {}
        },
        RowKind::AiAnswer(answer) => match action_id {
            "copy" => {
                let l = st.borrow();
                copy_launcher_text(&l, &answer);
                set_status(&l, Some("Copied AI answer to clipboard"));
            }
            "preview" => {
                let l = st.borrow();
                show_detail(&l, &answer);
                set_status(&l, Some("Answer from your AI provider"));
            }
            _ => {}
        },
        RowKind::AiSubmit | RowKind::Status(_) => {}
    }
}

fn open_clear_clipboard_confirm(st: &Rc<RefCell<Launcher>>) {
    let window = {
        let mut l = st.borrow_mut();
        l.open_dialogs += 1;
        l.window.clone()
    };
    let dialog = gtk4::Dialog::new();
    dialog.set_transient_for(Some(&window));
    dialog.set_modal(true);
    dialog.set_title(Some("Clear clipboard history"));
    dialog.set_default_size(440, -1);
    let content = dialog.content_area();
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    let label = gtk4::Label::new(Some(
        "Clear all saved clipboard history, including pinned entries? This cannot be undone.",
    ));
    label.set_wrap(true);
    label.set_max_width_chars(52);
    label.set_xalign(0.0);
    content.append(&label);
    dialog.add_button("Cancel", gtk4::ResponseType::Cancel);
    dialog.add_button("Clear", gtk4::ResponseType::Ok);
    let st2 = st.clone();
    dialog.connect_response(move |d, response| {
        if response == gtk4::ResponseType::Ok {
            let result = { st2.borrow_mut().clipboard.clear() };
            let message = match result {
                Ok(0) => "Clipboard history was already empty".to_string(),
                Ok(_) => "Cleared saved clipboard history".to_string(),
                Err(err) => format!("Could not clear clipboard history: {err}"),
            };
            refresh(&st2);
            let l = st2.borrow();
            set_status(&l, Some(&message));
        }
        d.close();
    });
    let st3 = st.clone();
    dialog.connect_destroy(move |_| {
        {
            let mut l = st3.borrow_mut();
            l.open_dialogs = l.open_dialogs.saturating_sub(1);
        }
        focus_entry(&st3);
    });
    dialog.present();
}

fn activate_command(st: &Rc<RefCell<Launcher>>, id: &str, prefix: &str) {
    let entry = st.borrow().entry.clone();
    entry.set_text(prefix);
    entry.set_position(-1);
    focus_entry(st);
    let usage = {
        let mut l = st.borrow_mut();
        l.usage.record_success(id, clipboard::now_epoch_secs());
        l.usage.clone()
    };
    save_usage(&usage);
}

type ClipboardDone = Rc<dyn Fn(Result<String, String>)>;

fn capture_clipboard_from(
    st: Rc<RefCell<Launcher>>,
    clip: gdk::Clipboard,
    source: &'static str,
    done: Option<ClipboardDone>,
) {
    let mime_types: Vec<String> = clip
        .formats()
        .mime_types()
        .into_iter()
        .map(|mime| mime.to_string())
        .collect();
    if clipboard::sensitive_formats(&mime_types) {
        if let Some(done) = done {
            done(Err(
                "Clipboard content is marked sensitive; not captured".to_string()
            ));
        }
        return;
    }
    clip.read_text_async(gio::Cancellable::NONE, move |result| {
        let outcome = match result {
            Ok(Some(text)) => {
                let outcome = {
                    let mut l = st.borrow_mut();
                    let enabled = l.settings.clipboard_history_enabled;
                    let paused = l.settings.clipboard_history_paused;
                    let exclusions = l.settings.clipboard_exclusions.clone();
                    let retention = l.settings.clipboard_retention_days;
                    let outcome = l.clipboard.record(
                        text.as_str(),
                        source,
                        false,
                        enabled,
                        paused,
                        &exclusions,
                        clipboard::now_epoch_secs(),
                        retention,
                    );
                    outcome
                };
                if outcome.recorded {
                    let should_refresh = {
                        let l = st.borrow();
                        l.window.is_visible() && l.entry.text().starts_with('~')
                    };
                    if should_refresh {
                        refresh(&st);
                    }
                    Ok("Captured clipboard text".to_string())
                } else {
                    let reason = match outcome.reason {
                        Some("disabled") => "Clipboard history is off",
                        Some("paused") => "Clipboard capture is paused",
                        Some("too_large") => "Clipboard text is too large to save",
                        Some("excluded") => "Clipboard text matched an exclusion",
                        Some("empty") | Some("not_text") => "Clipboard has no plain text",
                        Some("bounds") => "Clipboard history is full of pinned items",
                        _ => "Clipboard text was not captured",
                    };
                    Err(reason.to_string())
                }
            }
            Ok(None) => Err("Clipboard has no plain text".to_string()),
            Err(_) => Err("Could not read the clipboard".to_string()),
        };
        if let Some(done) = done {
            done(outcome);
        }
    });
}

// --- activation --------------------------------------------------------------

fn activate_row(st: &Rc<RefCell<Launcher>>, idx: usize) {
    let kind = {
        let l = st.borrow();
        l.rows.get(idx).cloned()
    };
    let Some(kind) = kind else { return };
    match kind {
        RowKind::App(id) => {
            let ok = launch_app(&id);
            if ok {
                let usage = {
                    let mut l = st.borrow_mut();
                    l.usage.record_success(&id, clipboard::now_epoch_secs());
                    l.usage.clone()
                };
                save_usage(&usage);
            }
            if ok {
                hide_launcher(st);
            } else {
                set_status(&st.borrow(), Some("Failed to launch that app"));
            }
        }
        RowKind::QuickLink(_, url) => {
            let win = st.borrow().window.clone();
            gtk4::show_uri(Some(&win), &url, 0);
            hide_launcher(st);
        }
        RowKind::Snippet { rendered, .. } => {
            let l = st.borrow();
            let display = gtk4::prelude::RootExt::display(&l.window);
            display.clipboard().set_text(&rendered);
            set_status(&l, Some("Copied snippet to clipboard"));
        }
        RowKind::Clipboard { text, .. } => {
            let l = st.borrow();
            let display = gtk4::prelude::RootExt::display(&l.window);
            display.clipboard().set_text(&text);
            set_status(&l, Some("Copied to clipboard"));
        }
        RowKind::Command { id, prefix, .. } => activate_command(st, &id, &prefix),
        RowKind::Window { id, .. } => {
            let outcome = {
                let mut l = st.borrow_mut();
                l.wm.action(Some(&id), "focus_window", std::process::id())
            };
            match outcome {
                Ok(()) => hide_launcher(st),
                Err(err) => {
                    let l = st.borrow();
                    set_status(&l, Some(&err));
                }
            }
        }
        RowKind::Engine(item) => match item.action {
            Action::Copy => {
                let l = st.borrow();
                let display = gtk4::prelude::RootExt::display(&l.window);
                display.clipboard().set_text(&item.value);
                set_status(&l, Some(&format!("Copied to clipboard: {}", item.value)));
            }
            Action::Display => {
                let l = st.borrow();
                show_detail(&l, &item.value);
                set_status(&l, Some(&item.subtitle));
            }
            Action::Confirm => open_confirm(st, item),
        },
        RowKind::AiSubmit => {
            let text = st.borrow().entry.text().to_string();
            submit_ai(st, &text);
        }
        RowKind::AiAnswer(answer) => {
            let l = st.borrow();
            show_detail(&l, &answer);
            set_status(&l, Some("Answer from your AI provider"));
        }
        RowKind::Status(_) => {}
    }
}

// --- engine --------------------------------------------------------------------

fn engine_search(st: &Rc<RefCell<Launcher>>, query: &str) {
    let engine = st.borrow().engine.clone();
    match engine.search(query) {
        Ok(id) => {
            let mut l = st.borrow_mut();
            l.pending = Some((id, Instant::now(), PendingKind::Search));
            l.engine_items.clear();
            l.engine_notice = None;
            set_status(&l, Some("Asking engine…"));
            drop(l);
            refresh(st);
        }
        Err(e) => {
            let mut l = st.borrow_mut();
            l.engine_notice = Some(format!("Engine unavailable: {e}"));
            clear_progress_status(&l);
            drop(l);
            refresh(st);
        }
    }
}

fn poll_channels(st: &Rc<RefCell<Launcher>>) {
    // Engine events.
    let mut changed = false;
    loop {
        let event = { st.borrow().engine.try_recv() };
        match event {
            Some(EngineEvent::Response(resp)) => {
                let mut l = st.borrow_mut();
                let is_current = l.pending.map(|(id, ..)| id == resp.id).unwrap_or(false);
                if !is_current {
                    continue; // stale id: ignore per contract
                }
                l.pending = None;
                clear_progress_status(&l);
                if let Some(err) = resp.error {
                    l.engine_notice = Some(err);
                    l.engine_items.clear();
                } else {
                    l.engine_items = resp.items;
                    l.engine_notice = None;
                }
                changed = true;
            }
            Some(EngineEvent::Exited) => {
                let mut l = st.borrow_mut();
                if let Some((_, _, kind)) = l.pending.take() {
                    // A run that lost its engine has an unknown outcome:
                    // withdraw the confirm row so it is not re-offered, and
                    // warn instead of implying a simple retry.
                    if kind == PendingKind::Run {
                        l.engine_items.clear();
                    }
                    l.engine_notice = Some(kind.exited_message());
                    clear_progress_status(&l);
                    changed = true;
                }
            }
            None => break,
        }
    }
    // Engine timeout. The deadline depends on the request kind (see
    // engine::PendingKind): `search` waits beyond the engine's 5 s search
    // maximum, a confirmed `run` beyond its 120 s shell / 60 s MCP maxima,
    // so legitimate operations are never raced by a flat 5 s deadline.
    {
        let mut l = st.borrow_mut();
        if let Some((_, started, kind)) = l.pending {
            if kind.timed_out(started, Instant::now()) {
                l.pending = None;
                // The confirmed operation may have run anyway: withdraw its
                // confirm row so it is not re-offered for a blind rerun.
                if kind == PendingKind::Run {
                    l.engine_items.clear();
                }
                l.engine_notice = Some(kind.timeout_message());
                clear_progress_status(&l);
                changed = true;
            }
        }
    }
    // AI results. Each message carries the generation it was submitted
    // under; anything whose generation is no longer current (the query
    // changed or the launcher was hidden since submission) is stale and
    // dropped without touching newer state.
    loop {
        let tagged = { st.borrow().ai_rx.try_recv() };
        match tagged {
            Ok((generation, result)) => {
                let mut l = st.borrow_mut();
                if !l.ai_tracker.complete(generation) {
                    continue; // stale: never show, never clear newer pending
                }
                // Current, but re-check the route in case the text changed
                // without a generation bump reaching us (defensive; every
                // change bumps, so this normally agrees).
                let still_ai = crate::search::route(&l.entry.text()) == crate::search::Route::Ai;
                if still_ai {
                    match result {
                        Ok(answer) => {
                            l.rows = vec![RowKind::AiAnswer(answer.clone())];
                            show_detail(&l, &answer);
                            set_status(&l, Some("AI answer — Esc to close"));
                            render_rows_snap(&l);
                        }
                        Err(msg) => {
                            l.rows = vec![RowKind::Status(msg)];
                            render_rows_snap(&l);
                        }
                    }
                }
                changed = false; // already rendered (or deliberately dropped)
            }
            Err(_) => break,
        }
    }
    if changed {
        refresh(st);
    }
}

// --- dialogs -------------------------------------------------------------------

fn open_confirm(st: &Rc<RefCell<Launcher>>, item: EngineItem) {
    let window = {
        let mut l = st.borrow_mut();
        l.open_dialogs += 1;
        l.window.clone()
    };
    let dialog = gtk4::Dialog::new();
    dialog.set_transient_for(Some(&window));
    dialog.set_modal(true);
    dialog.set_title(Some("Confirm"));
    dialog.set_default_size(480, -1);
    let content = dialog.content_area();
    let title = gtk4::Label::new(Some(&item.title));
    title.set_xalign(0.0);
    title.set_wrap(true);
    title.add_css_class("title-2");
    let subtitle = gtk4::Label::new(Some(&item.subtitle));
    subtitle.set_xalign(0.0);
    subtitle.set_wrap(true);
    subtitle.add_css_class("dim-label");
    content.append(&title);
    content.append(&subtitle);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    dialog.add_button("Cancel", gtk4::ResponseType::Cancel);
    dialog.add_button("Confirm", gtk4::ResponseType::Ok);

    let st2 = st.clone();
    let value = item.value.clone();
    dialog.connect_response(move |d, response| {
        if response == gtk4::ResponseType::Ok {
            // Send the opaque token unchanged, per contract.
            let engine = st2.borrow().engine.clone();
            match engine.run(&value) {
                Ok(id) => {
                    let mut l = st2.borrow_mut();
                    l.pending = Some((id, Instant::now(), PendingKind::Run));
                    set_status(&l, Some("Running…"));
                }
                Err(e) => {
                    let mut l = st2.borrow_mut();
                    l.engine_notice = Some(format!("Engine unavailable: {e}"));
                }
            }
            refresh(&st2);
        }
        d.close();
    });
    let st3 = st.clone();
    dialog.connect_destroy(move |_| {
        {
            let mut l = st3.borrow_mut();
            l.open_dialogs = l.open_dialogs.saturating_sub(1);
        }
        focus_entry(&st3);
    });
    dialog.present();
}

fn refresh_clipboard_manager(
    st: &Rc<RefCell<Launcher>>,
    list: &gtk4::ListBox,
    search: &gtk4::Entry,
    status: &gtk4::Label,
    summary: &gtk4::Label,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let query = search.text().to_string();
    let now = clipboard::now_epoch_secs();
    let prune_error = {
        let mut l = st.borrow_mut();
        let retention = l.settings.clipboard_retention_days;
        l.clipboard.prune(now, retention).err()
    };
    if let Some(err) = prune_error {
        status.set_text(&format!("Clipboard history could not be saved: {err}"));
    }
    let (entries, total_stored, total_bytes) = {
        let l = st.borrow();
        let entries: Vec<crate::clipboard::ClipboardEntry> = l
            .clipboard
            .visible_entries(&query, now, l.settings.clipboard_retention_days)
            .into_iter()
            .cloned()
            .collect();
        (entries, l.clipboard.len(), l.clipboard.total_bytes())
    };
    summary.set_text(&format!(
        "{} shown · {} stored · {} bytes · stored only on this computer",
        entries.len(),
        total_stored,
        total_bytes
    ));
    if entries.is_empty() {
        let empty = gtk4::Label::new(Some(if query.trim().is_empty() {
            "No clipboard history yet."
        } else {
            "No matching clipboard entries."
        }));
        empty.set_xalign(0.0);
        empty.add_css_class("dim-label");
        empty.set_margin_top(6);
        empty.set_margin_bottom(6);
        let row = gtk4::ListBoxRow::new();
        row.set_activatable(false);
        row.set_selectable(false);
        row.set_can_focus(false);
        row.set_child(Some(&empty));
        list.append(&row);
        return;
    }
    for entry in entries {
        let row = gtk4::ListBoxRow::new();
        row.set_activatable(false);
        row.set_selectable(false);
        row.set_can_focus(false);
        let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        hbox.set_margin_top(4);
        hbox.set_margin_bottom(4);
        hbox.set_margin_start(4);
        hbox.set_margin_end(4);
        let title_line = entry
            .text
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or(&entry.text)
            .trim();
        let preview: String = if title_line.chars().count() > 48 {
            title_line.chars().take(48).collect::<String>() + "…"
        } else {
            title_line.to_string()
        };
        let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        text_col.set_hexpand(true);
        let title = gtk4::Label::new(Some(&preview));
        title.set_xalign(0.0);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        let sub_text = if entry.pinned {
            "Pinned · kept until unpinned or cleared".to_string()
        } else {
            format!("Local clipboard · {}", entry.source)
        };
        let sub = gtk4::Label::new(Some(&sub_text));
        sub.set_xalign(0.0);
        sub.add_css_class("dim-label");
        text_col.append(&title);
        text_col.append(&sub);
        hbox.append(&text_col);

        let copy_btn = gtk4::Button::with_label("Copy");
        copy_btn.set_valign(gtk4::Align::Center);
        copy_btn.update_property(&[gtk4::accessible::Property::Label(&format!(
            "Copy clipboard entry: {preview}"
        ))]);
        {
            let st_copy = st.clone();
            let text = entry.text.clone();
            let status = status.clone();
            copy_btn.connect_clicked(move |_| {
                let window = st_copy.borrow().window.clone();
                let display = gtk4::prelude::RootExt::display(&window);
                display.clipboard().set_text(&text);
                status.set_text("Copied clipboard entry to the clipboard.");
            });
        }
        hbox.append(&copy_btn);

        let pin_label = if entry.pinned { "Unpin" } else { "Pin" };
        let pin_btn = gtk4::Button::with_label(pin_label);
        pin_btn.set_valign(gtk4::Align::Center);
        pin_btn.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{pin_label} clipboard entry: {preview}"
        ))]);
        {
            let st_cb = st.clone();
            let list_cb = list.clone();
            let search_cb = search.clone();
            let status_cb = status.clone();
            let summary_cb = summary.clone();
            let id = entry.id.clone();
            let new_pinned = !entry.pinned;
            pin_btn.connect_clicked(move |_| {
                let result = {
                    let mut l = st_cb.borrow_mut();
                    let retention = l.settings.clipboard_retention_days;
                    l.clipboard
                        .set_pinned(&id, new_pinned, clipboard::now_epoch_secs(), retention)
                };
                match result {
                    Ok(()) => {
                        status_cb.set_text(if new_pinned {
                            "Pinned clipboard entry."
                        } else {
                            "Unpinned clipboard entry."
                        });
                    }
                    Err(err) => status_cb.set_text(&err),
                }
                refresh_clipboard_manager(&st_cb, &list_cb, &search_cb, &status_cb, &summary_cb);
            });
        }
        hbox.append(&pin_btn);

        let delete_btn = gtk4::Button::with_label("Delete");
        delete_btn.set_valign(gtk4::Align::Center);
        delete_btn.update_property(&[gtk4::accessible::Property::Label(&format!(
            "Delete clipboard entry: {preview}"
        ))]);
        {
            let st_cb = st.clone();
            let list_cb = list.clone();
            let search_cb = search.clone();
            let status_cb = status.clone();
            let summary_cb = summary.clone();
            let id = entry.id.clone();
            delete_btn.connect_clicked(move |_| {
                let result = {
                    let mut l = st_cb.borrow_mut();
                    l.clipboard.delete(&id)
                };
                status_cb.set_text(&match result {
                    Ok(true) => "Deleted clipboard entry.".to_string(),
                    Ok(false) => "Clipboard entry was already gone.".to_string(),
                    Err(err) => format!("Could not delete clipboard entry: {err}"),
                });
                refresh_clipboard_manager(&st_cb, &list_cb, &search_cb, &status_cb, &summary_cb);
            });
        }
        hbox.append(&delete_btn);
        row.set_child(Some(&hbox));
        list.append(&row);
    }
}

fn open_settings(st: &Rc<RefCell<Launcher>>) {
    close_help(st);
    let (window, settings, session, executable) = {
        let mut l = st.borrow_mut();
        l.open_dialogs += 1;
        (
            l.window.clone(),
            l.settings.clone(),
            l.session.clone(),
            l.executable.clone(),
        )
    };
    let status_runner = ProcessGSettings::new();
    let initial_shortcut_status =
        current_shortcut_status(&settings, &session, &status_runner, &executable);
    let dialog = gtk4::Dialog::new();
    dialog.set_transient_for(Some(&window));
    dialog.set_modal(true);
    dialog.set_title(Some("Keyriven Settings"));
    dialog.set_default_size(640, 760);

    let content = dialog.content_area();
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    content.set_spacing(12);
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    let body_scroll = gtk4::ScrolledWindow::new();
    body_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    body_scroll.set_propagate_natural_height(true);
    body_scroll.set_max_content_height(620);
    body_scroll.set_child(Some(&body));
    body.append(&body_scroll);

    let grid = gtk4::Grid::new();
    grid.set_row_spacing(10);
    grid.set_column_spacing(12);
    grid.set_column_homogeneous(false);

    let scheme_drop = gtk4::DropDown::from_strings(&["System", "Light", "Dark"]);
    scheme_drop.set_selected(match settings.color_scheme {
        ColorScheme::System => 0,
        ColorScheme::Light => 1,
        ColorScheme::Dark => 2,
    });
    // Stored keys stay blue|teal|rose; the default "blue" key now renders
    // as the palette's lavender accent, so label it honestly.
    let accent_drop = gtk4::DropDown::from_strings(&["Lavender", "Teal", "Rose"]);
    accent_drop.set_selected(match settings.accent {
        Accent::Blue => 0,
        Accent::Teal => 1,
        Accent::Rose => 2,
    });
    let base_entry = gtk4::Entry::new();
    base_entry.set_text(&settings.ai_base_url);
    base_entry.set_hexpand(true);
    let model_entry = gtk4::Entry::new();
    model_entry.set_text(&settings.ai_model);
    model_entry.set_hexpand(true);

    let ql_text = gtk4::TextView::new();
    ql_text.set_wrap_mode(gtk4::WrapMode::WordChar);
    ql_text.set_hexpand(true);
    let ql_initial: Vec<String> = settings
        .quicklinks
        .iter()
        .map(|q| {
            if q.alias.is_empty() {
                format!("{} | {}", q.label, q.url)
            } else {
                format!("{} | {} | {}", q.label, q.url, q.alias)
            }
        })
        .collect();
    ql_text.buffer().set_text(&ql_initial.join("\n"));
    let ql_scroll = gtk4::ScrolledWindow::new();
    ql_scroll.set_child(Some(&ql_text));
    ql_scroll.set_min_content_height(80);
    ql_scroll.set_propagate_natural_height(true);

    let snippet_text = gtk4::TextView::new();
    snippet_text.set_wrap_mode(gtk4::WrapMode::WordChar);
    snippet_text.set_hexpand(true);
    let snippet_initial: Vec<String> = settings.snippets.iter().map(snippet_to_line).collect();
    snippet_text.buffer().set_text(&snippet_initial.join("\n"));
    let snippet_scroll = gtk4::ScrolledWindow::new();
    snippet_scroll.set_child(Some(&snippet_text));
    snippet_scroll.set_min_content_height(70);
    snippet_scroll.set_propagate_natural_height(true);

    let clipboard_enabled_check =
        gtk4::CheckButton::with_label("Save local clipboard history (opt-in, text only)");
    clipboard_enabled_check.set_active(settings.clipboard_history_enabled);
    let clipboard_paused_check = gtk4::CheckButton::with_label("Pause clipboard capture");
    clipboard_paused_check.set_active(settings.clipboard_history_paused);
    let clipboard_retention_spin = gtk4::SpinButton::with_range(
        MIN_CLIPBOARD_RETENTION_DAYS as f64,
        MAX_CLIPBOARD_RETENTION_DAYS as f64,
        1.0,
    );
    clipboard_retention_spin.set_numeric(true);
    clipboard_retention_spin.set_value(settings.clipboard_retention_days as f64);
    clipboard_retention_spin.update_property(&[gtk4::accessible::Property::Label(
        "Clipboard retention days for unpinned entries (1 to 365)",
    )]);
    clipboard_retention_spin.set_halign(gtk4::Align::Start);
    let clipboard_exclusions_text = gtk4::TextView::new();
    clipboard_exclusions_text.set_wrap_mode(gtk4::WrapMode::WordChar);
    clipboard_exclusions_text.set_hexpand(true);
    clipboard_exclusions_text
        .buffer()
        .set_text(&settings.clipboard_exclusions.join("\n"));
    let clipboard_exclusions_scroll = gtk4::ScrolledWindow::new();
    clipboard_exclusions_scroll.set_child(Some(&clipboard_exclusions_text));
    clipboard_exclusions_scroll.set_min_content_height(48);
    clipboard_exclusions_scroll.set_propagate_natural_height(true);
    let clipboard_status = gtk4::Label::new(Some(""));
    clipboard_status.set_xalign(0.0);
    clipboard_status.set_wrap(true);
    clipboard_status.add_css_class("dim-label");
    let clipboard_search = gtk4::Entry::new();
    clipboard_search.set_placeholder_text(Some("Search local clipboard history"));
    clipboard_search.update_property(&[gtk4::accessible::Property::Label(
        "Search local clipboard history",
    )]);
    let clipboard_clear_btn = gtk4::Button::with_label("Clear clipboard history");
    let clipboard_summary = gtk4::Label::new(Some(""));
    clipboard_summary.set_xalign(0.0);
    clipboard_summary.set_wrap(true);
    clipboard_summary.add_css_class("dim-label");
    let clipboard_list = gtk4::ListBox::new();
    clipboard_list.set_selection_mode(gtk4::SelectionMode::None);
    clipboard_list.set_can_focus(false);
    clipboard_list.update_property(&[gtk4::accessible::Property::Label(
        "Local clipboard history entries",
    )]);
    let clipboard_list_scroll = gtk4::ScrolledWindow::new();
    clipboard_list_scroll.set_child(Some(&clipboard_list));
    clipboard_list_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    clipboard_list_scroll.set_min_content_height(150);
    clipboard_list_scroll.set_propagate_natural_height(true);
    let clipboard_capture_btn = gtk4::Button::with_label("Capture current clipboard");
    clipboard_capture_btn.update_property(&[gtk4::accessible::Property::Label(
        "Capture current clipboard while Keyriven is focused",
    )]);

    let shortcut_status = gtk4::Label::new(Some(&initial_shortcut_status));
    shortcut_status.set_xalign(0.0);
    shortcut_status.set_wrap(true);
    shortcut_status.set_hexpand(true);
    let change_shortcut_btn = gtk4::Button::with_label("Change shortcut…");
    change_shortcut_btn.set_visible(session.is_gnome());
    let shortcut_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    shortcut_row.append(&shortcut_status);
    shortcut_row.append(&change_shortcut_btn);
    let autostart_check =
        gtk4::CheckButton::with_label("Start Keyriven with my desktop session (login)");
    autostart_check.set_active(settings.autostart_enabled);
    let wm_btn = gtk4::Button::with_label("Window Management…");
    {
        let st_wm = st.clone();
        wm_btn.connect_clicked(move |_| open_window_mgmt_settings(&st_wm));
    }

    let mut row = 0;
    let mut add_row = |label_text: &str, widget: &gtk4::Widget| {
        let label = gtk4::Label::new(Some(label_text));
        label.set_xalign(0.0);
        grid.attach(&label, 0, row, 1, 1);
        grid.attach(widget, 1, row, 1, 1);
        row += 1;
    };
    add_row("Color scheme", scheme_drop.upcast_ref());
    add_row("Accent", accent_drop.upcast_ref());
    add_row("AI base URL", base_entry.upcast_ref());
    add_row("AI model", model_entry.upcast_ref());
    add_row("Quicklinks", ql_scroll.upcast_ref());
    add_row("Snippets", snippet_scroll.upcast_ref());
    add_row("Toggle shortcut", shortcut_row.upcast_ref());
    add_row("Start on login", autostart_check.upcast_ref());
    add_row("Window management", wm_btn.upcast_ref());
    body.append(&grid);

    let clipboard_heading = gtk4::Label::new(Some("Local clipboard history (opt-in)"));
    clipboard_heading.set_xalign(0.0);
    clipboard_heading.add_css_class("keyriven-help-title");
    body.append(&clipboard_heading);
    body.append(&clipboard_enabled_check);
    body.append(&clipboard_paused_check);
    let retention_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let retention_label = gtk4::Label::new(Some("Retention for unpinned entries (days, 1-365):"));
    retention_label.set_xalign(0.0);
    retention_row.append(&retention_label);
    retention_row.append(&clipboard_retention_spin);
    body.append(&retention_row);
    let clipboard_note = gtk4::Label::new(Some(
        "Text only, stored locally under your state directory; never uploaded or logged. Unpinned entries expire after the configured retention window (default 7 days); pinned entries stay until unpinned or cleared. Bounded to 100 entries, 64 KiB per entry and 1 MiB total. Sensitive platform markers and the exclusions below (one per line, case-insensitive substring) are skipped. On GNOME Wayland background capture is unavailable: use Capture current clipboard while Keyriven is focused. \n\
         Limitations: password managers that do not mark the clipboard as sensitive cannot be detected; pause capture when copying secrets. Clear history removes all entries, including pinned entries.",
    ));
    clipboard_note.set_xalign(0.0);
    clipboard_note.set_wrap(true);
    clipboard_note.add_css_class("dim-label");
    body.append(&clipboard_note);
    let exclusions_label = gtk4::Label::new(Some("Clipboard exclusions (one substring per line)"));
    exclusions_label.set_xalign(0.0);
    body.append(&exclusions_label);
    body.append(&clipboard_exclusions_scroll);
    let capture_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    capture_row.append(&clipboard_capture_btn);
    body.append(&capture_row);
    body.append(&clipboard_status);
    let manager_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    clipboard_search.set_hexpand(true);
    manager_row.append(&clipboard_search);
    manager_row.append(&clipboard_clear_btn);
    body.append(&manager_row);
    body.append(&clipboard_summary);
    body.append(&clipboard_list_scroll);

    let hint = gtk4::Label::new(Some(
        "Quicklinks: one per line as  Label | https://example.com  or  Label | URL | alias (e.g. | gh).\n\
         Snippets: one per line as  name | text ; use \\n for newlines and {date} for today's date. Enter or !name copies the expanded text locally.\n\
         AI key: set KEYRIVEN_AI_API_KEY in the environment — it is never stored here or logged.\n\
         Toggle shortcut: managed as a GNOME custom keybinding on Ubuntu GNOME; occupied shortcuts are never overwritten and changes are verified. Start on login uses the standard XDG autostart entry. Save clipboard settings before using Capture current clipboard.",
    ));
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.add_css_class("dim-label");
    body.append(&hint);

    let warning = gtk4::Label::new(None);
    warning.set_xalign(0.0);
    warning.set_wrap(true);
    warning.add_css_class("error");
    warning.set_visible(false);
    body.append(&warning);

    {
        let st_btn = st.clone();
        let status_label = shortcut_status.clone();
        change_shortcut_btn.connect_clicked(move |_| {
            let label_cb = status_label.clone();
            let cb: ShortcutChanged = Rc::new(move |outcome| {
                label_cb.set_text(&shortcut_status_from_outcome(outcome));
            });
            open_shortcut_chooser(&st_btn, Some(cb));
        });
    }
    {
        let st_a = st.clone();
        let warning_a = warning.clone();
        let check_a = autostart_check.clone();
        let guard = Rc::new(Cell::new(false));
        autostart_check.connect_toggled(move |btn| {
            if guard.get() {
                return;
            }
            let enabled = btn.is_active();
            let result = apply_autostart_from_ui(&st_a, enabled);
            match result {
                AutostartOutcome::Enabled { .. }
                | AutostartOutcome::Disabled { .. }
                | AutostartOutcome::AlreadyDisabled => {
                    warning_a.set_visible(false);
                }
                AutostartOutcome::Failed { message } => {
                    warning_a.set_text(&format!("Start on login was not changed: {message}"));
                    warning_a.set_visible(true);
                    guard.set(true);
                    check_a.set_active(!enabled);
                    guard.set(false);
                }
            }
        });
    }

    {
        let st_cb = st.clone();
        let list_cb = clipboard_list.clone();
        let status_cb = clipboard_status.clone();
        let summary_cb = clipboard_summary.clone();
        clipboard_search.connect_changed(move |entry| {
            refresh_clipboard_manager(&st_cb, &list_cb, entry, &status_cb, &summary_cb);
        });
    }
    {
        let st_cb = st.clone();
        let status_cb = clipboard_status.clone();
        let list_outer = clipboard_list.clone();
        let search_outer = clipboard_search.clone();
        let summary_outer = clipboard_summary.clone();
        clipboard_capture_btn.connect_clicked(move |_| {
            let clip = {
                let l = st_cb.borrow();
                gtk4::prelude::RootExt::display(&l.window).clipboard()
            };
            let st_done = st_cb.clone();
            let list_done = list_outer.clone();
            let search_done = search_outer.clone();
            let status_done = status_cb.clone();
            let summary_done = summary_outer.clone();
            let done: ClipboardDone = Rc::new(move |result| {
                match &result {
                    Ok(message) | Err(message) => status_done.set_text(message),
                }
                refresh_clipboard_manager(
                    &st_done,
                    &list_done,
                    &search_done,
                    &status_done,
                    &summary_done,
                );
            });
            capture_clipboard_from(st_cb.clone(), clip, "manual", Some(done));
        });
    }
    {
        let st_cb = st.clone();
        let list_cb = clipboard_list.clone();
        let search_cb = clipboard_search.clone();
        let status_cb = clipboard_status.clone();
        let summary_cb = clipboard_summary.clone();
        let window_cb = window.clone();
        clipboard_clear_btn.connect_clicked(move |_| {
            let confirm = gtk4::Dialog::new();
            confirm.set_transient_for(Some(&window_cb));
            confirm.set_modal(true);
            confirm.set_title(Some("Clear clipboard history"));
            let area = confirm.content_area();
            area.set_margin_start(16);
            area.set_margin_end(16);
            area.set_margin_top(14);
            area.set_margin_bottom(14);
            let label = gtk4::Label::new(Some(
                "Clear all saved clipboard history, including pinned entries? This cannot be undone.",
            ));
            label.set_wrap(true);
            label.set_max_width_chars(48);
            area.append(&label);
            confirm.add_button("Cancel", gtk4::ResponseType::Cancel);
            confirm.add_button("Clear", gtk4::ResponseType::Ok);
            let st_confirm = st_cb.clone();
            let list_confirm = list_cb.clone();
            let search_confirm = search_cb.clone();
            let status_confirm = status_cb.clone();
            let summary_confirm = summary_cb.clone();
            confirm.connect_response(move |d, response| {
                if response == gtk4::ResponseType::Ok {
                    let result = { st_confirm.borrow_mut().clipboard.clear() };
                    status_confirm.set_text(&match result {
                        Ok(count) => {
                            if count == 0 {
                                "Clipboard history was already empty.".to_string()
                            } else {
                                "Cleared saved clipboard history.".to_string()
                            }
                        }
                        Err(err) => format!("Could not clear clipboard history: {err}"),
                    });
                    refresh_clipboard_manager(
                        &st_confirm,
                        &list_confirm,
                        &search_confirm,
                        &status_confirm,
                        &summary_confirm,
                    );
                }
                d.close();
            });
            confirm.present();
        });
    }
    refresh_clipboard_manager(
        st,
        &clipboard_list,
        &clipboard_search,
        &clipboard_status,
        &clipboard_summary,
    );

    dialog.add_button("Cancel", gtk4::ResponseType::Cancel);
    dialog.add_button("Save", gtk4::ResponseType::Ok);

    let st2 = st.clone();
    let warning2 = warning.clone();
    dialog.connect_response(move |d, response| {
        if response != gtk4::ResponseType::Ok {
            d.close();
            return;
        }
        let scheme = match scheme_drop.selected() {
            1 => ColorScheme::Light,
            2 => ColorScheme::Dark,
            _ => ColorScheme::System,
        };
        let accent = match accent_drop.selected() {
            1 => Accent::Teal,
            2 => Accent::Rose,
            _ => Accent::Blue,
        };
        let ql_buf = ql_text.buffer();
        let (ql_start, ql_end) = ql_buf.bounds();
        let ql_raw = ql_buf.text(&ql_start, &ql_end, false).to_string();
        let mut quicklinks = Vec::new();
        let mut error: Option<String> = None;
        for line in ql_raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match crate::settings::parse_quicklink(line) {
                Ok(ql) => quicklinks.push(ql),
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = error {
            warning2.set_text(&format!("Quicklink not saved: {e}"));
            warning2.set_visible(true);
            return; // keep dialog open
        }
        let sn_buf = snippet_text.buffer();
        let (sn_start, sn_end) = sn_buf.bounds();
        let sn_raw = sn_buf.text(&sn_start, &sn_end, false).to_string();
        let mut snippets = Vec::new();
        for line in sn_raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match parse_snippet_line(line) {
                Ok(snippet) => {
                    if snippets.len() >= crate::snippets::MAX_SNIPPETS {
                        warning2.set_text("Too many snippets (maximum 200).");
                        warning2.set_visible(true);
                        return;
                    }
                    if snippets
                        .iter()
                        .any(|existing: &crate::snippets::Snippet| existing.name == snippet.name)
                    {
                        warning2.set_text(&format!(
                            "Snippet name '{}' is used more than once.",
                            snippet.name
                        ));
                        warning2.set_visible(true);
                        return;
                    }
                    snippets.push(snippet);
                }
                Err(e) => {
                    warning2.set_text(&format!("Snippet not saved: {e}"));
                    warning2.set_visible(true);
                    return;
                }
            }
        }
        let excl_buf = clipboard_exclusions_text.buffer();
        let (ex_start, ex_end) = excl_buf.bounds();
        let excl_raw = excl_buf.text(&ex_start, &ex_end, false).to_string();
        let mut clipboard_exclusions: Vec<String> = Vec::new();
        for line in excl_raw.lines() {
            let item = line.trim();
            if item.is_empty() {
                continue;
            }
            if item.len() > 256 || item.chars().any(|c| c.is_control()) {
                warning2
                    .set_text("Clipboard exclusion is too long or contains control characters.");
                warning2.set_visible(true);
                return;
            }
            if !clipboard_exclusions
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(item))
            {
                if clipboard_exclusions.len() >= 32 {
                    warning2.set_text("Too many clipboard exclusions (maximum 32).");
                    warning2.set_visible(true);
                    return;
                }
                clipboard_exclusions.push(item.to_string());
            }
        }
        let clipboard_enabled = clipboard_enabled_check.is_active();
        let clipboard_paused = clipboard_paused_check.is_active();
        let clipboard_retention_days = clipboard_retention_spin.value().round() as u32;
        if !(MIN_CLIPBOARD_RETENTION_DAYS..=MAX_CLIPBOARD_RETENTION_DAYS)
            .contains(&clipboard_retention_days)
        {
            warning2.set_text("Clipboard retention must be 1-365 days.");
            warning2.set_visible(true);
            return;
        }
        let base = base_entry.text().to_string();
        let model = model_entry.text().to_string();
        if base.trim().is_empty() || model.trim().is_empty() {
            warning2.set_text("AI base URL and model must not be empty.");
            warning2.set_visible(true);
            return;
        }
        let (
            first_launch_complete,
            welcome_done,
            shortcut_enabled,
            shortcut_binding,
            autostart_enabled,
            favorites,
        ) = {
            let l = st2.borrow();
            (
                l.settings.first_launch_complete,
                l.settings.welcome_done,
                l.settings.shortcut_enabled,
                l.settings.shortcut_binding.clone(),
                l.settings.autostart_enabled,
                l.settings.favorites.clone(),
            )
        };
        let new_settings = Settings {
            color_scheme: scheme,
            accent,
            ai_base_url: base.trim().to_string(),
            ai_model: model.trim().to_string(),
            quicklinks,
            snippets,
            favorites,
            clipboard_history_enabled: clipboard_enabled,
            clipboard_history_paused: clipboard_paused,
            clipboard_exclusions,
            clipboard_retention_days,
            first_launch_complete,
            welcome_done,
            shortcut_enabled,
            shortcut_binding,
            autostart_enabled,
        };
        let prune_result = {
            let mut l = st2.borrow_mut();
            let previous = l.settings.clipboard_retention_days;
            l.clipboard.prune_for_retention_change(
                previous,
                new_settings.clipboard_retention_days,
                clipboard::now_epoch_secs(),
            )
        };
        if let Err(e) = prune_result {
            warning2.set_text(&format!("Could not prune clipboard history: {e}"));
            warning2.set_visible(true);
            return;
        }
        if let Err(e) = new_settings.save() {
            warning2.set_text(&format!("Could not save settings: {e}"));
            warning2.set_visible(true);
            return;
        }
        {
            let mut l = st2.borrow_mut();
            l.settings = new_settings;
            apply_appearance(&l);
        }
        refresh(&st2);
        d.close();
    });
    let st3 = st.clone();
    dialog.connect_destroy(move |_| {
        {
            let mut l = st3.borrow_mut();
            l.open_dialogs = l.open_dialogs.saturating_sub(1);
        }
        focus_entry(&st3);
    });
    dialog.present();
}

// --- Window Management (opt-in dialog & MRU switcher) -----------------------

fn open_window_mgmt_settings(st: &Rc<RefCell<Launcher>>) {
    let (window, launcher_binding, executable) = {
        let mut l = st.borrow_mut();
        l.open_dialogs += 1;
        let binding = if l.settings.shortcut_binding.trim().is_empty() {
            None
        } else {
            Some(l.settings.shortcut_binding.clone())
        };
        (l.window.clone(), binding, l.executable.clone())
    };
    let (caps, settings, defaults, load_err) = {
        let mut l = st.borrow_mut();
        let caps = l.wm.capabilities().ok();
        match l.wm.settings_get() {
            Ok((s, d, diag)) => (caps, s, d, diag),
            Err(err) => (
                caps,
                WmSettings::default(),
                WmSettings::default(),
                Some(err),
            ),
        }
    };
    let occupied = collect_system_occupied();
    let initial_plan = {
        let mut l = st.borrow_mut();
        l.wm.plan_shortcuts(launcher_binding.as_deref(), &occupied)
            .unwrap_or_default()
    };

    let dialog = gtk4::Dialog::new();
    dialog.set_transient_for(Some(&window));
    dialog.set_modal(true);
    dialog.set_title(Some("Window Management (optional)"));
    dialog.set_default_size(640, 620);
    let content = dialog.content_area();
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    content.set_spacing(10);

    let enabled_check =
        gtk4::CheckButton::with_label("Enable optional window management and global shortcuts");
    enabled_check.set_active(settings.enabled);
    let minimized_check =
        gtk4::CheckButton::with_label("Include minimized windows in MRU switcher");
    minimized_check.set_active(settings.include_minimized_in_switcher);
    let is_gnome_wayland = caps
        .as_ref()
        .is_some_and(|c| c.platform == "linux_wayland_gnome");
    let alt_tab_takeover_check =
        gtk4::CheckButton::with_label("Alt+Tab takeover (GNOME Wayland, reversible)");
    alt_tab_takeover_check.set_active(is_gnome_wayland && settings.advanced_switcher.opt_in_alt_tab_linux);
    alt_tab_takeover_check.set_sensitive(is_gnome_wayland);
    let cap_text = caps
        .as_ref()
        .map(|c| format!("{} — {}\n{}", c.backend, c.summary, c.setup_guidance))
        .unwrap_or_else(|| "Window management backend could not be probed.".to_string());
    let cap_label = gtk4::Label::new(Some(&cap_text));
    cap_label.set_xalign(0.0);
    cap_label.set_wrap(true);
    cap_label.add_css_class("dim-label");

    let list_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let mut entries: Vec<(String, gtk4::Entry)> = Vec::new();
    for item in &initial_plan {
        let row = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl = gtk4::Label::new(Some(&item.label));
        lbl.set_xalign(0.0);
        lbl.set_width_chars(24);
        let entry = gtk4::Entry::new();
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some("Unbound"));
        entry.set_text(
            settings
                .shortcuts
                .get(&item.action)
                .map(String::as_str)
                .unwrap_or(""),
        );
        entry.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{} shortcut",
            item.label
        ))]);
        top.append(&lbl);
        top.append(&entry);
        let status_text = match &item.conflict_reason {
            Some(reason) => format!("Conflict: {reason}"),
            None if item.status == "ready" => format!("Active ({})", item.display),
            None => item.status.clone(),
        };
        let status_lbl = gtk4::Label::new(Some(&status_text));
        status_lbl.set_xalign(0.0);
        status_lbl.set_wrap(true);
        status_lbl.add_css_class(if item.status == "conflict" {
            "keyriven-warning"
        } else {
            "dim-label"
        });
        row.append(&top);
        row.append(&status_lbl);
        list_box.append(&row);
        entries.push((item.action.clone(), entry));
    }

    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scroll.set_min_content_height(300);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&list_box));

    let msg_label = gtk4::Label::new(Some(load_err.as_deref().unwrap_or("")));
    msg_label.set_xalign(0.0);
    msg_label.set_wrap(true);
    msg_label.set_visible(load_err.is_some());

    let reset_btn = gtk4::Button::with_label("Reset Defaults");
    let entries_reset = entries.clone();
    let defaults_map = defaults.shortcuts;
    let msg_reset = msg_label.clone();
    reset_btn.connect_clicked(move |_| {
        for (action, entry) in &entries_reset {
            let val = defaults_map.get(action).map(String::as_str).unwrap_or("");
            entry.set_text(val);
        }
        msg_reset.set_text("Loaded defaults. Click Save & Apply to persist.");
        msg_reset.set_visible(true);
    });

    content.append(&enabled_check);
    content.append(&minimized_check);
    content.append(&alt_tab_takeover_check);
    content.append(&cap_label);
    content.append(&scroll);
    content.append(&reset_btn);
    content.append(&msg_label);
    dialog.add_button("Close", gtk4::ResponseType::Cancel);
    dialog.add_button("Save & Apply", gtk4::ResponseType::Ok);

    let st_save = st.clone();
    let msg_save = msg_label.clone();
    dialog.connect_response(move |d, response| {
        if response != gtk4::ResponseType::Ok {
            d.close();
            return;
        }
        let mut shortcuts = std::collections::BTreeMap::new();
        for (action, entry) in &entries {
            shortcuts.insert(action.clone(), entry.text().trim().to_string());
        }
        let mut advanced_switcher = settings.advanced_switcher.clone();
        advanced_switcher.opt_in_alt_tab_linux = alt_tab_takeover_check.is_active();
        let next = WmSettings {
            enabled: enabled_check.is_active(),
            shortcuts,
            include_minimized_in_switcher: minimized_check.is_active(),
            advanced_switcher,
        };
        let occupied = collect_system_occupied();
        let save_outcome = {
            let mut l = st_save.borrow_mut();
            l.wm.settings_set_with_diagnostic(&next)
                .and_then(|(saved, gnome_sync_error)| {
                    if !saved.enabled {
                        let _ = l.wm.gnome_cancel_switcher();
                    }
                    let mut planned = l
                        .wm
                        .plan_shortcuts(launcher_binding.as_deref(), &occupied)?;
                    if saved.enabled
                        && saved.advanced_switcher.opt_in_alt_tab_linux
                        && is_gnome_wayland
                        && gnome_sync_error.is_none()
                    {
                        // Avoid registering duplicate GTK custom keybindings for Alt+Tab chords
                        // owned by the GNOME Shell extension once native takeover is confirmed.
                        planned.retain(|p| {
                            let lower = p.gsettings.to_ascii_lowercase();
                            let is_alt_tab = (lower == "<alt>tab")
                                || (lower == "<alt><shift>tab")
                                || (lower == "<alt>iso_left_tab");
                            !is_alt_tab
                        });
                    }
                    l.wm_enabled = saved.enabled;
                    refresh_wm_snapshot(&mut l);
                    Ok((saved, planned, gnome_sync_error))
                })
        };
        match save_outcome {
            Ok((saved, planned, gnome_sync_error)) => {
                let runner = ProcessGSettings::new();
                let sync_err =
                    sync_gnome_wm_shortcuts(&runner, &executable.command, saved.enabled, &planned)
                        .err();
                let conflicts = planned.iter().filter(|p| p.status == "conflict").count();
                if let Some(err) = sync_err {
                    msg_save.set_text(&format!("Saved settings, but GNOME shortcut update failed: {err}"));
                    msg_save.set_visible(true);
                } else if let Some(err) = gnome_sync_error {
                    msg_save.set_text(&format!("Saved settings, but GNOME Alt+Tab takeover sync failed: {err}"));
                    msg_save.set_visible(true);
                } else if conflicts > 0 {
                    msg_save.set_text(&format!(
                        "Saved. {conflicts} shortcut(s) skipped due to conflicts — existing shortcuts preserved."
                    ));
                    msg_save.set_visible(true);
                } else {
                    refresh(&st_save);
                    d.close();
                }
            }
            Err(err) => {
                msg_save.set_text(&err);
                msg_save.set_visible(true);
            }
        }
    });
    let st_destroy = st.clone();
    dialog.connect_destroy(move |_| {
        let mut l = st_destroy.borrow_mut();
        l.open_dialogs = l.open_dialogs.saturating_sub(1);
    });
    dialog.present();
}

fn render_switcher_view(container: &gtk4::Box, view: &Result<window_mgmt::WmSwitcherView, String>) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    match view {
        Ok(v) if v.active && !v.items.is_empty() => {
            // Window a rolling slice around the selected item so >8 windows
            // never cause the selected card to disappear off screen.
            let max_visible = 12usize;
            let total = v.items.len();
            let start = if total <= max_visible {
                0
            } else {
                v.selected_index
                    .saturating_sub(max_visible / 2)
                    .min(total - max_visible)
            };
            let end = (start + max_visible).min(total);
            for (idx, item) in v.items[start..end].iter().enumerate() {
                let real_idx = start + idx;
                let mut meta_parts: Vec<String> = Vec::new();
                if !item.app_name.trim().is_empty() {
                    meta_parts.push(item.app_name.trim().to_string());
                }
                if let Some(dn) = item.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    meta_parts.push(dn.to_string());
                }
                if item.minimized {
                    meta_parts.push("minimized".to_string());
                }
                if item.hidden {
                    meta_parts.push("hidden".to_string());
                }
                if item.fullscreen {
                    meta_parts.push("fullscreen".to_string());
                }
                let text = if meta_parts.is_empty() {
                    item.display_title().to_string()
                } else {
                    format!("{} — {}", item.display_title(), meta_parts.join(" · "))
                };
                let row = gtk4::Label::new(Some(&text));
                row.set_xalign(0.0);
                row.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                if real_idx == v.selected_index {
                    row.add_css_class("keyriven-footer-action");
                }
                container.append(&row);
            }
            if total > max_visible {
                let counter = gtk4::Label::new(Some(&format!(
                    "Showing {}-{} of {} windows",
                    start + 1,
                    end,
                    total
                )));
                counter.set_xalign(0.0);
                container.append(&counter);
            }
        }
        Ok(_) => {
            let empty = gtk4::Label::new(Some("No eligible open windows."));
            empty.set_xalign(0.0);
            container.append(&empty);
        }
        Err(err) => {
            let msg = gtk4::Label::new(Some(err));
            msg.set_xalign(0.0);
            msg.set_wrap(true);
            container.append(&msg);
        }
    }
}

fn run_wm_switcher_app(program: String, initial_reverse: bool) -> ExitCode {
    let self_pid = std::process::id();
    // Prefer the native GNOME Shell v2 switcher when available so Clutter.Clone
    // live previews and compositor-level Alt+Tab release work natively.
    {
        let mut probe = WmClient::new();
        if probe.gnome_begin_switcher(initial_reverse, self_pid) == Ok(true) {
            return ExitCode::SUCCESS;
        }
    }
    let app = gtk4::Application::new(
        Some("io.github.prakhar-1005.keyriven.switcher"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    app.connect_activate(move |app| {
        let client = Rc::new(RefCell::new(WmClient::new()));
        let self_pid = std::process::id();
        let initial = client
            .borrow_mut()
            .switcher_step(true, initial_reverse, self_pid);
        let win = gtk4::ApplicationWindow::new(app);
        win.set_title(Some("Keyriven Window Switcher"));
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_default_size(520, -1);

        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        root.set_margin_top(14);
        root.set_margin_bottom(12);
        root.set_margin_start(14);
        root.set_margin_end(14);
        let list_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        let hint = gtk4::Label::new(Some(
            "Release modifier or press Enter to activate · Shift reverses · Esc cancels",
        ));
        hint.add_css_class("dim-label");
        root.append(&list_box);
        root.append(&hint);
        win.set_child(Some(&root));

        render_switcher_view(&list_box, &initial);

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let c_press = client.clone();
        let w_press = win.clone();
        let lb_press = list_box.clone();
        keys.connect_key_pressed(move |_, key, _, mods| match key {
            gdk::Key::Escape => {
                c_press.borrow_mut().switcher_cancel();
                w_press.close();
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                let _ = c_press.borrow_mut().switcher_release(self_pid);
                w_press.close();
                glib::Propagation::Stop
            }
            gdk::Key::Tab | gdk::Key::Down => {
                let rev = mods.contains(gdk::ModifierType::SHIFT_MASK);
                let next = c_press.borrow_mut().switcher_step(false, rev, self_pid);
                render_switcher_view(&lb_press, &next);
                glib::Propagation::Stop
            }
            gdk::Key::ISO_Left_Tab | gdk::Key::Up => {
                let next = c_press.borrow_mut().switcher_step(false, true, self_pid);
                render_switcher_view(&lb_press, &next);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        let c_rel = client.clone();
        let w_rel = win.clone();
        keys.connect_key_released(move |_, key, _, _| {
            if matches!(
                key,
                gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Control_L | gdk::Key::Control_R
            ) {
                if let Ok(WmSwitcherDecision { .. }) = c_rel.borrow_mut().switcher_release(self_pid)
                {
                    w_rel.close();
                }
            }
        });
        win.add_controller(keys);
        win.present();
    });
    app.run_with_args(&[program]).into()
}

// --- AI ----------------------------------------------------------------------

fn submit_ai(st: &Rc<RefCell<Launcher>>, text: &str) {
    let Some(question) = ai_question(text) else {
        set_status(
            &st.borrow(),
            Some("Type a question after '?', then press Enter"),
        );
        return;
    };
    let question = question.to_string();
    let (tx, config, generation) = {
        let mut l = st.borrow_mut();
        if l.ai_tracker.is_pending() {
            return;
        }
        let generation = l.ai_tracker.begin();
        (
            l.ai_tx.clone(),
            AiConfig::from_settings(&l.settings),
            generation,
        )
    };
    refresh(st);
    std::thread::spawn(move || {
        let result = ai::ask(&config, &question).map_err(|e| e.to_string());
        let _ = tx.send((generation, result));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_query_prunes_persisted_entries_with_explicit_clock_and_surfaces_errors() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-ui-prune-{}-{}",
            std::process::id(),
            clipboard::now_epoch_secs()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clipboard-history.json");
        let (mut store, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_none());
        store
            .record(
                "old unpinned secret",
                "x11",
                false,
                true,
                false,
                &[],
                1_000,
                1,
            )
            .id
            .unwrap();
        let pinned = store
            .record("pinned keep", "x11", false, true, false, &[], 1_000, 1)
            .id
            .unwrap();
        store.set_pinned(&pinned, true, 1_000, 1).unwrap();

        let later = 1_000 + 2 * 86_400 + 1;
        // Non-history queries do not prune/persist.
        assert!(prune_clipboard_for_query(&mut store, "normal", 1, later).is_none());
        assert_eq!(store.len(), 2);
        // History access prunes with the explicit clock even while paused.
        assert!(prune_clipboard_for_query(&mut store, "~", 1, later).is_none());
        assert_eq!(store.len(), 1);
        assert_eq!(store.entries()[0].id, pinned);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("old unpinned secret"));
        assert!(raw.contains("pinned keep"));
        let (reloaded, diag) = ClipboardStore::load(path.clone());
        assert!(diag.is_none());
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded.entries()[0].id, pinned);

        // Failed history-prune writes surface and retry even without new
        // expiration once the path is writable again.
        store
            .record("retry secret", "x11", false, true, false, &[], later, 1)
            .id
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"blocked").unwrap();
        let retry_time = later + 2 * 86_400 + 1;
        assert!(prune_clipboard_for_query(&mut store, "~", 1, retry_time).is_some());
        assert_eq!(store.len(), 1);
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        assert!(prune_clipboard_for_query(&mut store, "~", 1, retry_time).is_none());
        assert_eq!(store.len(), 1);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("retry secret"));
        assert!(raw.contains("pinned keep"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
