//! Case-insensitive fuzzy matching and ranking helpers.

fn lower_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn is_separator(c: char) -> bool {
    matches!(
        c,
        '/' | '\\' | '_' | '-' | '.' | ' ' | ':' | '(' | ')' | '[' | ']'
    )
}

/// Score a single pattern against one candidate. Every pattern character must
/// appear in order. Returns `None` when the pattern does not match.
pub fn score_single(pattern: &str, candidate: &str) -> Option<i64> {
    let pattern_chars = lower_chars(pattern);
    if pattern_chars.is_empty() {
        return Some(0);
    }
    let candidate_chars = lower_chars(candidate);
    if candidate_chars.is_empty() {
        return None;
    }

    let mut score: i64 = 0;
    let mut search_from = 0usize;
    let mut previous_match: Option<usize> = None;

    for (pattern_index, p) in pattern_chars.iter().enumerate() {
        let mut found = None;
        let mut index = search_from;
        while index < candidate_chars.len() {
            if candidate_chars[index] == *p {
                found = Some(index);
                break;
            }
            index += 1;
        }
        let match_index = found?;
        score += 1;
        if match_index == 0 {
            score += 15;
        }
        if previous_match
            .map(|prev| prev + 1 == match_index)
            .unwrap_or(false)
        {
            score += 8;
        }
        if match_index == 0 || is_separator(candidate_chars[match_index - 1]) {
            score += 10;
        }
        if pattern_index == 0 && match_index == 0 {
            score += 15;
        }
        previous_match = Some(match_index);
        search_from = match_index + 1;
    }

    // Contiguous substring matches rank above scattered subsequences.
    if pattern_chars.len() <= candidate_chars.len() {
        if let Some(position) = candidate_chars
            .windows(pattern_chars.len())
            .position(|window| window == pattern_chars.as_slice())
        {
            score += (pattern_chars.len() as i64) * 10;
            if position == 0 {
                score += 30;
            } else if is_separator(candidate_chars[position - 1]) {
                score += 15;
            }
        }
    }
    Some(score)
}

/// Score whitespace-separated terms against a candidate. Every term must
/// match, and the score is the sum of term scores plus a small bonus for
/// consecutive terms in the original order.
pub fn score_terms(query: &str, candidate: &str) -> Option<i64> {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return Some(0);
    }
    let mut total = 0i64;
    for term in &terms {
        total += score_single(term, candidate)?;
    }
    if terms.len() > 1 {
        let joined = terms.join(" ");
        if let Some(bonus) = score_single(&joined, candidate) {
            total += bonus / 4;
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_exact_and_prefix_matches() {
        let exact = score_single("report", "report.pdf").unwrap();
        let prefix = score_single("report", "my-report.pdf").unwrap();
        let scattered = score_single("report", "r-e-p-o-r-t-notes.txt").unwrap();
        assert!(exact > prefix, "{exact} > {prefix}");
        assert!(prefix > scattered, "{prefix} > {scattered}");
    }

    #[test]
    fn case_insensitive_and_subsequence() {
        assert!(score_single("readme", "README.md").is_some());
        assert!(score_single("rdm", "README.md").is_some());
        assert_eq!(score_single("xyz", "README.md"), None);
        assert_eq!(score_single("", "anything"), Some(0));
        assert_eq!(score_single("a", ""), None);
    }

    #[test]
    fn terms_must_all_match() {
        assert!(score_terms("q4 report", "Report Q4 final.pdf").is_some());
        assert_eq!(score_terms("q4 budget", "Report Q4 final.pdf"), None);
        assert_eq!(score_terms("   ", "anything"), Some(0));
    }

    #[test]
    fn word_boundaries_score_higher() {
        let boundary = score_single("fb", "foo-bar").unwrap();
        let inside = score_single("fb", "afbc").unwrap();
        assert!(boundary > inside, "{boundary} > {inside}");
    }
}
