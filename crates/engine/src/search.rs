//! Bounded local file search with fuzzy ranking and history boosts.

use crate::config::{expand_tilde, Config};
use crate::fuzzy;
use crate::history::History;
use crate::protocol::Item;
use crate::util::truncate_text;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Candidate {
    score: i64,
    title: String,
    subtitle: String,
    value: String,
    absolute: PathBuf,
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    }
}

/// Search configured roots for files matching `query`. Results are bounded by
/// `search.max_results`, `search.max_files`, `search.max_depth` and
/// `search.timeout_ms`. The top result (if any) is recorded in history using
/// its opaque path hash; the query itself is never stored.
pub fn search_files(query: &str, config: &Config, history: &mut History) -> Vec<Item> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let home = std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let deadline = Instant::now() + Duration::from_millis(config.search.timeout_ms);
    let max_results = config.search.max_results;
    let max_entries = config.search.max_files;
    let max_depth = config.search.max_depth;
    let include_hidden = config.search.include_hidden;
    let exclude = &config.search.exclude;

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut examined: usize = 0;

    'roots: for root_text in &config.search.roots {
        let root = absolutize(&expand_tilde(root_text, home.as_deref()));
        let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            if Instant::now() >= deadline
                || examined >= max_entries
                || candidates.len() > max_results.saturating_mul(8)
            {
                break 'roots;
            }
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry_result in entries {
                if Instant::now() >= deadline || examined >= max_entries {
                    break 'roots;
                }
                let Ok(entry) = entry_result else {
                    continue;
                };
                let name_os = entry.file_name();
                let name = name_os.to_string_lossy().into_owned();
                if !include_hidden && name.starts_with('.') {
                    continue;
                }
                if exclude.iter().any(|blocked| blocked == &name) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_symlink() {
                    continue;
                }
                examined += 1;
                let path = entry.path();
                if file_type.is_dir() {
                    if depth < max_depth {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if !file_type.is_file() {
                    continue;
                }

                let rel = path.strip_prefix(&root).unwrap_or(&path);
                let rel_text = rel.to_string_lossy().replace('\\', "/");
                let name_score = fuzzy::score_terms(trimmed, &name);
                let path_score = fuzzy::score_terms(trimmed, &rel_text);
                let mut score = match (name_score, path_score) {
                    (Some(name_score), _) => name_score + 60,
                    (None, Some(path_score)) => path_score + 10,
                    (None, None) => continue,
                };

                let absolute = absolutize(&path);
                let absolute_text = absolute.to_string_lossy().into_owned();
                if absolute_text.is_empty() || absolute_text.len() > config.limits.max_value_bytes {
                    continue;
                }
                if !seen_paths.insert(absolute_text.clone()) {
                    continue;
                }
                score += history.boost(&absolute);
                let relative_depth = rel.components().count().saturating_sub(1).min(10) as i64;
                score -= relative_depth * 4;

                let parent = rel
                    .parent()
                    .map(|parent| parent.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                let subtitle_raw = if parent.is_empty() {
                    "File".to_owned()
                } else {
                    format!("File · {parent}")
                };
                candidates.push(Candidate {
                    score,
                    title: truncate_text(&name, config.limits.max_title_bytes),
                    subtitle: truncate_text(&subtitle_raw, config.limits.max_subtitle_bytes),
                    value: absolute_text,
                    absolute,
                });
            }
        }
    }

    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.value.cmp(&b.value))
            .then_with(|| a.title.cmp(&b.title))
    });
    candidates.truncate(max_results);

    if let Some(top) = candidates.first() {
        if let Some(diag) = history.record_file(&top.absolute) {
            eprintln!("keyriven-engine: {diag}");
        }
    }

    candidates
        .into_iter()
        .map(|candidate| Item::display(candidate.title, candidate.subtitle, candidate.value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "keyriven-engine-search-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn config_for(root: &Path) -> Config {
        let mut config = Config::default();
        config.search.roots = vec![root.to_string_lossy().into_owned()];
        config.search.max_results = 10;
        config.search.max_files = 1_000;
        config.search.max_depth = 5;
        config.search.timeout_ms = 500;
        config
    }

    #[test]
    fn fuzzy_ranks_name_matches_and_bounds_results() {
        let root = temp_root("rank");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("report-final.pdf"), b"x").unwrap();
        std::fs::write(root.join("docs").join("report-draft.txt"), b"x").unwrap();
        std::fs::write(root.join("unrelated.txt"), b"x").unwrap();
        std::fs::write(root.join(".hidden-report"), b"x").unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("node_modules").join("report.js"), b"x").unwrap();

        let mut config = config_for(&root);
        config.search.max_results = 1;
        let mut history = History::disabled();
        let items = search_files("report", &config, &mut history);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "report-final.pdf");
        assert_eq!(items[0].action, "display");
        assert_eq!(
            items[0].value,
            root.join("report-final.pdf").to_string_lossy()
        );
        assert!(!items[0].value.contains("hidden"));
        assert!(!items[0].value.contains("node_modules"));

        config.search.max_results = 10;
        let items = search_files("report", &config, &mut history);
        assert_eq!(items.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn respects_depth_and_missing_roots() {
        let root = temp_root("depth");
        std::fs::create_dir_all(root.join("a").join("b").join("c")).unwrap();
        std::fs::write(root.join("a").join("b").join("c").join("deep.txt"), b"x").unwrap();
        std::fs::write(root.join("shallow.txt"), b"x").unwrap();
        let mut config = config_for(&root);
        config.search.max_depth = 1;
        config
            .search
            .roots
            .push("/definitely/missing/keyriven-root".to_owned());
        let mut history = History::disabled();
        let items = search_files("deep", &config, &mut history);
        assert!(items.is_empty());
        let items = search_files("shallow", &config, &mut history);
        assert_eq!(items.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn history_boost_changes_ties() {
        let root = temp_root("history");
        std::fs::write(root.join("alpha-one.txt"), b"x").unwrap();
        std::fs::write(root.join("alpha-two.txt"), b"x").unwrap();
        let config = config_for(&root);
        let history_path = root.join("history.json");
        let (mut history, _) = History::load(history_path, true, 10);
        let target = root.join("alpha-two.txt");
        history.record_file(&target);
        assert!(history.boost(&target) > 0);
        let items = search_files("alpha", &config, &mut history);
        assert_eq!(items.first().unwrap().title, "alpha-two.txt");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_query_is_safe() {
        let root = temp_root("empty");
        let config = config_for(&root);
        let mut history = History::disabled();
        let items = search_files("   ", &config, &mut history);
        assert!(items.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
