//! The command palette (Ctrl+K): a registry of everything the app can do, plus open and stored
//! conversations, files of the current folder and settings, ranked by a fuzzy match and recent use.

use super::keys::{combo_for, ActionId, Keymap, ACTIONS};
use super::store::Store;
use crate::storage;
use mymux_core::fuzzy::fuzzy_score;
use mymux_core::types::StoredSessionInfo;
use mymux_core::{t, tv};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Command,
    Conversation,
    Stored,
    File,
    Setting,
}

impl Section {
    pub fn label(self) -> String {
        match self {
            Self::Command => t("Naredbe"),
            Self::Conversation => t("Otvoreni razgovori"),
            Self::Stored => t("Prijašnji razgovori"),
            Self::File => t("Datoteke"),
            Self::Setting => t("Postavke"),
        }
    }
}

/// Commands without a keyboard shortcut of their own.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    Git,
    Export,
    Broadcast,
    SaveFolderDefaults,
    Theme(&'static str),
    Language(&'static str),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleSound,
    Guide,
    Group(String),
    NewApp,
    /// "Novi voditelj": a lead conversation in a new group.
    NewLead,
    /// "Prijavi grešku": the logs into a zip and a GitHub issue.
    ReportBug,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Action(ActionId),
    Command(Cmd),
    /// An open conversation (local id).
    Session(String),
    Stored { sdk: String, cwd: Option<String> },
    /// Path relative to the focused conversation's folder.
    File(String),
    /// A tab of the settings dialog.
    Setting(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Stable id, remembered for "recent first".
    pub id: String,
    pub label: String,
    pub detail: String,
    /// Other words it is found by (English names of commands, the settings tab id).
    pub keywords: &'static str,
    pub shortcut: Option<String>,
    pub section: Section,
    pub target: Target,
}

fn entry(id: impl Into<String>, label: String, detail: String, section: Section, target: Target) -> Entry {
    Entry { id: id.into(), label, detail, keywords: "", shortcut: None, section, target }
}

fn action_keywords(a: ActionId) -> &'static str {
    match a {
        ActionId::NewGroup => "new group tab",
        ActionId::NextGroup => "next group tab",
        ActionId::PrevGroup => "previous group tab",
        ActionId::CloseGroup => "close group tab",
        ActionId::ToggleSidebar => "toggle sidebar",
        ActionId::NewChat => "new chat conversation",
        ActionId::SplitRight => "split right pane",
        ActionId::SplitDown => "split down pane",
        ActionId::ClosePane => "close pane",
        ActionId::TuckPane => "tuck pane edge hide",
        ActionId::UntuckPane => "untuck restore pane",
        ActionId::ToggleBrowser => "toggle browser panel",
        ActionId::Find => "find search",
        ActionId::Settings => "settings preferences options",
        ActionId::Overview => "overview all conversations",
        ActionId::Inbox => "inbox waiting approvals permissions",
        ActionId::Palette => "command palette",
        ActionId::Usage => "usage cost tokens spending dashboard",
    }
}

/// Every app command: the keyboard actions (with their current shortcut) and the rest.
pub fn command_entries(keys: &Keymap, groups: &[(String, String)]) -> Vec<Entry> {
    let mut out: Vec<Entry> = ACTIONS
        .iter()
        .map(|a| Entry {
            shortcut: Some(combo_for(keys, a.id).to_string()),
            keywords: action_keywords(a.id),
            ..entry(format!("action:{}", a.key), t(a.label), String::new(), Section::Command, Target::Action(a.id))
        })
        .collect();
    let cmd = |id: &str, label: String, keywords: &'static str, c: Cmd| Entry { keywords, ..entry(format!("cmd:{id}"), label, String::new(), Section::Command, Target::Command(c)) };
    out.extend([
        cmd("git", t("Git: izmjene, commit, stash, worktree"), "git diff changes", Cmd::Git),
        cmd("export", t("Izvezi razgovor (Markdown)"), "export save markdown html", Cmd::Export),
        cmd("broadcast", t("Pošalji poruku svim razgovorima u grupi…"), "broadcast send message all group", Cmd::Broadcast),
        Entry {
            detail: t("model, effort, način, razmišljanje i brzi način fokusiranog razgovora"),
            ..cmd("folderDefaults", t("Spremi kao zadano za ovu mapu"), "save folder project defaults", Cmd::SaveFolderDefaults)
        },
        cmd("themeDark", t("Tema: tamna"), "theme dark", Cmd::Theme("dark")),
        cmd("themeLight", t("Tema: svijetla"), "theme light", Cmd::Theme("light")),
        cmd("langHr", "Jezik: hrvatski".into(), "language croatian", Cmd::Language("hr")),
        cmd("langEn", "Language: English".into(), "jezik engleski", Cmd::Language("en")),
        cmd("zoomIn", t("Povećaj prikaz"), "zoom in bigger font size", Cmd::ZoomIn),
        cmd("zoomOut", t("Smanji prikaz"), "zoom out smaller font size", Cmd::ZoomOut),
        cmd("zoomReset", t("Izvorna veličina prikaza"), "zoom reset font size", Cmd::ZoomReset),
        cmd("sound", t("Uključi/isključi zvuk kad Claude završi"), "sound mute", Cmd::ToggleSound),
        cmd("guide", t("Pokaži vodič"), "guide tour help", Cmd::Guide),
        Entry {
            detail: t("ideja → arhitektura → UI maketa → izrada"),
            ..cmd("newApp", t("Nova aplikacija…"), "new app application project idea brief architecture mockup", Cmd::NewApp)
        },
        Entry {
            detail: t("jedan razgovor koji pokreće i prati radnike, s dijagramom tima"),
            ..cmd("newLead", t("Novi voditelj"), "new lead team workers orchestrator diagram", Cmd::NewLead)
        },
        Entry {
            detail: t("logovi u zip i prijava na GitHubu"),
            ..cmd("reportBug", t("Prijavi grešku"), "report bug issue log crash prijava greska", Cmd::ReportBug)
        },
    ]);
    out.extend(groups.iter().enumerate().map(|(i, (id, name))| Entry {
        shortcut: (i < 9).then(|| format!("Ctrl+{}", i + 1)),
        ..cmd(&format!("group:{id}"), tv("Grupa: {name}", &[("name", &t(name))]), "group switch", Cmd::Group(id.clone()))
    }));
    out
}

/// The settings tabs (id, Croatian label).
pub fn setting_entries(tabs: &[(&'static str, &'static str)]) -> Vec<Entry> {
    tabs.iter()
        .map(|(id, label)| Entry { keywords: id, ..entry(format!("setting:{id}"), format!("{}: {}", t("Postavke"), t(label)), String::new(), Section::Setting, Target::Setting(id)) })
        .collect()
}

/// Id of a conversation for "recent": its transcript when it has one, so it survives a restart.
pub fn chat_id(sdk: Option<&str>, local: &str) -> String {
    format!("chat:{}", sdk.unwrap_or(local))
}

pub fn session_entries(st: &Store) -> Vec<Entry> {
    st.order
        .iter()
        .filter_map(|id| st.sessions.get(id))
        .map(|s| {
            let title = if s.meta.title == "Novi razgovor" { t("Novi razgovor") } else { s.meta.title.clone() };
            entry(chat_id(s.meta.sdk_session_id.as_deref(), &s.meta.id), title, s.meta.cwd.clone(), Section::Conversation, Target::Session(s.meta.id.clone()))
        })
        .collect()
}

pub fn stored_entries(list: &[StoredSessionInfo], open: &HashSet<String>) -> Vec<Entry> {
    list.iter()
        .filter(|r| !open.contains(&r.session_id) && r.tag.as_deref() != Some("archived"))
        .map(|r| {
            let label = [r.custom_title.clone(), Some(r.summary.clone()), r.first_prompt.clone()].into_iter().flatten().find(|s| !s.is_empty()).unwrap_or_else(|| r.session_id.clone());
            let label: String = label.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(90).collect();
            entry(chat_id(Some(&r.session_id), ""), label, r.cwd.clone().unwrap_or_default(), Section::Stored, Target::Stored { sdk: r.session_id.clone(), cwd: r.cwd.clone() })
        })
        .collect()
}

pub fn file_entries(files: &[String]) -> Vec<Entry> {
    files.iter().map(|f| entry(format!("file:{f}"), f.clone(), String::new(), Section::File, Target::File(f.clone()))).collect()
}

/// Lowercase without Croatian diacritics, so "ceka" finds "Čeka".
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'č' | 'ć' => 'c',
            'š' => 's',
            'ž' => 'z',
            'đ' => 'd',
            c => c,
        })
        .collect()
}

