//! Conversations Claude Code stores in ~/.claude/projects/<cwd>/<session>.jsonl: listing, history, rename,
//! tag, delete, fork and search (port of the SDK's session functions and searchTranscripts/getSubagentHistory).
//!
//! The base folder honours CLAUDE_CONFIG_DIR like the CLI. Each project folder is the session's cwd with
//! every character but ASCII letters and digits replaced by `-` (long names are cut and get a hash).
//! A transcript is one JSON entry per line; messages form a tree through `parentUuid`, and the
//! conversation is the branch that ends in the newest message. Titles, tags and AI summaries are
//! appended lines that the last one of wins.

use crate::util;
use anyhow::{anyhow, bail, Result};
use mymux_core::types::{HistoryMessage, StoredSessionInfo, TranscriptHit};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Bytes read from each end of a transcript for listing.
const CHUNK: u64 = 65536;
const MAX_NAME: usize = 200;
const WIN: bool = cfg!(windows);

/// Newest first; `cwd` limits to one project (and its worktrees), None lists all projects.
pub fn list_sessions(cwd: Option<&str>, limit: usize) -> Vec<StoredSessionInfo> {
    Projects::current().list(cwd, limit)
}

pub fn session_info(session_id: &str, cwd: Option<&str>) -> Option<StoredSessionInfo> {
    Projects::current().info(session_id, cwd)
}

/// The visible conversation chain (user/assistant/system messages along the latest branch).
pub fn session_messages(session_id: &str, cwd: Option<&str>) -> Result<Vec<HistoryMessage>> {
    Projects::current().messages(session_id, cwd)
}

pub fn rename_session(session_id: &str, title: &str, cwd: Option<&str>) -> Result<()> {
    Projects::current().rename(session_id, title, cwd)
}

/// Sets or clears the tag; "archived" hides the session from the list.
pub fn tag_session(session_id: &str, tag: Option<&str>, cwd: Option<&str>) -> Result<()> {
    Projects::current().tag(session_id, tag, cwd)
}

pub fn delete_session(session_id: &str, cwd: Option<&str>) -> Result<()> {
    Projects::current().delete(session_id, cwd)
}

/// Copies the transcript (up to and including `up_to_message_id`) into a new session; returns its id.
pub fn fork_session(session_id: &str, cwd: Option<&str>, up_to_message_id: Option<&str>, title: Option<&str>) -> Result<String> {
    Projects::current().fork(session_id, cwd, up_to_message_id, title)
}

/// Full-text search over the prompts and replies of the most recent stored sessions.
pub fn search_transcripts(query: &str, cwd: Option<&str>) -> Vec<TranscriptHit> {
    Projects::current().search(query, cwd)
}

/// Transcripts of the subagents a stored session started, keyed by agent id.
pub fn subagent_history(session_id: &str, cwd: Option<&str>, agent_ids: &[String]) -> BTreeMap<String, Vec<HistoryMessage>> {
    Projects::current().subagents(session_id, cwd, agent_ids)
}

/// The folder a session started in `cwd` is stored in (it may not exist yet).
pub fn project_dir(cwd: &str) -> PathBuf {
    let p = Projects::current();
    p.root.join(p.dir_name(cwd))
}

// ---- names and paths ----

pub(crate) fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36 && b.iter().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { *c == b'-' } else { c.is_ascii_hexdigit() })
}

/// Every UTF-16 unit that is not an ASCII letter or digit becomes `-`.
fn sanitize(s: &str) -> String {
    s.chars().flat_map(|c| std::iter::repeat_n(if c.is_ascii_alphanumeric() { c } else { '-' }, c.len_utf16())).collect()
}

/// The 32-bit string hash the CLI appends to cut names, in base 36.
fn hash36(s: &str) -> String {
    let mut h: i32 = 0;
    for u in s.encode_utf16() {
        h = h.wrapping_shl(5).wrapping_sub(h).wrapping_add(u as i32);
    }
    let mut n = (h as i64).unsigned_abs();
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn full_name(path: &str) -> String {
    let s = sanitize(path);
    if s.len() <= MAX_NAME { s } else { format!("{}-{}", &s[..MAX_NAME], hash36(path)) }
}

fn fold(s: &str) -> String {
    if WIN { s.to_lowercase() } else { s.to_string() }
}

fn slashes(s: &str) -> String {
    fold(&s.replace('\\', "/"))
}

/// On Windows a path given with a drive letter is tried as written too when its real path differs.
fn path_variants(orig: &str, real: &str) -> Vec<String> {
    static DRIVE: OnceLock<Regex> = OnceLock::new();
    if !WIN {
        return vec![real.into()];
    }
    let Some(m) = DRIVE.get_or_init(|| Regex::new(r"(?s)^([A-Za-z]):[\\/]+(.*)$").unwrap()).captures(orig) else { return vec![real.into()] };
    let split = |s: &str| s.split(['\\', '/']).filter(|x| !x.is_empty()).map(String::from).collect::<Vec<_>>();
    let rest = split(&m[2]);
    let segs = split(real);
    let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase();
    let l = segs.len() as isize - rest.len() as isize;
    if l < 1 || !rest.iter().enumerate().all(|(p, d)| eq(d, &segs[l as usize + p])) || (l == 1 && eq(&segs[0], &format!("{}:", &m[1]))) {
        return vec![real.into()];
    }
    vec![real.into(), format!("{}:\\{}", &m[1], rest.join("\\"))]
}

/// `git worktree list` of the repository at `cwd`; empty when it is not one.
fn git_worktrees(cwd: &str) -> Vec<String> {
    let child = util::std_command("git")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=", "worktree", "list", "--porcelain"])
        .current_dir(cwd)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return Vec::new() };
    let mut stdout = child.stdout.take();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(out) = stdout.as_mut() {
            let _ = out.read_to_string(&mut s);
        }
        let _ = tx.send(s);
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(out) => {
            let ok = child.wait().is_ok_and(|s| s.success());
            if !ok {
                return Vec::new();
            }
            out.split('\n').filter_map(|l| l.strip_prefix("worktree ")).map(|l| l.trim_end_matches('\r').to_string()).collect()
        }
        Err(_) => {
            let _ = child.kill();
            Vec::new()
        }
    }
}

// ---- reading the ends of a transcript ----

struct Ends {
    head: String,
    tail: String,
    mtime: i64,
    size: u64,
}

fn read_ends(path: &Path) -> Option<Ends> {
    let mut f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let size = meta.len();
    let mut buf = vec![0; CHUNK.min(size) as usize];
    f.read_exact(&mut buf).ok()?;
    let head = String::from_utf8_lossy(&buf).into_owned();
    let tail = if size > CHUNK {
        f.seek(SeekFrom::Start(size - CHUNK)).ok()?;
        let mut t = vec![0; CHUNK as usize];
        f.read_exact(&mut t).ok()?;
        String::from_utf8_lossy(&t).into_owned()
    } else {
        head.clone()
    };
    Some(Ends { head, tail, mtime: util::mtime_ms(&meta), size })
}

