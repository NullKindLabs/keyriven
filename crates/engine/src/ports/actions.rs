//! Contextual action metadata shared by the native palettes. Platform-neutral
//! descriptors map to native operations (open, reveal, copy, preview, favorite
//! toggle, and explicit clipboard-history management). Clipboard management
//! actions are destructive only after native confirmation for Clear history.

use crate::ports::model::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContextAction {
    pub id: String,
    pub label: String,
    pub kind: String,
}

fn make_action(id: &str, label: &str) -> ContextAction {
    ContextAction {
        id: id.to_string(),
        label: label.to_string(),
        kind: id.to_string(),
    }
}

fn favorite_action(favorite: bool) -> ContextAction {
    if favorite {
        make_action("remove_favorite", "Remove from Favorites")
    } else {
        make_action("add_favorite", "Add to Favorites")
    }
}

/// Build contextual action panel entries for one result. `favorite` indicates
/// whether an app/quicklink/snippet is already a favorite; `pinned` indicates
/// whether a clipboard entry is pinned (controls Pin/Unpin label).
///
/// Shell/MCP confirmation rows never expose quick actions. Clipboard rows
/// expose explicit management: Copy, Preview, Pin/Unpin, Delete item and
/// Clear history… (native clients require confirmation for Clear history and
/// its dialog states that pinned entries are removed too).
pub fn context_actions(
    result_kind: &str,
    result_action: &str,
    favorite: bool,
    pinned: bool,
) -> Vec<ContextAction> {
    let kind = result_kind.trim();
    let action = result_action.trim();
    match kind {
        KIND_APP if action == ACTION_LAUNCH_APP => {
            vec![make_action("open_app", "Open"), favorite_action(favorite)]
        }
        KIND_FILE if action == ACTION_OPEN_FILE => vec![
            make_action("open_file", "Open"),
            make_action("reveal_file", "Reveal"),
            make_action("copy_path", "Copy path"),
        ],
        KIND_CALCULATOR if action == ACTION_COPY => vec![make_action("copy", "Copy result")],
        KIND_AI if action == ACTION_COPY => vec![make_action("copy", "Copy answer")],
        KIND_QUICKLINK if action == ACTION_OPEN_URL => vec![
            make_action("open_url", "Open link"),
            make_action("copy_url", "Copy URL"),
            favorite_action(favorite),
        ],
        KIND_SNIPPET if action == ACTION_COPY => vec![
            make_action("copy", "Copy snippet"),
            make_action("preview", "Preview"),
            favorite_action(favorite),
        ],
        KIND_CLIPBOARD if action == ACTION_COPY => vec![
            make_action("copy", "Copy item"),
            make_action("preview", "Preview"),
            if pinned {
                make_action("unpin_clipboard", "Unpin")
            } else {
                make_action("pin_clipboard", "Pin")
            },
            make_action("delete_clipboard", "Delete item"),
            make_action("clear_clipboard", "Clear history…"),
        ],
        KIND_COMMAND if action == ACTION_OPEN_COMMAND => vec![make_action("open_command", "Open")],
        KIND_WINDOW if action == ACTION_FOCUS_WINDOW => vec![
            make_action("focus_window", "Focus window"),
            make_action("minimize_window", "Minimize window"),
            make_action("close_window", "Close window"),
            make_action("snap_left", "Snap left half"),
            make_action("snap_right", "Snap right half"),
            make_action("snap_top", "Snap top half"),
            make_action("snap_bottom", "Snap bottom half"),
            make_action("snap_top_left", "Snap top-left quarter"),
            make_action("snap_top_right", "Snap top-right quarter"),
            make_action("snap_bottom_left", "Snap bottom-left quarter"),
            make_action("snap_bottom_right", "Snap bottom-right quarter"),
            make_action("maximize", "Maximize"),
            make_action("center", "Center"),
            make_action("restore", "Restore"),
            make_action("next_monitor", "Move to next monitor"),
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(actions: &[ContextAction]) -> Vec<&str> {
        actions.iter().map(|item| item.id.as_str()).collect()
    }

    #[test]
    fn file_actions_include_open_reveal_and_copy_path() {
        let actions = context_actions(KIND_FILE, ACTION_OPEN_FILE, false, false);
        assert_eq!(ids(&actions), vec!["open_file", "reveal_file", "copy_path"]);
    }

    #[test]
    fn calculator_and_ai_only_expose_copy() {
        assert_eq!(
            ids(&context_actions(KIND_CALCULATOR, ACTION_COPY, false, false)),
            vec!["copy"]
        );
        assert_eq!(
            ids(&context_actions(KIND_AI, ACTION_COPY, false, false)),
            vec!["copy"]
        );
        assert_eq!(
            context_actions(KIND_CALCULATOR, ACTION_COPY, false, false)[0].label,
            "Copy result"
        );
        assert_eq!(
            context_actions(KIND_AI, ACTION_COPY, false, false)[0].label,
            "Copy answer"
        );
    }

    #[test]
    fn quicklinks_snippets_and_favorites_are_safe() {
        assert_eq!(
            ids(&context_actions(
                KIND_QUICKLINK,
                ACTION_OPEN_URL,
                false,
                false
            )),
            vec!["open_url", "copy_url", "add_favorite"]
        );
        assert_eq!(
            ids(&context_actions(
                KIND_QUICKLINK,
                ACTION_OPEN_URL,
                true,
                false
            )),
            vec!["open_url", "copy_url", "remove_favorite"]
        );
        assert_eq!(
            ids(&context_actions(KIND_SNIPPET, ACTION_COPY, false, false)),
            vec!["copy", "preview", "add_favorite"]
        );
    }

    #[test]
    fn clipboard_actions_expose_confirmed_management_and_pin_labels() {
        let unpinned = context_actions(KIND_CLIPBOARD, ACTION_COPY, false, false);
        assert_eq!(
            ids(&unpinned),
            vec![
                "copy",
                "preview",
                "pin_clipboard",
                "delete_clipboard",
                "clear_clipboard"
            ]
        );
        assert_eq!(
            unpinned
                .iter()
                .find(|a| a.id == "pin_clipboard")
                .unwrap()
                .label,
            "Pin"
        );
        assert_eq!(
            unpinned
                .iter()
                .find(|a| a.id == "clear_clipboard")
                .unwrap()
                .label,
            "Clear history…"
        );
        let pinned = context_actions(KIND_CLIPBOARD, ACTION_COPY, false, true);
        assert_eq!(
            ids(&pinned),
            vec![
                "copy",
                "preview",
                "unpin_clipboard",
                "delete_clipboard",
                "clear_clipboard"
            ]
        );
        assert_eq!(
            pinned
                .iter()
                .find(|a| a.id == "unpin_clipboard")
                .unwrap()
                .label,
            "Unpin"
        );
    }

    #[test]
    fn commands_expose_only_open_and_confirmations_stay_non_actionable() {
        assert_eq!(
            ids(&context_actions(
                KIND_COMMAND,
                ACTION_OPEN_COMMAND,
                false,
                false
            )),
            vec!["open_command"]
        );
        assert!(context_actions(KIND_HINT, ACTION_NONE, false, false).is_empty());
        assert!(context_actions(KIND_APP, "confirm", false, false).is_empty());
    }

    #[test]
    fn non_clipboard_rows_never_expose_clipboard_management_or_shell_actions() {
        let kinds = [
            KIND_APP,
            KIND_FILE,
            KIND_CALCULATOR,
            KIND_AI,
            KIND_QUICKLINK,
            KIND_SNIPPET,
            KIND_COMMAND,
            KIND_HINT,
        ];
        let actions = [
            ACTION_LAUNCH_APP,
            ACTION_OPEN_FILE,
            ACTION_COPY,
            ACTION_OPEN_URL,
            ACTION_OPEN_COMMAND,
            ACTION_NONE,
            "confirm",
        ];
        for kind in kinds {
            for action in actions {
                for favorite in [false, true] {
                    for pinned in [false, true] {
                        for entry in context_actions(kind, action, favorite, pinned) {
                            assert!(
                                !matches!(
                                    entry.id.as_str(),
                                    "delete_clipboard"
                                        | "clear_clipboard"
                                        | "pin_clipboard"
                                        | "unpin_clipboard"
                                        | "run"
                                        | "shell"
                                        | "uninstall"
                                ),
                                "unexpected action {} on {kind}",
                                entry.id
                            );
                        }
                    }
                }
            }
        }
    }
}