/// How well a folded query matches a folded label: as a substring (best at a word start), as
/// words in order, or as a compact fuzzy subsequence. Letters scattered over a long title do not count.
fn label_score(label: &str, q: &str) -> f64 {
    let len = label.chars().count() as f64;
    if let Some(i) = label.find(q) {
        let word_start = !label[..i].chars().last().is_some_and(char::is_alphanumeric);
        return 1000.0 + if word_start { 50.0 } else { 0.0 } - label[..i].chars().count() as f64 - len * 0.5;
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    if words.len() > 1 {
        let mut from = 0;
        let in_order = words.iter().all(|w| match label[from..].find(w) {
            Some(i) => {
                from += i + w.len();
                true
            }
            None => false,
        });
        if in_order {
            return 700.0 - len * 0.5;
        }
    }
    let qc: Vec<char> = q.chars().filter(|c| !c.is_whitespace()).collect();
    let lc: Vec<char> = label.chars().collect();
    let (mut at, mut first) = (0, None);
    for ch in &qc {
        let Some(p) = lc[at..].iter().position(|c| c == ch) else { return -1.0 };
        first.get_or_insert(at + p);
        at += p + 1;
    }
    let span = at - first.unwrap_or(0);
    if span > qc.len() * 3 {
        return -1.0;
    }
    300.0 + fuzzy_score(label, q) - span as f64
}

/// Best entries first. Without a query: recently used ones, then the rest in order (files only when recent).
/// With one: how well the label or keywords match (files by mymux_core's path-aware fuzzy score, the
/// detail counting less), lifted for recent use.
pub fn rank(entries: Vec<Entry>, query: &str, recent: &[String], limit: usize) -> Vec<Entry> {
    let recency = |id: &str| recent.iter().position(|r| r == id);
    let q = fold(query.trim());
    let mut seen = HashSet::new();
    let mut scored: Vec<(f64, usize, Entry)> = entries
        .into_iter()
        .enumerate()
        .filter(|(_, e)| seen.insert(e.id.clone()))
        .filter_map(|(i, e)| {
            if q.is_empty() {
                return match recency(&e.id) {
                    Some(r) => Some((1e6 - r as f64, i, e)),
                    None if e.section == Section::File => None,
                    None => Some((0.0, i, e)),
                };
            }
            let main = if e.section == Section::File {
                fuzzy_score(&e.label.to_lowercase(), &q)
            } else {
                let kw = if e.keywords.is_empty() { -1.0 } else { label_score(e.keywords, &q) - 30.0 };
                label_score(&fold(&e.label), &q).max(kw)
            };
            let score = if main >= 0.0 {
                main
            } else if !e.detail.is_empty() && label_score(&fold(&e.detail), &q) >= 0.0 {
                label_score(&fold(&e.detail), &q) * 0.5
            } else {
                return None;
            };
            let bonus = recency(&e.id).map_or(0.0, |r| 60.0 - r as f64 * 2.0);
            Some((score + bonus, i, e))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(limit).map(|(_, _, e)| e).collect()
}


const RECENT_KEY: &str = "mymux.paletteRecent";

pub fn read_recent() -> Vec<String> {
    storage::get_json(RECENT_KEY).unwrap_or_default()
}

/// Puts an entry at the front of the recent list.
pub fn remember(id: &str) {
    let mut list: Vec<String> = read_recent().into_iter().filter(|r| r != id).collect();
    list.insert(0, id.to_string());
    list.truncate(30);
    storage::set_json(RECENT_KEY, &list);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::keys::default_keys;

    fn labels(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.label.as_str()).collect()
    }

    fn sample() -> Vec<Entry> {
        let mut v = command_entries(&default_keys(), &[("g1".into(), "Grupa 1".into())]);
        v.extend(file_entries(&["src/main.rs".into(), "src/split.rs".into()]));
        v.push(entry("chat:x", "Popravi split panela".into(), "C:/p".into(), Section::Conversation, Target::Session("x".into())));
        v.push(entry("chat:y", "Saznaj sto je napravljeno na projektu Solvis, iz istih".into(), String::new(), Section::Stored, Target::Session("y".into())));
        v
    }

    #[test]
    fn lists_every_action_with_its_shortcut() {
        let v = command_entries(&default_keys(), &[]);
        let split = v.iter().find(|e| e.target == Target::Action(ActionId::SplitRight)).unwrap();
        assert_eq!(split.shortcut.as_deref(), Some("Ctrl+\\"));
        assert!(ACTIONS.iter().all(|a| v.iter().any(|e| e.target == Target::Action(a.id))));
    }

    #[test]
    fn empty_query_puts_recent_first_and_hides_files_that_are_not_recent() {
        let r = rank(sample(), "", &["file:src/split.rs".into(), "cmd:git".into()], 100);
        assert_eq!(r[0].id, "file:src/split.rs");
        assert_eq!(r[1].id, "cmd:git");
        assert!(!r.iter().any(|e| e.id == "file:src/main.rs"));
    }

    #[test]
    fn fuzzy_matches_labels_folds_diacritics_and_lifts_recent_ones() {
        let r = rank(sample(), "split", &[], 100);
        assert!(labels(&r).contains(&"src/split.rs"));
        assert!(labels(&r).contains(&"Popravi split panela"));
        // English keywords find the Croatian commands; letters scattered over a long title do not match.
        assert!(r.iter().any(|e| e.target == Target::Action(ActionId::SplitRight)));
        assert!(!r.iter().any(|e| e.id == "chat:y"));
        assert_eq!(rank(sample(), "spremi zadano", &[], 1)[0].id, "cmd:folderDefaults");
        // "Podijeli panel desno" matches "pdjl" as a subsequence.
        assert!(labels(&rank(sample(), "pdjl", &[], 100)).contains(&"Podijeli panel desno"));
        assert_eq!(rank(sample(), "ceka tebe", &[], 1)[0].target, Target::Action(ActionId::Inbox));
        let plain = rank(sample(), "split", &[], 100);
        let lifted = rank(sample(), "split", &["chat:x".into()], 100);
        assert!(lifted.iter().position(|e| e.id == "chat:x").unwrap() <= plain.iter().position(|e| e.id == "chat:x").unwrap());
        assert_eq!(lifted[0].id, "chat:x");
        assert!(rank(sample(), "zzqx", &[], 100).is_empty());
    }

    #[test]
    fn an_open_conversation_shadows_its_stored_transcript() {
        let stored = StoredSessionInfo { session_id: "s1".into(), summary: "Stari razgovor".into(), ..Default::default() };
        assert!(stored_entries(std::slice::from_ref(&stored), &HashSet::from(["s1".to_string()])).is_empty());
        let e = stored_entries(&[stored], &HashSet::new());
        assert_eq!((e[0].id.as_str(), e[0].label.as_str()), ("chat:s1", "Stari razgovor"));
    }
}