/// The JSON string after `"key":"` from `from`, unescaped.
fn string_at(s: &str, from: usize) -> Option<(String, usize)> {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => {
                let raw = &s[from..i];
                let v = if raw.contains('\\') { serde_json::from_str(&format!("\"{raw}\"")).unwrap_or_else(|_| raw.to_string()) } else { raw.to_string() };
                return Some((v, i));
            }
            _ => i += 1,
        }
    }
    None
}

fn patterns(key: &str) -> [String; 2] {
    [format!("\"{key}\":\""), format!("\"{key}\": \"")]
}

/// First value of a string field, by plain text search.
fn first_field(s: &str, key: &str) -> Option<String> {
    for p in patterns(key) {
        if let Some(at) = s.find(&p) {
            if let Some((v, _)) = string_at(s, at + p.len()) {
                return Some(v);
            }
        }
    }
    None
}

/// Last value of a string field, by plain text search.
fn last_field(s: &str, key: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for p in patterns(key) {
        let mut from = 0;
        while let Some(off) = s[from..].find(&p) {
            let at = from + off;
            let Some((v, end)) = string_at(s, at + p.len()) else { break };
            if best.as_ref().is_none_or(|(b, _)| at > *b) {
                best = Some((at, v));
            }
            from = end + 1;
        }
    }
    best.map(|(_, v)| v)
}

/// The string `key` of the last line (of `kind`, if given) that has it, parsed as JSON.
fn last_line_field(s: &str, key: &str, kind: Option<&str>) -> Option<String> {
    let needle = format!("\"{key}\":");
    let ty = kind.map(|k| format!("\"type\":\"{k}\""));
    for line in s.rsplit('\n') {
        if !line.contains(&needle) || ty.as_ref().is_some_and(|t| !line.contains(t.as_str())) {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if kind.is_none_or(|k| v["type"] == k) {
                if let Some(x) = v[key].as_str() {
                    return Some(x.to_string());
                }
            }
        }
    }
    None
}

/// The string `key` of the first line that has it, parsed as JSON.
fn first_line_field(s: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    s.split('\n').filter(|l| l.contains(&needle)).find_map(|l| serde_json::from_str::<Value>(l).ok()?[key].as_str().map(String::from))
}

fn truncate_units(s: &str, max: usize) -> String {
    let mut n = 0;
    s.chars().take_while(|c| {
        n += c.len_utf16();
        n <= max
    })
    .collect()
}

/// Display text of a user prompt, or None for tool results, meta messages and wrapped command output.
fn prompt_title(e: &Value, command_fallback: &mut String) -> Option<String> {
    static COMMAND: OnceLock<Regex> = OnceLock::new();
    static BASH: OnceLock<Regex> = OnceLock::new();
    static SKIP: OnceLock<Regex> = OnceLock::new();
    if e["type"] != "user" || e["isMeta"] == true || e["isCompactSummary"] == true {
        return None;
    }
    let content = &e["message"]["content"];
    let mut texts: Vec<&str> = Vec::new();
    if let Some(s) = content.as_str() {
        texts.push(s);
    } else if let Some(blocks) = content.as_array() {
        for b in blocks {
            if b["type"] == "tool_result" {
                return None;
            }
            if b["type"] == "text" {
                if let Some(t) = b["text"].as_str() {
                    texts.push(t);
                }
            }
        }
    }
    for s in texts {
        let i = s.replace('\n', " ");
        let i = i.trim();
        if i.is_empty() {
            continue;
        }
        if let Some(m) = COMMAND.get_or_init(|| Regex::new(r"<command-name>(.*?)</command-name>").unwrap()).captures(i) {
            if command_fallback.is_empty() {
                *command_fallback = m[1].to_string();
            }
            continue;
        }
        if let Some(m) = BASH.get_or_init(|| Regex::new(r"(?s)<bash-input>(.*?)</bash-input>").unwrap()).captures(i) {
            return Some(format!("! {}", m[1].trim()));
        }
        if SKIP.get_or_init(|| Regex::new(r"^(?:\s*<[a-z][\w-]*[\s>]|\[Request interrupted by user[^\]]*\])").unwrap()).is_match(i) {
            continue;
        }
        let units: usize = i.chars().map(char::len_utf16).sum();
        return Some(if units > 200 { format!("{}…", truncate_units(i, 200).trim()) } else { i.to_string() });
    }
    None
}

fn user_line(line: &str) -> bool {
    (line.contains("\"type\":\"user\"") || line.contains("\"type\": \"user\""))
        && !line.contains("\"tool_result\"")
        && !line.contains("\"isMeta\":true")
        && !line.contains("\"isMeta\": true")
        && !line.contains("\"isCompactSummary\":true")
        && !line.contains("\"isCompactSummary\": true")
}

/// The first real prompt in the head of a transcript.
fn first_prompt(head: &str) -> String {
    let mut fallback = String::new();
    for line in head.split('\n').filter(|l| user_line(l)) {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if let Some(t) = prompt_title(&v, &mut fallback) {
                return t;
            }
        }
    }
    fallback
}

/// "Image" or "Document" when the first prompt was only an attachment.
fn attachment_prompt(head: &str) -> String {
    for line in head.split('\n').filter(|l| user_line(l)) {
        if line.contains("\"type\":\"image\"") || line.contains("\"type\": \"image\"") {
            return "Image".into();
        }
        if line.contains("\"type\":\"document\"") || line.contains("\"type\": \"document\"") {
            return "Document".into();
        }
    }
    String::new()
}

/// A title as the CLI stores it: one line, no control characters, at most 200 characters.
fn clean_title(s: &str) -> String {
    let spaced: String = s.trim().chars().map(|c| if c.is_control() || is_format(c) { ' ' } else { c }).collect();
    spaced.chars().take(200).collect::<String>().trim().to_string()
}

fn is_format(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
}

fn sidecar_title(file: &Path, session_id: &str) -> Option<String> {
    let p = file.parent()?.join(session_id).join("custom-title.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
    Some(clean_title(v["customTitle"].as_str()?)).filter(|t| !t.is_empty())
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.is_empty())
}

/// Listing info from the two ends of a transcript; None for subagent transcripts and empty ones.
fn info_from(session_id: &str, e: &Ends, project_path: Option<&str>, sidecar: Option<String>) -> Option<StoredSessionInfo> {
    let first = e.head.split('\n').next().unwrap_or_default();
    if first.contains("\"isSidechain\":true") || first.contains("\"isSidechain\": true") {
        return None;
    }
    let (head, tail) = (e.head.as_str(), e.tail.as_str());
    let custom = non_empty(last_field(tail, "customTitle"))
        .or(sidecar)
        .or_else(|| non_empty(last_field(head, "customTitle")))
        .or_else(|| non_empty(last_field(tail, "aiTitle")))
        .or_else(|| non_empty(last_field(head, "aiTitle")));
    let prompt = non_empty(Some(first_prompt(head)));
    let created_at = first_field(head, "timestamp").and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map(|d| d.timestamp_millis());
    let summary = custom
        .clone()
        .or_else(|| non_empty(last_field(tail, "lastPrompt")))
        .or_else(|| non_empty(last_field(tail, "summary")))
        .or_else(|| prompt.clone())
        .or_else(|| non_empty(Some(attachment_prompt(head))))?;
    let git_branch = non_empty(last_field(tail, "gitBranch")).or_else(|| non_empty(first_field(head, "gitBranch")));
    let cwd = non_empty(last_line_field(tail, "relocatedCwd", Some("relocated")))
        .or_else(|| non_empty(first_field(head, "cwd")))
        .or_else(|| project_path.map(String::from).filter(|s| !s.is_empty()));
    let tag_line = tail.split('\n').rfind(|l| l.contains("\"type\":\"tag\"") && l.contains("\"tag\":\""));
    let tag = tag_line.and_then(|l| non_empty(last_field(l, "tag")));
    Some(StoredSessionInfo {
        session_id: session_id.into(),
        summary,
        last_modified: e.mtime,
        file_size: Some(e.size),
        custom_title: custom,
        first_prompt: prompt,
        git_branch,
        cwd,
        tag,
        created_at,
    })
}

