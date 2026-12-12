//! Obsidian Kanban boards (`todo_<project>_go_brrr.md`): parsing, moving cards and writing the file
//! back byte for byte as the Kanban plugin wrote it (front matter, blank lines, the settings block).
//! The `braindump` column is the user's private one: it is kept intact on disk but never handed out.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Columns the UI never reads or shows.
fn is_private(title: &str) -> bool {
    title.trim().eq_ignore_ascii_case("braindump")
}

/// The plugin's archive, below a `***` rule.
fn is_archive(title: &str) -> bool {
    title.trim().eq_ignore_ascii_case("archive")
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    /// A `- [ ]` line and the indented lines that continue it.
    Card(Vec<String>),
    /// Anything else between the heading and the next one (blank lines, `**Complete**`).
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Lane {
    heading: String,
    title: String,
    items: Vec<Item>,
}

/// A parsed board. `to_text` gives back exactly the text it was parsed from, plus whatever was moved.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    eol: &'static str,
    /// Front matter and anything before the first column.
    head: Vec<String>,
    lanes: Vec<Lane>,
    /// The `%% kanban:settings` block and what follows it.
    tail: Vec<String>,
}

/// A card as shown: its lines verbatim and the text without the checkbox.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardView {
    pub raw: String,
    pub text: String,
    pub checked: bool,
}

/// A column as shown (never `braindump`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LaneView {
    pub title: String,
    pub cards: Vec<CardView>,
}

fn is_card(line: &str) -> bool {
    line.starts_with("- [") && line.as_bytes().get(4) == Some(&b']')
}

fn is_continuation(line: &str) -> bool {
    !line.trim().is_empty() && (line.starts_with(' ') || line.starts_with('\t'))
}

impl Board {
    pub fn parse(text: &str) -> Board {
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let lines: Vec<String> = text.split(eol).map(str::to_string).collect();
        let mut b = Board { eol, head: vec![], lanes: vec![], tail: vec![] };
        let mut in_tail = false;
        for line in lines {
            if in_tail {
                b.tail.push(line);
            } else if line.starts_with("%% kanban:settings") {
                in_tail = true;
                b.tail.push(line);
            } else if let Some(title) = line.strip_prefix("## ") {
                b.lanes.push(Lane { title: title.trim().to_string(), heading: line, items: vec![] });
            } else if let Some(lane) = b.lanes.last_mut() {
                match lane.items.last_mut() {
                    Some(Item::Card(card)) if is_continuation(&line) => card.push(line),
                    _ if is_card(&line) => lane.items.push(Item::Card(vec![line])),
                    _ => lane.items.push(Item::Other(line)),
                }
            } else {
                b.head.push(line);
            }
        }
        b
    }

    pub fn to_text(&self) -> String {
        let mut out: Vec<&str> = self.head.iter().map(String::as_str).collect();
        for lane in &self.lanes {
            out.push(&lane.heading);
            for item in &lane.items {
                match item {
                    Item::Card(lines) => out.extend(lines.iter().map(String::as_str)),
                    Item::Other(l) => out.push(l),
                }
            }
        }
        out.extend(self.tail.iter().map(String::as_str));
        out.join(self.eol)
    }

    /// Whether this looks like a Kanban plugin board at all.
    pub fn is_kanban(&self) -> bool {
        self.head.iter().any(|l| l.trim() == "kanban-plugin: board") || self.tail.iter().any(|l| l.contains("\"kanban-plugin\""))
    }

