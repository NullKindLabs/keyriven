//! Contextual action metadata shared by the native palettes. Actions are
//! non-destructive and platform-neutral; each native client maps the operation
//! `kind` to its OS integration (open, reveal, clipboard, copy, preview).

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

/// Build the contextual action panel entries for one result. `favorite`
/// indicates whether the selected app/quicklink/snippet is already a favorite.
/// No destructive operation (delete/clear/remove) is ever exposed here.
pub fn context_actions(
    result_kind: &str,
    result_action: &str,
    favorite: bool,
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
        KIND_CLIPBOARD if action == ACTION_COPY => {
            vec![
                make_action("copy", "Copy item"),
                make_action("preview", "Preview"),
            ]
        }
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
        let actions = context_actions(KIND_FILE, ACTION_OPEN_FILE, false);
        assert_eq!(ids(&actions), vec!["open_file", "reveal_file", "copy_path"]);
    }

    #[test]
    fn calculator_and_ai_only_expose_copy() {
        assert_eq!(
            ids(&context_actions(KIND_CALCULATOR, ACTION_COPY, false)),
            vec!["copy"]
        );
        assert_eq!(
            ids(&context_actions(KIND_AI, ACTION_COPY, false)),
            vec!["copy"]
        );
        assert_eq!(
            context_actions(KIND_CALCULATOR, ACTION_COPY, false)[0].label,
            "Copy result"
        );
        assert_eq!(
            context_actions(KIND_AI, ACTION_COPY, false)[0].label,
            "Copy answer"
        );
    }

    #[test]
    fn quicklinks_snippets_and_favorites_are_safe() {
        assert_eq!(
            ids(&context_actions(KIND_QUICKLINK, ACTION_OPEN_URL, false)),
            vec!["open_url", "copy_url", "add_favorite"]
        );
        assert_eq!(
            ids(&context_actions(KIND_QUICKLINK, ACTION_OPEN_URL, true)),
            vec!["open_url", "copy_url", "remove_favorite"]
        );
        assert_eq!(
            ids(&context_actions(KIND_SNIPPET, ACTION_COPY, false)),
            vec!["copy", "preview", "add_favorite"]
        );
        assert_eq!(
            ids(&context_actions(KIND_CLIPBOARD, ACTION_COPY, false)),
            vec!["copy", "preview"]
        );
    }

    #[test]
    fn no_destructive_or_unknown_actions_are_ever_returned() {
        for kind in [
            KIND_APP,
            KIND_FILE,
            KIND_CALCULATOR,
            KIND_AI,
            KIND_QUICKLINK,
            KIND_SNIPPET,
            KIND_CLIPBOARD,
            KIND_HINT,
        ] {
            for action in [
                ACTION_LAUNCH_APP,
                ACTION_OPEN_FILE,
                ACTION_COPY,
                ACTION_OPEN_URL,
                ACTION_NONE,
                "confirm",
            ] {
                for favorite in [false, true] {
                    let actions = context_actions(kind, action, favorite);
                    for entry in actions {
                        let id = entry.id.as_str();
                        assert!(
                            !matches!(
                                id,
                                "delete" | "clear" | "remove" | "uninstall" | "run" | "shell"
                            ),
                            "unexpected destructive action {id}"
                        );
                    }
                }
            }
        }
        assert!(context_actions(KIND_HINT, ACTION_NONE, false).is_empty());
        assert!(context_actions(KIND_APP, "confirm", false).is_empty());
    }
}