/// The session this one was continued in, when the tail says so after its last real message.
fn continued_in(tail: &str) -> Option<String> {
    const MARK: &str = "\"type\":\"continued-in\"";
    if !tail.contains(MARK) {
        return None;
    }
    for line in tail.rsplit('\n') {
        let mark = line.contains(MARK);
        let msg = line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"");
        if !mark && !msg {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if mark && v["type"] == "continued-in" {
            if let Some(id) = v["continuedInSessionId"].as_str() {
                return is_uuid(id).then(|| id.to_string());
            }
        }
        if msg && real_message(&v) {
            return None;
        }
    }
    None
}

fn real_message(v: &Value) -> bool {
    if v["type"] == "assistant" {
        return v["isApiErrorMessage"] != true && v["message"]["stop_reason"].is_string();
    }
    prompt_title(v, &mut String::new()).is_some()
}

// ---- the message tree ----

type Entry = Value;

fn s<'a>(e: &'a Entry, k: &str) -> Option<&'a str> {
    e.get(k).and_then(Value::as_str)
}

fn uuid_of(e: &Entry) -> &str {
    s(e, "uuid").unwrap_or_default()
}

fn parent_of(e: &Entry) -> Option<&str> {
    s(e, "parentUuid").filter(|p| !p.is_empty())
}

fn is_msg(e: &Entry) -> bool {
    matches!(s(e, "type"), Some("user" | "assistant"))
}

fn flag(e: &Entry, k: &str) -> bool {
    e.get(k) == Some(&Value::Bool(true))
}

fn has_team(e: &Entry) -> bool {
    e.get("teamName").is_some_and(|t| !t.is_null() && t != "")
}

fn message_id(e: &Entry) -> Option<&str> {
    if s(e, "type") != Some("assistant") {
        return None;
    }
    e["message"]["id"].as_str()
}

fn block_ids<'a>(e: &'a Entry, kind: &str, key: &str) -> Vec<&'a str> {
    e["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == kind).filter_map(|b| b[key].as_str()).collect()
}

fn is_tool_result(e: &Entry) -> bool {
    s(e, "type") == Some("user") && parent_of(e).is_some() && e["message"]["content"].as_array().is_some_and(|a| a.iter().any(|b| b["type"] == "tool_result"))
}

/// Parses transcript lines, keeping the entries of `kinds` that have a uuid.
fn parse_entries(text: &str, kinds: &[&str]) -> Vec<Entry> {
    text.split('\n')
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .filter(|v| v.get("uuid").is_some_and(Value::is_string) && s(v, "type").is_some_and(|t| kinds.contains(&t)))
        .collect()
}

/// Entries by uuid; a repeated uuid keeps its first place and its last content.
struct Nodes {
    order: Vec<String>,
    map: HashMap<String, Entry>,
}

impl Nodes {
    fn new(entries: &[Entry]) -> Self {
        let mut n = Nodes { order: Vec::new(), map: HashMap::new() };
        for e in entries {
            let id = uuid_of(e).to_string();
            if n.map.insert(id.clone(), e.clone()).is_none() {
                n.order.push(id);
            }
        }
        n
    }

    fn get(&self, id: &str) -> Option<&Entry> {
        self.map.get(id)
    }

    fn values(&self) -> impl Iterator<Item = &Entry> {
        self.order.iter().filter_map(|id| self.map.get(id))
    }

    fn set_parent(&mut self, id: &str, parent: &str) {
        if let Some(e) = self.map.get_mut(id) {
            e["parentUuid"] = Value::String(parent.into());
        }
    }