    /// The columns the user may see: everything except `braindump` and the archive.
    pub fn lanes(&self) -> Vec<LaneView> {
        self.lanes
            .iter()
            .filter(|l| !is_private(&l.title) && !is_archive(&l.title))
            .map(|l| LaneView {
                title: l.title.clone(),
                cards: l
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        Item::Card(lines) => Some(card_view(lines, self.eol)),
                        Item::Other(_) => None,
                    })
                    .collect(),
            })
            .collect()
    }

    fn lane_index(&self, title: &str) -> Option<usize> {
        self.lanes.iter().position(|l| l.title.eq_ignore_ascii_case(title.trim()))
    }

    /// Moves the card whose verbatim text is `raw` from column `from` to the end of column `to`.
    /// Fails when either column is private or missing, or the card is no longer there.
    pub fn move_card(&mut self, from: &str, raw: &str, to: &str) -> Result<()> {
        if is_private(from) || is_private(to) {
            bail!("private column");
        }
        let (fi, ti) = (self.lane_index(from).ok_or_else(|| anyhow!("no column {from}"))?, self.lane_index(to).ok_or_else(|| anyhow!("no column {to}"))?);
        let eol = self.eol;
        let pos = self.lanes[fi]
            .items
            .iter()
            .position(|i| matches!(i, Item::Card(lines) if lines.join(eol) == raw))
            .ok_or_else(|| anyhow!("card not found"))?;
        if fi == ti {
            return Ok(());
        }
        let card = self.lanes[fi].items.remove(pos);
        let target = &mut self.lanes[ti].items;
        // After the last card; in an empty column right after the blank line under the heading.
        let at = match target.iter().rposition(|i| matches!(i, Item::Card(_))) {
            Some(last) => last + 1,
            None => match target.iter().position(|i| matches!(i, Item::Other(l) if !l.trim().is_empty())) {
                // A `**Complete**` marker stays above the cards.
                Some(marker) => marker + 1,
                None => usize::from(!target.is_empty()),
            },
        };
        target.insert(at, card);
        Ok(())
    }
}

fn card_view(lines: &[String], eol: &str) -> CardView {
    let first = lines[0].trim_start();
    let checked = first.as_bytes().get(3).is_some_and(|c| *c != b' ');
    let mut text = first.get(5..).unwrap_or("").trim().to_string();
    for l in &lines[1..] {
        text.push('\n');
        text.push_str(l.trim());
    }
    CardView { raw: lines.join(eol), text, checked }
}

/// The text of a card as a prompt, without an agent's `wip:` stamp.
pub fn card_prompt_text(text: &str) -> String {
    let re = regex::Regex::new(r"`wip:[^`]*`").unwrap();
    re.replace_all(text, "").trim().to_string()
}

/// Board file name for a project: `todo_<project>_go_brrr.md`.
pub fn is_board_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("todo_") && n.ends_with("_go_brrr.md")
}

fn project_of_board(name: &str) -> String {
    let n = name.to_lowercase();
    n.trim_start_matches("todo_").trim_end_matches("_go_brrr.md").to_string()
}

/// A folder name the way board names spell it: lower case, spaces, dashes and dots as `_`.
fn board_key(folder: &str) -> String {
    folder.to_lowercase().chars().map(|c| if c.is_whitespace() || c == '-' || c == '.' { '_' } else { c }).collect()
}

