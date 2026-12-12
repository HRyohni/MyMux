//! Token use and cost per day, project and model from the transcripts in ~/.claude/projects.
//! Assistant lines carry `message.usage`; one API response is written as several lines (one per
//! content block) with the same message id, and forks copy lines into new files, so responses are
//! counted once by id. Costs are ESTIMATES from the price table below, not billing data.
//! Each file's entries are cached by size and modification time, so a refresh rereads only what changed.

use chrono::{Local, NaiveDate, TimeZone};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
}

const fn price(input: f64, output: f64, cache_read: f64) -> Price {
    // Cache writes cost 1.25x input for the 5-minute TTL and 2x for the 1-hour TTL.
    Price { input, output, cache_write_5m: input * 1.25, cache_write_1h: input * 2.0, cache_read }
}

/// THE price table (Anthropic API list prices, USD per MTok, as of 12.2026). Matched by model id
/// prefix, first match wins, so more specific ids come first. Subscriptions are not billed per
/// token at all: for them this shows what the same use would cost on the API.
pub const PRICES: &[(&str, Price)] = &[
    ("claude-fable-5-2", price(8.0, 40.0, 0.20)),
    ("claude-mythos-5-2", price(8.0, 40.0, 0.20)),
    ("claude-fable-5-1", price(10.0, 50.0, 0.25)),
    ("claude-mythos-5-1", price(10.0, 50.0, 0.25)),
    ("claude-fable-5", price(10.0, 50.0, 1.0)),
    ("claude-mythos-5", price(10.0, 50.0, 1.0)),
    ("claude-opus-5-5", price(4.0, 20.0, 0.20)),
    ("claude-opus-5", price(5.0, 25.0, 0.50)),
    ("claude-opus-4-8", price(5.0, 25.0, 0.50)),
    ("claude-opus-4-7", price(5.0, 25.0, 0.50)),
    ("claude-opus-4-6", price(5.0, 25.0, 0.50)),
    ("claude-opus-4-5", price(5.0, 25.0, 0.50)),
    ("claude-opus-4", price(15.0, 75.0, 1.50)),
    ("claude-3-opus", price(15.0, 75.0, 1.50)),
    ("claude-sonnet-5-5", price(2.0, 10.0, 0.10)),
    ("claude-sonnet-5", price(2.0, 10.0, 0.20)),
    ("claude-sonnet-4", price(3.0, 15.0, 0.30)),
    ("claude-3-7-sonnet", price(3.0, 15.0, 0.30)),
    ("claude-3-5-sonnet", price(3.0, 15.0, 0.30)),
    ("claude-haiku-5-5", price(0.10, 0.50, 0.01)),
    ("claude-haiku-4-5", price(1.0, 5.0, 0.10)),
    ("claude-3-5-haiku", price(0.80, 4.0, 0.08)),
    ("claude-3-haiku", price(0.25, 1.25, 0.03)),
];

pub fn price_of(model: &str) -> Option<Price> {
    let m = model.strip_prefix("anthropic.").unwrap_or(model);
    PRICES.iter().find(|(id, _)| m.starts_with(id)).map(|(_, p)| *p)
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }
    fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write_5m += o.cache_write_5m;
        self.cache_write_1h += o.cache_write_1h;
        self.cache_read += o.cache_read;
    }
    /// Estimated USD; None for a model missing from the table.
    pub fn cost(&self, model: &str) -> Option<f64> {
        let p = price_of(model)?;
        let m = 1_000_000.0;
        Some(
            (self.input as f64 * p.input
                + self.output as f64 * p.output
                + self.cache_write_5m as f64 * p.cache_write_5m
                + self.cache_write_1h as f64 * p.cache_write_1h
                + self.cache_read as f64 * p.cache_read)
                / m,
        )
    }
}

/// One API response.
#[derive(Debug, Clone)]
struct Entry {
    key: u64,
    ts: i64,
    model: String,
    cwd: String,
    tokens: Tokens,
}