    /// Re-hangs the messages a compaction kept, so the chain runs through them.
    fn relink_compactions(&mut self) {
        let boundaries: Vec<Entry> = self.values().filter(|e| s(e, "type") == Some("system") && s(e, "subtype") == Some("compact_boundary")).cloned().collect();
        for b in boundaries {
            let meta = &b["compactMetadata"];
            if let Some(pm) = meta.get("preservedMessages").filter(|v| v.is_object()) {
                let uuids: Vec<String> = pm["uuids"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
                let Some(anchor) = pm["anchorUuid"].as_str() else { continue };
                if uuids.is_empty() || uuids.iter().any(|u| self.get(u).is_none()) {
                    continue;
                }
                let mut prev = anchor.to_string();
                for u in &uuids {
                    self.set_parent(u, &prev);
                    prev = u.clone();
                }
                let (first, last) = (&uuids[0], uuids.last().unwrap());
                let hang: Vec<String> = self.values().filter(|e| parent_of(e) == Some(anchor) && uuid_of(e) != first).map(|e| uuid_of(e).to_string()).collect();
                for h in hang {
                    self.set_parent(&h, last);
                }
            } else if let Some(seg) = meta.get("preservedSegment").filter(|v| v.is_object()) {
                let (Some(head), Some(anchor), Some(tail)) = (seg["headUuid"].as_str(), seg["anchorUuid"].as_str(), seg["tailUuid"].as_str()) else { continue };
                self.set_parent(head, anchor);
                let hang: Vec<String> = self.values().filter(|e| parent_of(e) == Some(anchor) && uuid_of(e) != head).map(|e| uuid_of(e).to_string()).collect();
                for h in hang {
                    self.set_parent(&h, tail);
                }
            }
        }
    }
}

/// The conversation along the newest branch: from the newest main-thread message back to the root,
/// plus the parallel tool calls and results that hang off it.
fn build_chain(entries: &[Entry]) -> Vec<Entry> {
    let mut n = Nodes::new(entries);
    n.relink_compactions();
    let pos: HashMap<&str, usize> = entries.iter().enumerate().map(|(i, e)| (uuid_of(e), i)).collect();
    let at = |e: &Entry| pos.get(uuid_of(e)).map_or(-1, |&i| i as isize);
    let main = |e: &Entry| !flag(e, "isSidechain") && !has_team(e) && s(e, "type") != Some("progress") && !(s(e, "type") == Some("attachment") && e["attachment"]["type"] == "fork_briefing");
    let parents: HashSet<&str> = n.values().filter_map(parent_of).collect();
    let main_parents: HashSet<&str> = n.values().filter(|e| main(e)).filter_map(parent_of).collect();
    let mut tips: Vec<&Entry> = n.values().filter(|e| main(e) && !main_parents.contains(uuid_of(e))).collect();
    tips.sort_by_key(|e| std::cmp::Reverse(at(e)));
    let mut seen: HashSet<String> = HashSet::new();
    let mut leaf: Option<Entry> = None;
    for tip in tips {
        let mut walked = Vec::new();
        let mut cur = Some(tip);
        while let Some(c) = cur {
            let id = uuid_of(c).to_string();
            if seen.contains(&id) || walked.contains(&id) {
                break;
            }
            if is_msg(c) {
                leaf = Some(c.clone());
                break;
            }
            walked.push(id);
            cur = parent_of(c).and_then(|p| n.get(p));
        }
        if leaf.is_some() {
            break;
        }
        seen.extend(walked);
    }
    let leaf = match leaf {
        Some(l) => l,
        None => {
            let mut found: Vec<&Entry> = Vec::new();
            for root in n.values().filter(|e| !parents.contains(uuid_of(e))) {
                let mut cur = Some(root);
                let mut walked = HashSet::new();
                while let Some(c) = cur {
                    if !walked.insert(uuid_of(c)) {
                        break;
                    }
                    if is_msg(c) {
                        found.push(c);
                        break;
                    }
                    cur = parent_of(c).and_then(|p| n.get(p));
                }
            }
            let plain: Vec<&Entry> = found.iter().copied().filter(|e| !flag(e, "isSidechain") && !has_team(e) && !flag(e, "isMeta")).collect();
            let pool = if plain.is_empty() { &found } else { &plain };
            match pool.iter().copied().reduce(|a, b| if at(b) > at(a) { b } else { a }) {
                Some(l) => l.clone(),
                None => return Vec::new(),
            }
        }
    };
    let mut chain = Vec::new();
    let mut on_chain: HashSet<String> = HashSet::new();
    let mut cur = n.get(uuid_of(&leaf));
    while let Some(c) = cur {
        if !on_chain.insert(uuid_of(c).to_string()) {
            break;
        }
        chain.push(c.clone());
        cur = parent_of(c).and_then(|p| n.get(p));
    }
    chain.reverse();
    add_parallel(&n, chain, &mut on_chain)
}

/// Assistant turns are written as one entry per content block. When Claude calls tools in parallel
/// the blocks and their results branch off the chain; they are put back after the turn's last block.
fn add_parallel(n: &Nodes, chain: Vec<Entry>, on_chain: &mut HashSet<String>) -> Vec<Entry> {
    let assistants: Vec<&Entry> = chain.iter().filter(|e| s(e, "type") == Some("assistant")).collect();
    if assistants.is_empty() {
        return chain;
    }
    let mut last_of: HashMap<&str, &Entry> = HashMap::new();
    for e in &assistants {
        if let Some(id) = message_id(e) {
            last_of.insert(id, e);
        }
    }
    let mut by_msg: HashMap<&str, Vec<&Entry>> = HashMap::new();
    let mut tool_owner: HashMap<&str, Option<&Entry>> = HashMap::new();
    let mut results: Vec<&Entry> = Vec::new();
    for e in n.values() {
        if let Some(id) = message_id(e) {
            by_msg.entry(id).or_default().push(e);
            for t in block_ids(e, "tool_use", "id") {
                let prev = tool_owner.get(t).copied();
                let keep = match prev {
                    None => Some(e),
                    Some(Some(p)) if message_id(p) == Some(id) => Some(e),
                    _ => None,
                };
                tool_owner.insert(t, keep);
            }
        } else if is_tool_result(e) {
            results.push(e);
        }
    }
    let same_thread = |a: &Entry, b: &Entry| flag(a, "isSidechain") == flag(b, "isSidechain") && a.get("agentId") == b.get("agentId");
    // Parent uuid -> tool results hanging off it, by direct parent, source assistant or tool_use id.
    let mut children: HashMap<&str, Vec<&Entry>> = HashMap::new();
    let mut linked: HashSet<(&str, &str)> = HashSet::new();
    for &e in &results {
        let mut parents: Vec<&str> = parent_of(e).into_iter().collect();
        if let Some(src) = s(e, "sourceToolAssistantUUID").filter(|src| Some(*src) != parent_of(e)).and_then(|src| n.get(src)) {
            if same_thread(e, src) {
                parents.push(uuid_of(src));
            }
        }
        for t in block_ids(e, "tool_result", "tool_use_id") {
            if let Some(Some(w)) = tool_owner.get(t) {
                if same_thread(e, w) {
                    parents.push(uuid_of(w));
                }
            }
        }
        for p in parents {
            if linked.insert((p, uuid_of(e))) {
                children.entry(p).or_default().push(e);
            }
        }
    }
    let child_list = |id: &str| children.get(id).cloned().unwrap_or_default();
    let chain_results: HashSet<&str> = chain.iter().flat_map(|e| block_ids(e, "tool_result", "tool_use_id")).collect();
    let index: HashMap<&str, usize> = n.order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    let mut done: HashSet<&str> = HashSet::new();
    let mut extra: HashMap<String, Vec<Entry>> = HashMap::new();
    for e in &assistants {
        let Some(id) = message_id(e) else { continue };
        if !done.insert(id) {
            continue;
        }
        let group: Vec<&Entry> = by_msg.get(id).cloned().unwrap_or_else(|| vec![e]);
        let in_group: HashSet<&str> = group.iter().map(|g| uuid_of(g)).collect();
        let mut blocks: Vec<&Entry> = group.iter().copied().filter(|g| !on_chain.contains(uuid_of(g))).collect();
        let (mut direct, mut indirect): (Vec<&Entry>, Vec<&Entry>) = (Vec::new(), Vec::new());
        let mut picked: HashSet<&str> = HashSet::new();
        for g in &group {
            for c in child_list(uuid_of(g)) {
                if on_chain.contains(uuid_of(c)) || !picked.insert(uuid_of(c)) {
                    continue;
                }
                if parent_of(c).is_some_and(|p| in_group.contains(p)) { direct.push(c) } else { indirect.push(c) }
            }
        }
        if !indirect.is_empty() {
            let mut answered: HashSet<&str> = chain_results.clone();
            answered.extend(direct.iter().flat_map(|d| block_ids(d, "tool_result", "tool_use_id")));
            indirect.sort_by_key(|c| index.get(uuid_of(c)).copied().unwrap_or(usize::MAX));
            for c in indirect {
                let ids = block_ids(c, "tool_result", "tool_use_id");
                let answers_group = ids.iter().any(|t| !answered.contains(t) && tool_owner.get(t).copied().flatten().is_some_and(|w| in_group.contains(uuid_of(w))));
                if answers_group {
                    answered.extend(ids);
                    direct.push(c);
                }
            }
        }
        if blocks.is_empty() && direct.is_empty() {
            continue;
        }
        let ts = |e: &&Entry| s(e, "timestamp").unwrap_or_default().to_string();
        blocks.sort_by_key(ts);
        direct.sort_by_key(ts);
        let after = uuid_of(last_of[id]).to_string();
        let all: Vec<Entry> = blocks.into_iter().chain(direct).cloned().collect();
        for a in &all {
            on_chain.insert(uuid_of(a).to_string());
        }
        extra.insert(after, all);
    }
    if extra.is_empty() {
        return chain;
    }
    let mut out = Vec::new();
    for e in chain {
        let more = extra.remove(uuid_of(&e));
        out.push(e);
        out.extend(more.into_iter().flatten());
    }
    out
}

/// Prompts typed while Claude was working are stored as `queued_command` attachments; once a reply
/// follows they count as user messages.
fn with_queued_prompts(entries: Vec<Entry>, keep_meta: bool) -> Vec<Entry> {
    let mut replied = vec![false; entries.len()];
    let mut next: Option<&str> = None;
    for (i, e) in entries.iter().enumerate().rev() {
        replied[i] = next == Some("reply");
        if s(e, "type") == Some("assistant") || is_tool_result(e) {
            next = Some("reply");
        } else if s(e, "type") == Some("user") && !flag(e, "isMeta") && !flag(e, "isCompactSummary") {
            next = Some("prompt");
        }
    }
    let mut known: HashSet<String> = entries.iter().map(|e| uuid_of(e).to_string()).collect();
    entries
        .into_iter()
        .zip(replied)
        .map(|(e, replied)| {
            let a = &e["attachment"];
            let prompt = &a["prompt"];
            if !replied || s(&e, "type") != Some("attachment") || a["type"] != "queued_command" || (a["isMeta"] == true && !keep_meta) || !(prompt.is_string() || prompt.is_array()) {
                return e;
            }
            // The message takes the uuid the prompt had in the queue, unless that one is already in the transcript.
            let id = a["source_uuid"].as_str().filter(|u| !u.is_empty()).unwrap_or(uuid_of(&e)).to_string();
            if id != uuid_of(&e) && !known.insert(id.clone()) {
                return e;
            }
            let mut u = json!({
                "type": "user",
                "uuid": id,
                "parentUuid": e.get("parentUuid").cloned().unwrap_or(Value::Null),
                "sessionId": e.get("sessionId").cloned().unwrap_or(Value::Null),
                "timestamp": e.get("timestamp").cloned().unwrap_or(Value::Null),
                "message": { "role": "user", "content": prompt.clone() },
                "isQueuedCommand": true,
            });
            for k in ["isMeta", "isSidechain", "teamName"] {
                if let Some(v) = a.get(k).filter(|_| k == "isMeta").or_else(|| e.get(k)) {
                    u[k] = v.clone();
                }
            }
            u
        })
        .collect()
}

fn history(e: &Entry) -> HistoryMessage {
    HistoryMessage { kind: s(e, "type").unwrap_or_default().into(), uuid: s(e, "uuid").map(String::from), message: e.get("message").cloned().unwrap_or(Value::Null), parent_tool_use_id: None, timestamp: s(e, "timestamp").map(String::from) }
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn text_of(message: &Value) -> String {
    match &message["content"] {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().map(|b| if b["type"] == "text" { b["text"].as_str().unwrap_or_default() } else { "" }).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

// ---- the projects folder ----

struct Found {
    file: PathBuf,
    project_path: Option<String>,
}

struct Candidate {
    session_id: String,
    file: PathBuf,
    mtime: i64,
    project_path: Option<String>,
    own_worktrees: Vec<String>,
}

/// One `projects` folder; tests point it at a temporary directory.
pub(crate) struct Projects {
    root: PathBuf,
    /// CLAUDE_CODE_PROJECT_DIR_NAME, honoured with CLAUDE_CONFIG_DIR.
    name_override: Option<String>,
}

impl Projects {
    fn current() -> Self {
        let custom = std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty());
        let name = std::env::var("CLAUDE_CODE_PROJECT_DIR_NAME").ok().filter(|n| custom && valid_dir_name(n));
        Projects { root: util::claude_dir().join("projects"), name_override: name }
    }

    #[cfg(test)]
    fn at(claude: &Path) -> Self {
        Projects { root: claude.join("projects"), name_override: None }
    }

    fn dir_name(&self, path: &str) -> String {
        self.name_override.clone().unwrap_or_else(|| full_name(path))
    }

    fn dir_names(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.root) else { return Vec::new() };
        rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }

    /// Whether a folder holds a transcript whose cwd is `path` (cut names can collide).
    fn holds_cwd(&self, dir: &Path, path: &str) -> bool {
        let want = fold(&sanitize(path));
        let Ok(rd) = std::fs::read_dir(dir) else { return false };
        rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".jsonl")).any(|e| {
            read_ends(&e.path()).is_some_and(|r| {
                let cwd = last_line_field(&r.tail, "relocatedCwd", Some("relocated")).or_else(|| first_line_field(&r.head, "cwd"));
                cwd.is_some_and(|c| fold(&sanitize(&c)) == want)
            })
        })
    }