/// The board that fits a working folder best: same project name, else one name starting with the
/// other ("solvis" and "solvis_er"). None when nothing fits.
pub fn match_board(cwd: &str, boards: &[PathBuf]) -> Option<PathBuf> {
    let folder = Path::new(cwd.trim_end_matches(['\\', '/'])).file_name()?.to_string_lossy().into_owned();
    let key = board_key(&folder);
    let name_of = |p: &PathBuf| project_of_board(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    if let Some(p) = boards.iter().find(|p| name_of(p) == key) {
        return Some(p.clone());
    }
    boards
        .iter()
        .filter(|p| {
            let n = name_of(p);
            n.len() >= 3 && key.len() >= 3 && (n.starts_with(&format!("{key}_")) || key.starts_with(&format!("{n}_")))
        })
        .min_by_key(|p| name_of(p).len().abs_diff(key.len()))
        .cloned()
}

/// Every board in a vault (folders starting with `.` and the trash are skipped).
pub fn find_boards(vault: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(vault.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < 8 && !name.starts_with('.') && name != "node_modules" {
                    stack.push((e.path(), depth + 1));
                }
            } else if is_board_name(&name) {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// Vault folders Obsidian knows (`%APPDATA%/obsidian/obsidian.json`), the open one first.
pub fn obsidian_vaults() -> Vec<PathBuf> {
    let Some(cfg) = dirs::config_dir() else { return vec![] };
    let Ok(text) = std::fs::read_to_string(cfg.join("obsidian").join("obsidian.json")) else { return vec![] };
    vaults_from_config(&text)
}

fn vaults_from_config(text: &str) -> Vec<PathBuf> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    let Some(map) = v["vaults"].as_object() else { return vec![] };
    let mut list: Vec<(bool, i64, PathBuf)> = map
        .values()
        .filter_map(|x| Some((x["open"].as_bool().unwrap_or(false), x["ts"].as_i64().unwrap_or(0), PathBuf::from(x["path"].as_str()?))))
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    list.into_iter().map(|(_, _, p)| p).collect()
}

/// Reads a board with its modification time (ms).
pub fn read_board(path: &Path) -> Result<(Board, i64)> {
    let text = std::fs::read_to_string(path)?;
    let mtime = mtime_ms(path);
    let board = Board::parse(&text);
    if !board.is_kanban() {
        bail!("not a Kanban board");
    }
    Ok((board, mtime))
}

pub fn mtime_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Moves a card on the board on disk: re-reads it first (agents edit it too), writes atomically.
pub fn move_card_on_disk(path: &Path, from: &str, raw: &str, to: &str) -> Result<()> {
    let (mut board, _) = read_board(path)?;
    board.move_card(from, raw, to)?;
    let tmp = path.with_extension("md.mymux-tmp");
    std::fs::write(&tmp, board.to_text())?;
    std::fs::rename(&tmp, path).or_else(|_| {
        // Some sync tools hold the file; fall back to writing in place.
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, board.to_text())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: &str = "---\n\nkanban-plugin: board\n\n---\n\n## braindump\n\n- [ ] SECRET thought one\n- [ ] SECRET [[private note]]\n\n\n## todo\n\n- [ ] [[dokumenti]]\n- [ ] popravi login\n\twith a second line\n- [ ] treci task\n\n\n## in progress\n\n\n\n## stuck\n\n\n\n## review\n\n- [ ] [[gotovo]] ![[Pasted image 1.png]]\n\n\n## done\n\n**Complete**\n- [x] stari task\n\n\n%% kanban:settings\n```\n{\"kanban-plugin\":\"board\",\"list-collapse\":[false,false,false,false,false,false]}\n```\n%%";

    #[test]
    fn round_trips_byte_for_byte() {
        for text in [BOARD.to_string(), format!("{BOARD}\n"), BOARD.replace('\n', "\r\n"), format!("{}\r\n", BOARD.replace('\n', "\r\n"))] {
            let b = Board::parse(&text);
            assert!(b.is_kanban());
            assert_eq!(b.to_text(), text);
        }
    }

    #[test]
    fn never_shows_the_braindump() {
        let lanes = Board::parse(BOARD).lanes();
        let titles: Vec<&str> = lanes.iter().map(|l| l.title.as_str()).collect();
        assert_eq!(titles, ["todo", "in progress", "stuck", "review", "done"]);
        assert!(!format!("{lanes:?}").contains("SECRET"));
        assert_eq!(lanes[0].cards[1].text, "popravi login\nwith a second line");
        assert_eq!(lanes[0].cards[1].raw, "- [ ] popravi login\n\twith a second line");
        assert!(lanes[4].cards[0].checked);
        let mut b = Board::parse(BOARD);
        assert!(b.move_card("braindump", "- [ ] SECRET thought one", "todo").is_err());
        assert!(b.move_card("todo", "- [ ] treci task", "braindump").is_err());
        assert_eq!(b.to_text(), BOARD);
    }

    #[test]
    fn moves_cards_in_the_plugins_layout() {
        let mut b = Board::parse(BOARD);
        b.move_card("todo", "- [ ] popravi login\n\twith a second line", "in progress").unwrap();
        let expected = BOARD
            .replace("- [ ] popravi login\n\twith a second line\n", "")
            .replace("## in progress\n\n\n\n", "## in progress\n\n- [ ] popravi login\n\twith a second line\n\n\n");
        assert_eq!(b.to_text(), expected);
        // Back again: the lane is empty in the plugin's own shape.
        b.move_card("In Progress", "- [ ] popravi login\n\twith a second line", "todo").unwrap();
        assert!(b.to_text().contains("## in progress\n\n\n\n## stuck"));
        assert!(b.to_text().contains("- [ ] treci task\n- [ ] popravi login\n\twith a second line\n\n\n## in progress"));
        // Into done, under the Complete marker; the settings block is untouched.
        b.move_card("todo", "- [ ] [[dokumenti]]", "done").unwrap();
        assert!(b.to_text().contains("**Complete**\n- [x] stari task\n- [ ] [[dokumenti]]\n\n\n%% kanban:settings"));
        assert!(b.to_text().ends_with(&BOARD[BOARD.find("%% kanban:settings").unwrap()..]));
        assert!(b.move_card("todo", "- [ ] nema ga", "done").is_err());
        assert!(b.move_card("todo", "- [ ] treci task", "nepostoji").is_err());
    }

    #[test]
    fn keeps_crlf_when_moving() {
        let text = BOARD.replace('\n', "\r\n");
        let mut b = Board::parse(&text);
        b.move_card("todo", "- [ ] treci task", "review").unwrap();
        let out = b.to_text();
        assert!(!out.replace("\r\n", "").contains('\n'));
        assert!(out.contains("- [ ] [[gotovo]] ![[Pasted image 1.png]]\r\n- [ ] treci task\r\n"));
    }

    #[test]
    fn empty_lane_with_no_blank_lines() {
        let text = "---\nkanban-plugin: board\n---\n## todo\n- [ ] a\n## done\n%% kanban:settings\n%%";
        let mut b = Board::parse(text);
        b.move_card("todo", "- [ ] a", "done").unwrap();
        assert_eq!(b.to_text(), "---\nkanban-plugin: board\n---\n## todo\n## done\n- [ ] a\n%% kanban:settings\n%%");
    }

    #[test]
    fn matches_boards_by_folder_name() {
        let boards: Vec<PathBuf> = ["V/10 Solvis ER/todo_solvis_er_go_brrr.md", "V/20/QR App/todo_qr_app_go_brrr.md", "V/x/todo_print_on_deamand_go_brrr.md"].iter().map(PathBuf::from).collect();
        assert_eq!(match_board("C:\\code\\QR App", &boards), Some(boards[1].clone()));
        assert_eq!(match_board("C:/code/qr-app/", &boards), Some(boards[1].clone()));
        assert_eq!(match_board("F:\\work\\solvis", &boards), Some(boards[0].clone()));
        assert_eq!(match_board("F:\\work\\print on deamand", &boards), Some(boards[2].clone()));
        assert_eq!(match_board("F:\\work\\mymux", &boards), None);
        assert!(is_board_name("todo_qr_app_go_brrr.md") && !is_board_name("solvis todo.md"));
    }

    #[test]
    fn reads_obsidian_vaults_open_first() {
        let cfg = r#"{"vaults":{"a":{"path":"C:\\old","ts":5},"b":{"path":"C:\\vault","ts":1,"open":true}}}"#;
        assert_eq!(vaults_from_config(cfg), [PathBuf::from("C:\\vault"), PathBuf::from("C:\\old")]);
        assert!(vaults_from_config("nope").is_empty());
    }

    #[test]
    fn finds_and_moves_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("20 Other Projects").join("QR App");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(dir.path().join(".obsidian")).unwrap();
        std::fs::write(dir.path().join(".obsidian").join("todo_x_go_brrr.md"), BOARD).unwrap();
        let path = proj.join("todo_qr_app_go_brrr.md");
        std::fs::write(&path, BOARD).unwrap();
        assert_eq!(find_boards(dir.path()), std::slice::from_ref(&path));
        move_card_on_disk(&path, "todo", "- [ ] treci task", "in progress").unwrap();
        let (b, _) = read_board(&path).unwrap();
        assert_eq!(b.lanes()[1].cards[0].text, "treci task");
        assert!(std::fs::read_to_string(&path).unwrap().contains("SECRET thought one"));
        assert_eq!(card_prompt_text("[[dokumenti]] `wip: session_01X`"), "[[dokumenti]]");
    }

    /// `cargo test -p mymux-store real_boards -- --ignored --nocapture`: every board of the local
    /// vaults parses and writes back unchanged, in memory only (prints counts, never content).
    #[test]
    #[ignore]
    fn real_boards() {
        let boards: Vec<PathBuf> = obsidian_vaults().iter().flat_map(|v| find_boards(v)).collect();
        for p in &boards {
            let text = std::fs::read_to_string(p).unwrap();
            let b = Board::parse(&text);
            assert!(b.is_kanban() && b.to_text() == text, "{}", p.display());
            // A move and its way back give the same lanes again.
            let lanes = b.lanes();
            if let (Some(from), Some(to)) = (lanes.iter().find(|l| !l.cards.is_empty()), lanes.iter().find(|l| l.title.eq_ignore_ascii_case("stuck"))) {
                let mut m = b.clone();
                let raw = from.cards[0].raw.clone();
                m.move_card(&from.title, &raw, &to.title).unwrap();
                assert!(m.lanes().iter().find(|l| l.title == to.title).unwrap().cards.iter().any(|c| c.raw == raw));
            }
        }
        println!("{} boards round-trip", boards.len());
    }
}