#[derive(Debug, Clone, Default)]
struct FileUsage {
    stamp: (u64, i64),
    entries: Vec<Entry>,
    /// `total_cost_usd` of result lines (rare in transcripts): (ts, usd).
    reported: Vec<(i64, f64)>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation: Option<CacheCreation>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Msg {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<Msg>,
    total_cost_usd: Option<f64>,
}

fn parse_ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

fn hash_of(parts: &[&str]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// Reads one transcript's usage.
fn read_file(path: &Path, text: &str) -> FileUsage {
    let mut out = FileUsage::default();
    let mut cwd = String::new();
    let file = path.to_string_lossy();
    for (n, raw) in text.lines().enumerate() {
        let is_assistant = raw.contains("\"usage\"");
        let is_result = raw.contains("\"total_cost_usd\"");
        if !is_assistant && !is_result && !(cwd.is_empty() && raw.contains("\"cwd\"")) {
            continue;
        }
        let Ok(line) = serde_json::from_str::<Line>(raw) else { continue };
        if let Some(c) = line.cwd.filter(|c| !c.is_empty()) {
            cwd = c;
        }
        let ts = line.timestamp.as_deref().and_then(parse_ts).unwrap_or(0);
        if line.kind == "result" {
            if let Some(c) = line.total_cost_usd {
                out.reported.push((ts, c));
            }
            continue;
        }
        if line.kind != "assistant" {
            continue;
        }
        let Some(msg) = line.message else { continue };
        let (Some(u), Some(model)) = (msg.usage, msg.model) else { continue };
        // Synthetic messages (errors, interrupts) carry no real usage.
        if model.starts_with('<') {
            continue;
        }
        let (w5, w1) = match &u.cache_creation {
            Some(c) if c.ephemeral_5m_input_tokens.is_some() || c.ephemeral_1h_input_tokens.is_some() => {
                (c.ephemeral_5m_input_tokens.unwrap_or(0), c.ephemeral_1h_input_tokens.unwrap_or(0))
            }
            _ => (u.cache_creation_input_tokens, 0),
        };
        let tokens = Tokens { input: u.input_tokens, output: u.output_tokens, cache_write_5m: w5, cache_write_1h: w1, cache_read: u.cache_read_input_tokens };
        let line_no = n.to_string();
        let key = match (&msg.id, &line.request_id) {
            (Some(id), req) => hash_of(&[id, req.as_deref().unwrap_or("")]),
            (None, _) => hash_of(&[&file, &line_no]),
        };
        // Lines of one response repeat its usage: keep the last (the most complete output count).
        if let Some(prev) = out.entries.iter_mut().rev().take(8).find(|e| e.key == key) {
            prev.tokens = tokens;
            continue;
        }
        out.entries.push(Entry { key, ts, model, cwd: cwd.clone(), tokens });
    }
    out
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, FileUsage>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn transcripts(root: &Path, since_ms: i64) -> Vec<(PathBuf, u64, i64)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                // <project>/<session>/subagents/agent-*.jsonl
                if depth < 3 {
                    stack.push((e.path(), depth + 1));
                }
                continue;
            }
            if e.path().extension().is_none_or(|x| x != "jsonl") {
                continue;
            }
            let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            // A file last written before the window holds nothing in it.
            if mtime >= since_ms {
                out.push((e.path(), meta.len(), mtime));
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bucket {
    pub tokens: Tokens,
    /// Estimated USD of the models the table knows.
    pub cost: f64,
    pub responses: u64,
}

impl Bucket {
    fn add(&mut self, t: &Tokens, cost: Option<f64>) {
        self.tokens.add(t);
        self.cost += cost.unwrap_or(0.0);
        self.responses += 1;
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// Every day of the window, oldest first, including empty ones.
    pub days: Vec<(NaiveDate, Bucket)>,
    /// Working folder -> totals, most expensive first.
    pub projects: Vec<(String, Bucket)>,
    /// Day -> project -> totals (for the tooltip of a day's bar).
    pub day_projects: BTreeMap<NaiveDate, Vec<(String, f64)>>,
    pub models: Vec<(String, Bucket)>,
    pub total: Bucket,
    /// Sum of `total_cost_usd` result lines in the window, when transcripts have any.
    pub reported_cost: Option<f64>,
    /// Models without a price (their tokens count, their cost does not).
    pub unpriced: Vec<String>,
    pub files: usize,
}

fn day_of(ts: i64) -> Option<NaiveDate> {
    Local.timestamp_millis_opt(ts).single().map(|d| d.date_naive())
}

/// Usage of the last `days` days (today included) from a `projects` folder.
pub fn report_from(root: &Path, days: u32, today: NaiveDate) -> Report {
    let first = today - chrono::Duration::days(days.saturating_sub(1) as i64);
    let since = Local.from_local_datetime(&first.and_hms_opt(0, 0, 0).unwrap()).earliest().map(|d| d.timestamp_millis()).unwrap_or(0);
    let files = transcripts(root, since);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    for (path, len, mtime) in &files {
        if cache.get(path).is_some_and(|f| f.stamp == (*len, *mtime)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let mut usage = read_file(path, &text);
        usage.stamp = (*len, *mtime);
        cache.insert(path.clone(), usage);
    }
    let mut seen = HashSet::new();
    let mut by_day: BTreeMap<NaiveDate, Bucket> = (0..days).map(|i| (first + chrono::Duration::days(i as i64), Bucket::default())).collect();
    let mut projects: HashMap<String, Bucket> = HashMap::new();
    let mut models: HashMap<String, Bucket> = HashMap::new();
    let mut day_projects: BTreeMap<NaiveDate, HashMap<String, f64>> = BTreeMap::new();
    let mut total = Bucket::default();
    let mut reported: Option<f64> = None;
    let mut unpriced = HashSet::new();
    for (path, _, _) in &files {
        let Some(f) = cache.get(path) else { continue };
        for (ts, c) in &f.reported {
            if *ts >= since {
                *reported.get_or_insert(0.0) += c;
            }
        }
        for e in &f.entries {
            let Some(day) = day_of(e.ts).filter(|d| *d >= first && *d <= today) else { continue };
            if !seen.insert(e.key) {
                continue;
            }
            let cost = e.tokens.cost(&e.model);
            if cost.is_none() {
                unpriced.insert(e.model.clone());
            }
            let cwd = if e.cwd.is_empty() { "?".to_string() } else { e.cwd.clone() };
            by_day.entry(day).or_default().add(&e.tokens, cost);
            *day_projects.entry(day).or_default().entry(cwd.clone()).or_default() += cost.unwrap_or(0.0);
            projects.entry(cwd).or_default().add(&e.tokens, cost);
            models.entry(e.model.clone()).or_default().add(&e.tokens, cost);
            total.add(&e.tokens, cost);
        }
    }
    let sorted = |m: HashMap<String, Bucket>| {
        let mut v: Vec<(String, Bucket)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cost.total_cmp(&a.1.cost).then(b.1.tokens.total().cmp(&a.1.tokens.total())));
        v
    };
    let mut unpriced: Vec<String> = unpriced.into_iter().collect();
    unpriced.sort();
    Report {
        days: by_day.into_iter().collect(),
        projects: sorted(projects),
        day_projects: day_projects
            .into_iter()
            .map(|(d, m)| {
                let mut v: Vec<(String, f64)> = m.into_iter().collect();
                v.sort_by(|a, b| b.1.total_cmp(&a.1));
                (d, v)
            })
            .collect(),
        models: sorted(models),
        total,
        reported_cost: reported,
        unpriced,
        files: files.len(),
    }
}

/// Usage of the last `days` days from ~/.claude/projects.
pub fn report(days: u32) -> Report {
    report_from(&crate::util::claude_dir().join("projects"), days, Local::now().date_naive())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn line(id: &str, req: &str, ts: &str, model: &str, input: u64, output: u64, cw: u64, cr: u64, cwd: &str) -> String {
        serde_json::json!({
            "type": "assistant", "timestamp": ts, "cwd": cwd, "requestId": req,
            "message": { "id": id, "model": model, "role": "assistant", "content": [{ "type": "text", "text": "x" }],
                "usage": { "input_tokens": input, "output_tokens": output, "cache_creation_input_tokens": cw, "cache_read_input_tokens": cr } }
        })
        .to_string()
    }

    #[test]
    fn prices_by_model_prefix() {
        assert_eq!(price_of("claude-opus-4-1-20250805").unwrap().input, 15.0);
        assert_eq!(price_of("claude-opus-4-5-20251101").unwrap().input, 5.0);
        assert_eq!(price_of("claude-sonnet-4-5-20250929").unwrap().output, 15.0);
        assert_eq!(price_of("claude-haiku-4-5-20251001").unwrap().cache_write_5m, 1.25);
        assert_eq!(price_of("claude-opus-5-5").unwrap().cache_write_1h, 8.0);
        assert!(price_of("gpt-4").is_none());
        let t = Tokens { input: 1_000_000, output: 1_000_000, cache_write_5m: 0, cache_write_1h: 0, cache_read: 1_000_000 };
        assert!((t.cost("claude-sonnet-4-6").unwrap() - 18.3).abs() < 1e-9);
    }

    #[test]
    fn counts_each_response_once_per_day_and_project() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("C--code-a");
        std::fs::create_dir_all(proj.join("s1").join("subagents")).unwrap();
        let today = Local::now().date_naive();
        let ts = |d: i64| {
            let day = today - chrono::Duration::days(d);
            Local.from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap()).unwrap().to_rfc3339()
        };
        let a = [
            r#"{"type":"user","cwd":"C:\\code\\a","message":{"role":"user","content":"hi"}}"#.to_string(),
            // One response written as two lines (thinking + text): counted once, with the last usage.
            line("m1", "r1", &ts(0), "claude-sonnet-4-6", 10, 5, 1000, 0, "C:\\code\\a"),
            line("m1", "r1", &ts(0), "claude-sonnet-4-6", 10, 50, 1000, 0, "C:\\code\\a"),
            line("m2", "r2", &ts(2), "claude-opus-4-1", 100, 100, 0, 2000, "C:\\code\\a"),
            line("m3", "r3", &ts(40), "claude-opus-4-1", 100, 100, 0, 0, "C:\\code\\a"),
            line("m4", "r4", &ts(0), "<synthetic>", 0, 0, 0, 0, "C:\\code\\a"),
            line("m5", "r5", &ts(1), "mystery-model", 7, 7, 0, 0, "C:\\code\\a"),
            r#"{"type":"result","total_cost_usd":0.25,"timestamp":"2000-01-01T00:00:00Z"}"#.to_string(),
        ]
        .join("\n");
        std::fs::write(proj.join("s1.jsonl"), &a).unwrap();
        // A fork copied m2 into another file; a subagent ran in another project folder.
        std::fs::write(proj.join("s2.jsonl"), line("m2", "r2", &ts(2), "claude-opus-4-1", 100, 100, 0, 2000, "C:\\code\\a")).unwrap();
        std::fs::write(proj.join("s1").join("subagents").join("agent-1.jsonl"), line("m6", "r6", &ts(0), "claude-haiku-4-5", 1000, 0, 0, 0, "C:\\code\\b")).unwrap();

        let r = report_from(dir.path(), 30, today);
        assert_eq!(r.days.len(), 30);
        assert_eq!(r.days.last().unwrap().0, today);
        assert_eq!(r.total.responses, 4);
        assert_eq!(r.total.tokens.output, 50 + 100 + 7);
        assert_eq!(r.unpriced, ["mystery-model"]);
        // Sonnet 4.6: 10 in, 50 out, 1000 5m-writes; Opus 4.1: 100 in, 100 out, 2000 reads; Haiku 4.5: 1000 in.
        let sonnet = (10.0 * 3.0 + 50.0 * 15.0 + 1000.0 * 3.75) / 1e6;
        let opus = (100.0 * 15.0 + 100.0 * 75.0 + 2000.0 * 1.5) / 1e6;
        let haiku = 1000.0 / 1e6;
        assert!((r.total.cost - (sonnet + opus + haiku)).abs() < 1e-12);
        assert!((r.days.last().unwrap().1.cost - (sonnet + haiku)).abs() < 1e-12);
        assert_eq!(r.projects.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["C:\\code\\a", "C:\\code\\b"]);
        assert_eq!(r.reported_cost, None);
        assert_eq!(r.models[0].0, "claude-opus-4-1");

        // Cached files are reused; a changed file is reread.
        std::fs::write(proj.join("s2.jsonl"), line("m9", "r9", &ts(0), "claude-opus-4-1", 0, 1000, 0, 0, "C:\\code\\a")).unwrap();
        let r2 = report_from(dir.path(), 30, today);
        assert_eq!(r2.total.tokens.output, 50 + 100 + 7 + 1000);
    }

    /// `cargo test -p mymux-store real_transcripts -- --ignored --nocapture`: timing on this machine's transcripts.
    #[test]
    #[ignore]
    fn real_transcripts() {
        let t = std::time::Instant::now();
        let r = report(30);
        let cold = t.elapsed();
        let t = std::time::Instant::now();
        let _ = report(30);
        println!("files {} responses {} cost {:.2} unpriced {:?} cold {cold:?} warm {:?}", r.files, r.total.responses, r.total.cost, r.unpriced, t.elapsed());
    }
}