    /// The project folders sessions started in `path` can be in.
    fn project_dirs(&self, path: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let own = self.root.join(self.dir_name(path));
        if own.is_dir() {
            out.push(own.clone());
        }
        let full = full_name(path);
        if self.name_override.is_some() && full != self.dir_name(path) {
            let p = self.root.join(&full);
            if p.is_dir() {
                out.push(p);
            }
            return out;
        }
        if full.len() <= MAX_NAME {
            return out;
        }
        let prefix = fold(&format!("{}-", &full[..MAX_NAME]));
        let own_s = fold(&own.to_string_lossy());
        for name in self.dir_names() {
            let p = self.root.join(&name);
            if fold(&name).starts_with(&prefix) && fold(&p.to_string_lossy()) != own_s && self.holds_cwd(&p, path) {
                out.push(p);
            }
        }
        out
    }

    /// Project folders of the other worktrees of the repository at `real`.
    fn worktree_dirs(&self, real: &str) -> Vec<(String, PathBuf)> {
        git_worktrees(real).into_iter().filter(|w| w != real).flat_map(|w| self.project_dirs(&w).into_iter().map(move |d| (w.clone(), d))).collect()
    }

    /// Project folders to look for a session in: those of `cwd` and its worktrees, else every one.
    fn search_dirs(&self, cwd: Option<&str>) -> Vec<(PathBuf, Option<String>)> {
        match cwd {
            Some(dir) => {
                let real = util::real_path(dir);
                let mut out: Vec<(PathBuf, Option<String>)> = Vec::new();
                let mut seen = HashSet::new();
                for v in path_variants(dir, &real) {
                    for d in self.project_dirs(&v) {
                        if seen.insert(fold(&d.to_string_lossy())) {
                            out.push((d, Some(v.clone())));
                        }
                    }
                }
                out.extend(self.worktree_dirs(&real).into_iter().map(|(w, d)| (d, Some(w))));
                out
            }
            None => self.dir_names().into_iter().map(|n| (self.root.join(n), None)).collect(),
        }
    }

