//! Line diff used by the Edit/Write tool cards and the changed-files overview.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Same,
    Add,
    Del,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    pub old_no: Option<usize>,
    pub new_no: Option<usize>,
}

/// Above this many cell comparisons the LCS table is skipped and the middle is shown as replaced.
const MAX_CELLS: usize = 4_000_000;

/// Lines of a text; a final newline ends the last line instead of starting an empty one.
fn split(s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![];
    }
    let mut lines: Vec<String> = s.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
    if lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

pub fn diff_lines(old_text: &str, new_text: &str) -> Vec<DiffLine> {
    let a = split(old_text);
    let b = split(new_text);
    let mut start = 0;
    while start < a.len() && start < b.len() && a[start] == b[start] {
        start += 1;
    }
    let (mut end_a, mut end_b) = (a.len(), b.len());
    while end_a > start && end_b > start && a[end_a - 1] == b[end_b - 1] {
        end_a -= 1;
        end_b -= 1;
    }

    let mut out = Vec::new();
    let (mut old_no, mut new_no) = (1, 1);
    let mut same = |out: &mut Vec<DiffLine>, text: &str, o: &mut usize, n: &mut usize| {
        out.push(DiffLine { kind: DiffKind::Same, text: text.to_string(), old_no: Some(*o), new_no: Some(*n) });
        *o += 1;
        *n += 1;
    };
    let del = |out: &mut Vec<DiffLine>, text: &str, o: &mut usize| {
        out.push(DiffLine { kind: DiffKind::Del, text: text.to_string(), old_no: Some(*o), new_no: None });
        *o += 1;
    };
    let add = |out: &mut Vec<DiffLine>, text: &str, n: &mut usize| {
        out.push(DiffLine { kind: DiffKind::Add, text: text.to_string(), old_no: None, new_no: Some(*n) });
        *n += 1;
    };

    for line in &a[..start] {
        same(&mut out, line, &mut old_no, &mut new_no);
    }
    let n = end_a - start;
    let m = end_b - start;
    if n * m > MAX_CELLS {
        for line in &a[start..end_a] {
            del(&mut out, line, &mut old_no);
        }
        for line in &b[start..end_b] {
            add(&mut out, line, &mut new_no);
        }
    } else {
        // lcs[i][j] = length of the longest common subsequence of a[start+i..] and b[start+j..]
        let w = m + 1;
        let mut lcs = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * w + j] = if a[start + i] == b[start + j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a[start + i] == b[start + j] {
                same(&mut out, &a[start + i], &mut old_no, &mut new_no);
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                del(&mut out, &a[start + i], &mut old_no);
                i += 1;
            } else {
                add(&mut out, &b[start + j], &mut new_no);
                j += 1;
            }
        }
        while i < n {
            del(&mut out, &a[start + i], &mut old_no);
            i += 1;
        }
        while j < m {
            add(&mut out, &b[start + j], &mut new_no);
            j += 1;
        }
    }
    for line in &a[end_a..] {
        same(&mut out, line, &mut old_no, &mut new_no);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiffStats {
    pub added: usize,
    pub removed: usize,
}

pub fn diff_stats(old_text: &str, new_text: &str) -> DiffStats {
    let mut s = DiffStats::default();
    for l in diff_lines(old_text, new_text) {
        match l.kind {
            DiffKind::Add => s.added += 1,
            DiffKind::Del => s.removed += 1,
            DiffKind::Same => {}
        }
    }
    s
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffRow {
    Line(DiffLine),
    Gap(usize),
}

/// Keeps `context` unchanged lines around each change and folds the rest into gap rows.
pub fn collapse_context(lines: Vec<DiffLine>, context: usize) -> Vec<DiffRow> {
    let mut keep = vec![false; lines.len()];
    for (i, l) in lines.iter().enumerate() {
        if l.kind == DiffKind::Same {
            continue;
        }
        let lo = i.saturating_sub(context);
        let hi = (i + context).min(lines.len() - 1);
        for k in keep.iter_mut().take(hi + 1).skip(lo) {
            *k = true;
        }
    }
    let mut out = Vec::new();
    let mut hidden = 0;
    for (l, kept) in lines.into_iter().zip(keep) {
        if kept {
            if hidden > 0 {
                out.push(DiffRow::Gap(hidden));
                hidden = 0;
            }
            out.push(DiffRow::Line(l));
        } else {
            hidden += 1;
        }
    }
    if hidden > 0 {
        out.push(DiffRow::Gap(hidden));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(d: &[DiffLine]) -> Vec<String> {
        d.iter()
            .map(|l| {
                let k = match l.kind {
                    DiffKind::Same => "same",
                    DiffKind::Add => "add",
                    DiffKind::Del => "del",
                };
                format!("{k}:{}", l.text)
            })
            .collect()
    }

    #[test]
    fn marks_only_the_changed_lines() {
        let d = diff_lines("a\nb\nc", "a\nB\nc");
        assert_eq!(kinds(&d), ["same:a", "del:b", "add:B", "same:c"]);
        assert_eq!((d[3].old_no, d[3].new_no), (Some(3), Some(3)));
    }

    #[test]
    fn treats_an_empty_old_text_as_all_additions() {
        assert_eq!(diff_stats("", "x\ny"), DiffStats { added: 2, removed: 0 });
        assert_eq!(diff_stats("x\ny", ""), DiffStats { added: 0, removed: 2 });
        assert!(diff_lines("", "").is_empty());
    }

    #[test]
    fn ignores_crlf_vs_lf() {
        assert_eq!(diff_stats("a\r\nb", "a\nb"), DiffStats::default());
    }

    #[test]
    fn finds_an_insertion_in_the_middle() {
        assert_eq!(diff_stats("1\n2\n3\n4", "1\n2\nnovo\n3\n4"), DiffStats { added: 1, removed: 0 });
    }

    #[test]
    fn folds_distant_unchanged_lines_into_gaps() {
        let old: Vec<String> = (0..20).map(|i| format!("l{i}")).collect();
        let mut next = old.clone();
        next[10] = "promjena".into();
        let rows = collapse_context(diff_lines(&old.join("\n"), &next.join("\n")), 2);
        assert_eq!(rows[0], DiffRow::Gap(8));
        assert_eq!(rows.iter().filter(|r| !matches!(r, DiffRow::Gap(_))).count(), 6);
        assert_eq!(rows[rows.len() - 1], DiffRow::Gap(7));
    }
}
