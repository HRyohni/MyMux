//! Port of src/shared/fuzzy.ts.

fn find(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(hay.len()));
    }
    (from..=hay.len().saturating_sub(needle.len())).find(|&i| hay[i..].starts_with(needle))
}

/// Score of `query` as a subsequence of `path` (higher is better), or -1 when it does not match.
/// Matches in the file name and consecutive matches count for more.
pub fn fuzzy_score(path: &str, query: &str) -> f64 {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    if q.is_empty() {
        return 0.0;
    }
    let p: Vec<char> = path.to_lowercase().chars().collect();
    let name_start = p.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    if let Some(direct) = find(&p, &q, name_start) {
        return 1000.0 - (direct - name_start) as f64 * 2.0 - (p.len() - name_start) as f64;
    }
    let mut score = 0.0;
    let mut pi = 0;
    let mut streak = 0.0;
    for ch in q {
        let Some(found) = p.iter().skip(pi).position(|&c| c == ch).map(|i| i + pi) else { return -1.0 };
        streak = if found == pi { streak + 1.0 } else { 0.0 };
        score += 1.0 + streak * 2.0 + if found >= name_start { 2.0 } else { 0.0 };
        pi = found + 1;
    }
    score - p.len() as f64 * 0.01
}

/// The best `limit` matches of `query` (backslashes read as slashes), best first.
pub fn rank_files(files: &[String], query: &str, limit: usize) -> Vec<String> {
    let q = query.replace('\\', "/");
    if q.is_empty() {
        return files.iter().take(limit).cloned().collect();
    }
    let mut scored: Vec<(&String, f64)> = files.iter().map(|f| (f, fuzzy_score(f, &q))).filter(|(_, s)| *s >= 0.0).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.chars().count().cmp(&b.0.chars().count())));
    scored.into_iter().take(limit).map(|(f, _)| f.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<String> {
        ["src/main/agent.ts", "src/renderer/src/store.ts", "README.md", "src/renderer/src/components/Chat.tsx", "docs/storage.md"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn prefers_file_name_matches_and_drops_non_matches() {
        assert_eq!(rank_files(&files(), "store", 10)[0], "src/renderer/src/store.ts");
        assert!(rank_files(&files(), "zzz", 10).is_empty());
        assert_eq!(fuzzy_score("src/main/agent.ts", "xq"), -1.0);
    }

    #[test]
    fn matches_subsequences_across_directories_and_accepts_backslashes() {
        assert!(rank_files(&files(), "rcchat", 10).contains(&"src/renderer/src/components/Chat.tsx".to_string()));
        assert_eq!(rank_files(&files(), "main\\agent", 10), vec!["src/main/agent.ts"]);
    }

    #[test]
    fn returns_the_head_of_the_list_for_an_empty_query() {
        assert_eq!(rank_files(&files(), "", 2), files()[..2].to_vec());
    }
}