    fn find(&self, session_id: &str, cwd: Option<&str>) -> Option<Found> {
        let name = format!("{session_id}.jsonl");
        self.search_dirs(cwd).into_iter().find_map(|(d, project_path)| {
            let file = d.join(&name);
            std::fs::metadata(&file).ok().filter(|m| m.is_file() && m.len() > 0).map(|_| Found { file, project_path })
        })
    }

    fn not_found(session_id: &str, cwd: Option<&str>) -> anyhow::Error {
        match cwd {
            Some(d) => anyhow!("Session {session_id} not found in project directory for {d}"),
            None => anyhow!("Session {session_id} not found in any project directory"),
        }
    }

    fn sessions_in(dir: &Path, need_mtime: bool, project_path: Option<&str>, own: &[String]) -> Vec<Candidate> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        rd.flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let id = name.strip_suffix(".jsonl").filter(|id| is_uuid(id))?.to_string();
                let file = e.path();
                let mtime = if need_mtime { util::mtime_ms(&std::fs::metadata(&file).ok()?) } else { 0 };
                Some(Candidate { session_id: id, file, mtime, project_path: project_path.map(String::from), own_worktrees: own.to_vec() })
            })
            .collect()
    }

    fn candidates(&self, cwd: Option<&str>, need_mtime: bool) -> Vec<Candidate> {
        let Some(dir) = cwd else {
            return self.dir_names().into_iter().flat_map(|n| Self::sessions_in(&self.root.join(n), need_mtime, None, &[])).collect();
        };
        let real = util::real_path(dir);
        let variants = path_variants(dir, &real);
        let worktrees = git_worktrees(&real);
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if worktrees.len() <= 1 {
            for v in &variants {
                for d in self.project_dirs(v) {
                    if seen.insert(fold(&d.to_string_lossy())) {
                        out.extend(Self::sessions_in(&d, need_mtime, Some(v), &[]));
                    }
                }
            }
            return out;
        }
        let mut names: Vec<(String, String, Option<String>)> = worktrees
            .iter()
            .map(|w| {
                let exact = fold(&self.dir_name(w));
                let cut = (exact.len() > MAX_NAME).then(|| exact[..MAX_NAME].to_string());
                (w.clone(), exact, cut)
            })
            .collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.1.len()));
        let own: Vec<String> = variants.iter().chain(&worktrees).cloned().collect();
        for v in &variants {
            for d in self.project_dirs(v) {
                let base = fold(&d.file_name().unwrap_or_default().to_string_lossy());
                if seen.insert(base) {
                    out.extend(Self::sessions_in(&d, need_mtime, Some(v), &own));
                }
            }
        }
        for name in self.dir_names() {
            let b = fold(&name);
            if seen.contains(&b) {
                continue;
            }
            let dir = self.root.join(&name);
            for (w, exact, cut) in &names {
                if b == *exact || cut.as_ref().is_some_and(|c| b.starts_with(&format!("{c}-")) && self.holds_cwd(&dir, w)) {
                    seen.insert(b.clone());
                    out.extend(Self::sessions_in(&dir, need_mtime, Some(w), &own));
                    break;
                }
            }
        }
        out
    }

    /// A session whose cwd is another folder that only shares the project folder name is not this project's.
    fn foreign(cwd: &str, project_path: &str, own: &[String]) -> bool {
        if own.iter().any(|o| slashes(o) == slashes(cwd)) {
            return false;
        }
        let collides = |a: &str, b: &str| fold(&sanitize(a)) == fold(&sanitize(b)) && slashes(a) != slashes(b);
        if !collides(cwd, project_path) || std::fs::metadata(cwd).is_err() {
            return false;
        }
        collides(&util::real_path(cwd), &util::real_path(project_path))
    }

    fn listed(&self, c: &Candidate) -> Option<StoredSessionInfo> {
        let ends = read_ends(&c.file)?;
        if let Some(next) = continued_in(&ends.tail) {
            if c.file.parent().map(|d| d.join(format!("{next}.jsonl"))).is_some_and(|f| read_ends(&f).is_some()) {
                return None;
            }
        }
        let sidecar = if last_field(&ends.tail, "customTitle").is_none() { sidecar_title(&c.file, &c.session_id) } else { None };
        let mut info = info_from(&c.session_id, &ends, c.project_path.as_deref(), sidecar)?;
        let cwd = last_line_field(&ends.tail, "relocatedCwd", Some("relocated")).or_else(|| first_line_field(&ends.head, "cwd"));
        if let (Some(cwd), Some(pp)) = (cwd, &c.project_path) {
            if Self::foreign(&cwd, pp, &c.own_worktrees) {
                return None;
            }
        }
        if c.mtime != 0 {
            info.last_modified = c.mtime;
        }
        Some(info)
    }

    fn list(&self, cwd: Option<&str>, limit: usize) -> Vec<StoredSessionInfo> {
        let mut cands = self.candidates(cwd, limit > 0);
        if limit == 0 {
            let mut best: HashMap<String, StoredSessionInfo> = HashMap::new();
            for i in cands.iter().filter_map(|c| self.listed(c)) {
                if best.get(&i.session_id).is_none_or(|b| i.last_modified > b.last_modified) {
                    best.insert(i.session_id.clone(), i);
                }
            }
            let mut out: Vec<_> = best.into_values().collect();
            out.sort_by(|a, b| b.last_modified.cmp(&a.last_modified).then_with(|| b.session_id.cmp(&a.session_id)));
            return out;
        }
        cands.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| b.session_id.cmp(&a.session_id)));
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for c in &cands {
            if out.len() >= limit {
                break;
            }
            if let Some(i) = self.listed(c) {
                if seen.insert(i.session_id.clone()) {
                    out.push(i);
                }
            }
        }
        out
    }

    fn info(&self, session_id: &str, cwd: Option<&str>) -> Option<StoredSessionInfo> {
        if !is_uuid(session_id) {
            return None;
        }
        let f = self.find(session_id, cwd)?;
        let ends = read_ends(&f.file)?;
        let sidecar = if last_field(&ends.tail, "customTitle").is_none() { sidecar_title(&f.file, session_id) } else { None };
        info_from(session_id, &ends, f.project_path.as_deref(), sidecar)
    }

    fn messages(&self, session_id: &str, cwd: Option<&str>) -> Result<Vec<HistoryMessage>> {
        if !is_uuid(session_id) {
            return Ok(Vec::new());
        }
        let Some(f) = self.find(session_id, cwd) else { return Ok(Vec::new()) };
        let text = String::from_utf8_lossy(&std::fs::read(&f.file)?).into_owned();
        let entries = parse_entries(&text, &["user", "assistant", "progress", "system", "attachment"]);
        let chain = with_queued_prompts(build_chain(&entries), false);
        Ok(chain.iter().filter(|e| is_msg(e) && !flag(e, "isMeta") && !flag(e, "isSidechain") && !has_team(e)).map(history).collect())
    }

    /// Appends one line to the session's transcript.
    fn append(&self, session_id: &str, line: &str, cwd: Option<&str>) -> Result<()> {
        let name = format!("{session_id}.jsonl");
        for (d, _) in self.search_dirs(cwd) {
            let file = d.join(&name);
            if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() > 0) {
                std::fs::OpenOptions::new().append(true).open(&file)?.write_all(line.as_bytes())?;
                return Ok(());
            }
        }
        Err(Self::not_found(session_id, cwd))
    }

    fn rename(&self, session_id: &str, title: &str, cwd: Option<&str>) -> Result<()> {
        if !is_uuid(session_id) {
            bail!("Invalid sessionId: {session_id}");
        }
        let title = title.trim();
        if title.is_empty() {
            bail!("title must be non-empty");
        }
        let line = json!({ "type": "custom-title", "customTitle": title, "sessionId": session_id }).to_string() + "\n";
        self.append(session_id, &line, cwd)
    }

    fn tag(&self, session_id: &str, tag: Option<&str>, cwd: Option<&str>) -> Result<()> {
        if !is_uuid(session_id) {
            bail!("Invalid sessionId: {session_id}");
        }
        let tag = match tag {
            Some(t) => {
                let t = clean_title(t);
                if t.is_empty() {
                    bail!("tag must be non-empty (use null to clear)");
                }
                t
            }
            None => String::new(),
        };
        let line = json!({ "type": "tag", "tag": tag, "sessionId": session_id }).to_string() + "\n";
        self.append(session_id, &line, cwd)
    }

    fn delete(&self, session_id: &str, cwd: Option<&str>) -> Result<()> {
        if !is_uuid(session_id) {
            bail!("Invalid sessionId: {session_id}");
        }
        let name = format!("{session_id}.jsonl");
        for (d, _) in self.search_dirs(cwd) {
            let file = d.join(&name);
            match std::fs::metadata(&file) {
                Ok(m) if m.len() > 0 => {
                    std::fs::remove_file(&file)?;
                    let _ = std::fs::remove_dir_all(d.join(session_id));
                    return Ok(());
                }
                _ => continue,
            }
        }
        Err(Self::not_found(session_id, cwd))
    }

    fn fork(&self, session_id: &str, cwd: Option<&str>, up_to: Option<&str>, title: Option<&str>) -> Result<String> {
        if !is_uuid(session_id) {
            bail!("Invalid sessionId: {session_id}");
        }
        let found = self.find(session_id, cwd).ok_or_else(|| match cwd {
            Some(d) => anyhow!("Session {session_id} not found in project directory for {d}"),
            None => anyhow!("Session {session_id} not found"),
        })?;
        let dir = found.file.parent().unwrap_or(Path::new(".")).to_path_buf();
        let bytes = std::fs::read(&found.file)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let mut transcript = Vec::new();
        let mut replacements = Vec::new();
        let (mut suppressed, mut atis, mut relocated) = (false, None, None);
        for v in text.split('\n').filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()) {
            let same = s(&v, "sessionId") == Some(session_id);
            match s(&v, "type") {
                Some("user" | "assistant" | "attachment" | "system" | "progress") if v["uuid"].is_string() => transcript.push(v),
                Some("history-suppression") => suppressed = true,
                Some("atis-latch") if same && v["atis"].as_str().is_some_and(|a| a.bytes().all(|b| (0x21..=0x7e).contains(&b))) => atis = Some(v["atis"].clone()),
                Some("content-replacement") if same => replacements.extend(v["replacements"].as_array().cloned().unwrap_or_default()),
                Some("relocated") if same && v["relocatedCwd"].as_str().is_some_and(|c| !c.is_empty()) => relocated = Some(v["relocatedCwd"].clone()),
                _ => {}
            }
        }
        let mut entries: Vec<Entry> = transcript.into_iter().filter(|e| !flag(e, "isSidechain")).collect();
        if entries.is_empty() {
            bail!("Session {session_id} has no messages to fork");
        }
        if let Some(upto) = up_to {
            let chain = build_chain(&entries);
            let mut first: HashMap<&str, usize> = HashMap::new();
            for (i, e) in entries.iter().enumerate() {
                first.entry(uuid_of(e)).or_insert(i);
            }
            let last_on_chain = chain.iter().filter_map(|e| first.get(uuid_of(e)).copied()).max();
            let rest = last_on_chain.map_or(&entries[..], |y| &entries[y + 1..]);
            let matches = |e: &Entry| uuid_of(e) == upto || (s(e, "type") == Some("attachment") && e["attachment"]["type"] == "queued_command" && e["attachment"]["source_uuid"] == upto);
            let hit = chain.iter().chain(rest).find(|e| uuid_of(e) == upto).or_else(|| chain.iter().chain(rest).find(|e| matches(e)));
            let end = match hit {
                Some(h) => first.get(uuid_of(h)).copied(),
                None => entries.iter().position(|e| uuid_of(e) == upto).or_else(|| entries.iter().position(matches)),
            };
            let Some(end) = end else { bail!("Message {upto} not found in session {session_id}") };
            entries.truncate(end + 1);
        }
        let new_ids: HashMap<String, String> = entries.iter().map(|e| (uuid_of(e).to_string(), new_uuid())).collect();
        let by_id: HashMap<&str, &Entry> = entries.iter().map(|e| (uuid_of(e), e)).collect();
        let kept: Vec<&Entry> = entries.iter().filter(|e| s(e, "type") != Some("progress")).collect();
        if kept.is_empty() {
            bail!("Session {session_id} has no messages to fork");
        }
        let fork_id = new_uuid();
        let now = now_iso();
        let mut out: Vec<Value> = Vec::new();
        if suppressed {
            out.push(json!({ "type": "history-suppression", "sessionId": fork_id, "cause": "fork_inherit", "ts": now }));
        }
        let map_id = |v: &Value| v.as_str().and_then(|id| new_ids.get(id)).map_or(v.clone(), |n| Value::String(n.clone()));
        for (i, e) in kept.iter().enumerate() {
            let mut m: Map<String, Value> = e.as_object().cloned().unwrap_or_default();
            // The new parent is the nearest ancestor that is not a progress entry.
            let mut parent = Value::Null;
            let mut up = parent_of(e);
            let mut walked = HashSet::new();
            while let Some(p) = up {
                let Some(x) = by_id.get(p) else { break };
                if s(x, "type") != Some("progress") || !walked.insert(p) {
                    parent = new_ids.get(p).map_or(Value::Null, |n| Value::String(n.clone()));
                    break;
                }
                up = parent_of(x);
            }
            if s(e, "type") == Some("system") && s(e, "subtype") == Some("model_refusal_fallback") {
                m.insert("neutralizedByFork".into(), Value::Bool(true));
            }
            if let Some(Value::Object(a)) = m.get_mut("attachment") {
                if a.get("type") == Some(&json!("deferred_tools_record")) {
                    if let Some(Value::Array(names)) = a.get_mut("nameOnlyAnnouncements") {
                        *names = names.iter().filter_map(|n| n.as_str().and_then(|id| new_ids.get(id)).map(|x| Value::String(x.clone()))).collect();
                    }
                }
                if a.get("type") == Some(&json!("queued_command")) {
                    if let Some(src) = a.get("source_uuid").and_then(Value::as_str).and_then(|id| new_ids.get(id)) {
                        a.insert("source_uuid".into(), Value::String(src.clone()));
                    }
                }
            }
            if s(e, "type") == Some("system") {
                if let Some(Value::Object(meta)) = m.get_mut("compactMetadata") {
                    for (key, fields) in [("preservedMessages", &["anchorUuid", "uuids", "allUuids"][..]), ("preservedSegment", &["headUuid", "anchorUuid", "tailUuid"][..])] {
                        if let Some(Value::Object(obj)) = meta.get_mut(key) {
                            for f in fields {
                                if let Some(v) = obj.get_mut(*f) {
                                    let mapped = match &*v {
                                        Value::Array(a) => Value::Array(a.iter().map(map_id).collect()),
                                        other => map_id(other),
                                    };
                                    *v = mapped;
                                }
                            }
                        }
                    }
                    meta.shift_remove("runningTurnSends");
                }
            }
            m.insert("uuid".into(), Value::String(new_ids[uuid_of(e)].clone()));
            m.insert("parentUuid".into(), parent);
            if let Some(l) = m.get("logicalParentUuid").cloned() {
                let mapped = if l.is_null() { Value::Null } else { l.as_str().and_then(|id| new_ids.get(id)).map_or(Value::Null, |n| Value::String(n.clone())) };
                m.insert("logicalParentUuid".into(), mapped);
            }
            m.insert("sessionId".into(), Value::String(fork_id.clone()));
            if i == kept.len() - 1 {
                m.insert("timestamp".into(), Value::String(now.clone()));
            }
            m.insert("isSidechain".into(), Value::Bool(false));
            for k in ["teamName", "agentName", "sessionKind", "slug", "sourceToolAssistantUUID", "summarizedTurnPromptUuids"] {
                m.shift_remove(k);
            }
            m.insert("forkedFrom".into(), json!({ "sessionId": session_id, "messageUuid": uuid_of(e) }));
            out.push(Value::Object(m));
        }
        if !replacements.is_empty() {
            out.push(json!({ "type": "content-replacement", "sessionId": fork_id, "replacements": replacements, "uuid": new_uuid(), "timestamp": now }));
        }
        if let Some(a) = atis {
            out.push(json!({ "type": "atis-latch", "sessionId": fork_id, "atis": a }));
        }
        if let Some(r) = relocated {
            out.push(json!({ "type": "relocated", "sessionId": fork_id, "relocatedCwd": r }));
        }
        let title = match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => t.to_string(),
            None => {
                let len = bytes.len();
                let head = String::from_utf8_lossy(&bytes[..len.min(CHUNK as usize)]).into_owned();
                let tail = String::from_utf8_lossy(&bytes[len.saturating_sub(CHUNK as usize)..]).into_owned();
                let base = match last_field(&tail, "customTitle") {
                    Some(c) => Some(c),
                    None => sidecar_title(&found.file, session_id).or_else(|| last_field(&head, "customTitle")),
                };
                let base = non_empty(base).or_else(|| non_empty(last_field(&tail, "aiTitle"))).or_else(|| non_empty(last_field(&head, "aiTitle"))).or_else(|| non_empty(Some(first_prompt(&head))));
                format!("{} (fork)", base.unwrap_or_else(|| "Forked session".into()))
            }
        };
        out.push(json!({ "type": "custom-title", "sessionId": fork_id, "customTitle": title, "uuid": new_uuid(), "timestamp": now }));
        let mut body = String::new();
        for v in &out {
            body.push_str(&v.to_string());
            body.push('\n');
        }
        std::fs::write(dir.join(format!("{fork_id}.jsonl")), body)?;
        Ok(fork_id)
    }

    fn search(&self, query: &str, cwd: Option<&str>) -> Vec<TranscriptHit> {
        let needle = query.trim().to_lowercase();
        if needle.chars().count() < 2 {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for s in self.list(cwd, 150) {
            if hits.len() >= 40 {
                break;
            }
            let Ok(msgs) = self.messages(&s.session_id, s.cwd.as_deref().or(cwd)) else { continue };
            for m in msgs.iter().filter(|m| m.kind != "system") {
                let text = text_of(&m.message);
                let lower = text.to_lowercase();
                let Some(at_byte) = lower.find(&needle) else { continue };
                // Lowercasing can change lengths; positions are counted in characters of the lowercased text.
                let chars: Vec<char> = text.chars().collect();
                let at = lower[..at_byte].chars().count().min(chars.len());
                let start = at.saturating_sub(60);
                let end = (at + needle.chars().count() + 100).min(chars.len());
                let snippet: String = chars[start..end].iter().collect();
                let snippet = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
                let title = [s.custom_title.clone(), Some(s.summary.clone()), s.first_prompt.clone()].into_iter().flatten().find(|t| !t.is_empty()).unwrap_or_else(|| s.session_id.clone());
                hits.push(TranscriptHit { session_id: s.session_id.clone(), cwd: s.cwd.clone(), title, snippet: format!("{}{snippet}", if start > 0 { "…" } else { "" }), last_modified: s.last_modified });
                break;
            }
        }
        hits
    }

    fn subagents(&self, session_id: &str, cwd: Option<&str>, agent_ids: &[String]) -> BTreeMap<String, Vec<HistoryMessage>> {
        let mut out = BTreeMap::new();
        if !is_uuid(session_id) {
            return out;
        }
        let Some(f) = self.find(session_id, cwd) else { return out };
        let root = f.file.with_extension("").join("subagents");
        let mut files: HashMap<String, PathBuf> = HashMap::new();
        let mut stack = vec![root];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    stack.push(e.path());
                } else if let Some(id) = name.strip_prefix("agent-").and_then(|n| n.strip_suffix(".jsonl")) {
                    files.entry(id.to_string()).or_insert(e.path());
                }
            }
        }
        for id in agent_ids.iter().take(40) {
            let Some(text) = files.get(id).and_then(|p| std::fs::read(p).ok()) else { continue };
            let entries = parse_entries(&String::from_utf8_lossy(&text), &["user", "assistant", "attachment"]);
            let Some(last) = entries.iter().rposition(is_msg) else {
                out.insert(id.clone(), Vec::new());
                continue;
            };
            let by_id: HashMap<&str, &Entry> = entries.iter().map(|e| (uuid_of(e), e)).collect();
            let mut chain = Vec::new();
            let mut seen = HashSet::new();
            let mut cur = Some(&entries[last]);
            while let Some(c) = cur {
                if !seen.insert(uuid_of(c)) {
                    break;
                }
                chain.push(c.clone());
                cur = parent_of(c).and_then(|p| by_id.get(p).copied());
            }
            chain.reverse();
            let msgs: Vec<HistoryMessage> = with_queued_prompts(chain, true).iter().filter(|e| is_msg(e)).take(400).map(history).collect();
            out.insert(id.clone(), msgs);
        }
        out
    }
}

fn valid_dir_name(n: &str) -> bool {
    static RESERVED: OnceLock<Regex> = OnceLock::new();
    !n.is_empty()
        && n.len() <= 64
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !RESERVED.get_or_init(|| Regex::new(r"(?i)^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])$").unwrap()).is_match(n)
}

#[cfg(test)]
mod tests;
