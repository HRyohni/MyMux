//! Operations that span the store, the agent and the disk: opening, restoring, forking and closing
//! sessions, and the helpers that turn selections and page elements into message text.

use crate::runtime::{agent, blocking, browser, err_text, SETTINGS, STORE};
use crate::state::layout::{parse_workspace, restore_groups, Dir, SavedWorkspace};
use crate::state::reducer::{unloaded_agents, InfoLevel};
use crate::state::store::{forget_recent, Place, WORKSPACE_KEY};
use crate::storage;
use anyhow::{anyhow, Result};
use dioxus::prelude::*;
use mymux_core::types::*;
use mymux_core::{t, tv};
use regex::Regex;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

/// What a new conversation in `cwd` starts with: the folder's defaults over the global settings
/// (model, effort, tool approval, thinking, fast mode, app MCP servers).
pub fn session_defaults(cwd: &str) -> CreateSessionOptions {
    crate::state::folder_defaults::options_for(&SETTINGS.read(), cwd)
}

/// Remembers what a conversation uses now as the defaults of its folder.
pub fn save_folder_defaults(session_id: &str) {
    let Some(m) = STORE.read().sessions.get(session_id).map(|s| s.meta.clone()) else { return };
    crate::state::folder_defaults::save_for(&mut SETTINGS.write(), &m.cwd, m.model.as_deref(), m.effort, &m.permission_mode, !m.thinking_off, m.fast_mode);
    info(session_id, tv("Spremljeno kao zadano za mapu {path}", &[("path", &m.cwd)]), InfoLevel::Info);
}

/// Saves a conversation as Markdown or HTML where the user picks.
pub fn export_session(session_id: &str) {
    let Some((meta, items)) = STORE.read().sessions.get(session_id).map(|s| (s.meta.clone(), s.items.clone())) else { return };
    let bad = Regex::new(r#"[\\/:*?"<>|]+"#).unwrap();
    let base: String = bad.replace_all(&meta.title, " ").trim().chars().take(60).collect();
    let name = format!("{}.md", if base.is_empty() { t("razgovor") } else { base });
    let md = crate::state::export::to_markdown(&items, &meta.title, &meta.cwd, meta.model.as_deref());
    let sid = session_id.to_string();
    spawn(async move {
        let Some(path) = crate::platform::save_export_path(&name).await else { return };
        let p = path.clone();
        match blocking(move || mymux_store::export::write_export(&p, &md)).await {
            Ok(()) => info(&sid, tv("Razgovor je spremljen u {path}", &[("path", &path)]), InfoLevel::Info),
            Err(e) => info(&sid, format!("{}: {}", t("Izvoz nije uspio"), err_text(&e)), InfoLevel::Error),
        }
    });
}

/// Sends one message to each conversation through the normal send path (queued while one is busy).
/// Returns how many it reached.
pub fn broadcast(session_ids: &[String], text: &str) -> usize {
    let text = text.trim();
    if text.is_empty() {
        return 0;
    }
    let mut sent = 0;
    for id in session_ids {
        match agent().send(id, text, vec![], false) {
            Ok(()) => sent += 1,
            Err(e) => info(id, tv("Poruka nije poslana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error),
        }
    }
    sent
}

fn info(session_id: &str, text: impl Into<String>, level: InfoLevel) {
    STORE.write().add_info(session_id, text, level);
}

/// Creates a session and shows it in the given place, loading the transcript and its title when resuming.
pub async fn open_session(place: Place, mut opts: CreateSessionOptions, browser_open: bool) -> Result<SessionMeta> {
    let mut title = opts.title.clone();
    let mut missing = false;
    if let Some(resume) = opts.resume.clone() {
        let cwd = opts.cwd.clone();
        let info = blocking(move || {
            mymux_store::transcripts::session_info(&resume, Some(&cwd)).or_else(|| mymux_store::transcripts::session_info(&resume, None))
        })
        .await;
        match info {
            // Resuming a transcript that is gone (deleted, or never written because nothing was sent) kills the CLI.
            None => {
                missing = true;
                opts.resume = None;
            }
            Some(info) if title.is_none() => {
                let raw = info.custom_title.filter(|s| !s.is_empty()).unwrap_or(info.summary);
                let flat: String = raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
                title = Some(flat).filter(|s| !s.is_empty());
            }
            Some(_) => {}
        }
    }
    if opts.mcp_servers.is_none() {
        opts.mcp_servers = Some(SETTINGS.read().mcp_servers.clone());
    }
    opts.title = title;
    let resume = opts.resume.clone();
    let cwd = opts.cwd.clone();
    let meta = agent().create_session(opts)?;
    STORE.write().add_session(meta.clone(), place, browser_open);
    if missing {
        info(&meta.id, t("Prijašnji razgovor nije pronađen, pa je započet novi."), InfoLevel::Info);
    }
    if let Some(sdk) = resume {
        let (sdk2, cwd2) = (sdk.clone(), cwd.clone());
        match blocking(move || mymux_store::transcripts::session_messages(&sdk2, Some(&cwd2))).await {
            Ok(history) => {
                STORE.write().load_history(&meta.id, &history);
                load_subagents(&meta.id, &sdk, &cwd).await;
            }
            Err(e) => info(&meta.id, tv("Povijest nije učitana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error),
        }
    }
    Ok(meta)
}

/// Fills in the nested transcripts of the subagents a resumed conversation had started.
async fn load_subagents(session_id: &str, sdk_session_id: &str, cwd: &str) {
    let calls = STORE.read().sessions.get(session_id).map(|s| unloaded_agents(&s.items)).unwrap_or_default();
    if calls.is_empty() {
        return;
    }
    let ids: Vec<String> = calls.iter().map(|(_, a)| a.clone()).collect();
    let (sdk, cwd) = (sdk_session_id.to_string(), cwd.to_string());
    let history = blocking(move || mymux_store::transcripts::subagent_history(&sdk, Some(&cwd), &ids)).await;
    for (tool_id, agent_id) in calls {
        if let Some(msgs) = history.get(&agent_id).filter(|m| !m.is_empty()) {
            STORE.write().load_subagent(session_id, &tool_id, msgs);
        }
    }
}

/// Opens the conversations of a saved workspace and lays them out as they were.
async fn apply_workspace(saved: SavedWorkspace) {
    let mut id_of = HashMap::new();
    // Team trees go back first, so their conversations rejoin them as they reopen.
    let teams: std::collections::BTreeSet<String> = saved.sessions.iter().filter_map(|s| s.team.as_ref().map(|r| r.team.clone())).collect();
    for id in teams {
        if let Some(team) = load_team(&id) {
            agent().restore_team(team);
        }
    }
    let opened = futures_util::future::join_all(saved.sessions.iter().map(|s| {
        let opts = CreateSessionOptions {
            cwd: s.cwd.clone(),
            resume: s.sdk_session_id.clone(),
            permission_mode: Some(s.permission_mode.clone()),
            model: s.model.clone(),
            effort: s.effort,
            lazy: true,
            title: s.sdk_session_id.as_ref().map(|_| s.title.clone()).or_else(|| s.team.as_ref().map(|_| s.title.clone())),
            team: s.team.clone(),
            ..Default::default()
        };
        let key = s.key.clone();
        let title = s.title.clone();
        let browser_open = s.browser_open;
        async move {
            match open_session(Place::Sidebar, opts, browser_open).await {
                Ok(meta) => Some((key, meta.id)),
                Err(e) => {
                    tracing::warn!("[mymux] sesija nije vraćena {title}: {e:#}");
                    None
                }
            }
        }
    }))
    .await;
    for (key, id) in opened.into_iter().flatten() {
        id_of.insert(key, id);
    }
    let r = restore_groups(&saved, &id_of);
    STORE.write().hydrate(r.groups, r.active_group, r.order, r.homes);
}

fn team_key(id: &str) -> String {
    format!("mymux.team.{id}")
}

/// A team's tree as last saved (keyed by the team id, which is stable across restarts).
pub fn load_team(id: &str) -> Option<mymux_core::team::Team> {
    storage::get_json(&team_key(id))
}

pub fn save_team(team: &mymux_core::team::Team) {
    storage::set_json(&team_key(&team.id), team);
}

/// "Novi voditelj": a lead conversation (started by its first prompt) in a new group named after it,
/// with the team diagram open beside it. Without `cwd` it works in the focused conversation's folder.
pub async fn open_lead(cwd: Option<String>) -> Result<SessionMeta> {
    let cwd = cwd
    .or_else(|| {
        let st = STORE.read();
        st.focused_session().and_then(|s| st.sessions.get(&s).map(|s| s.meta.cwd.clone()))
    })
    .or_else(|| storage::get("mymux.cwd").filter(|c| !c.is_empty()))
    .or_else(|| dirs::home_dir().map(|h| h.to_string_lossy().into_owned()))
    .unwrap_or_default();
    let n = STORE.read().groups.iter().filter(|g| g.name.starts_with(&t("Voditelj"))).count();
    let name = if n == 0 { t("Voditelj") } else { format!("{} {}", t("Voditelj"), n + 1) };
    {
        let mut st = STORE.write();
        st.add_group();
        let gid = st.active_group.clone();
        st.rename_group(&gid, &name);
    }
    let team = uuid::Uuid::new_v4().to_string();
    let opts = CreateSessionOptions { lazy: true, title: Some(name), team: Some(mymux_core::team::TeamRole::lead(&team)), ..session_defaults(&cwd) };
    let meta = open_session(Place::Focused, opts, true).await?;
    crate::ui::side_panel::show_side(&meta.id, crate::ui::side_panel::SideTab::Team);
    Ok(meta)
}

/// Shows a worker's conversation next to its lead: in another pane of the group, else in a new
/// split under the lead. A stopped worker is reopened from its transcript.
pub async fn show_worker(team_id: &str, worker: &str) -> Result<()> {
    let Some(team) = STORE.read().teams.get(team_id).cloned() else { return Ok(()) };
    let Some(w) = team.worker(worker).cloned() else { return Ok(()) };
    let open = STORE.read().sessions.contains_key(&w.session_id);
    let on_screen = STORE.read().groups.iter().any(|g| crate::state::layout::pane_of_session(&g.layout, &w.session_id).is_some());
    if open && on_screen {
        STORE.write().show_session(&w.session_id);
        return Ok(());
    }
    STORE.write().show_session(&team.lead_session);
    let pane = {
        let st = STORE.read();
        let g = st.active();
        crate::state::layout::leaves(&g.layout).into_iter().find(|l| l.session_id.as_deref() != Some(team.lead_session.as_str())).map(|l| l.id)
    };
    let pane = match pane {
        Some(p) => p,
        None => {
            let lead_pane = STORE.read().focused_pane();
            STORE.write().split_pane(&lead_pane, Dir::Vertical)
        }
    };
    if open {
        STORE.write().set_pane_session(&pane, Some(&w.session_id));
        return Ok(());
    }
    let opts = CreateSessionOptions {
        cwd: w.cwd.clone(),
        resume: w.sdk_session_id.clone(),
        permission_mode: Some(w.permission_mode.clone()),
        model: w.model.clone(),
        lazy: true,
        title: Some(w.name.clone()),
        team: Some(mymux_core::team::TeamRole { team: team_id.into(), worker: Some(worker.into()) }),
        ..Default::default()
    };
    open_session(Place::Pane(pane), opts, false).await.map(drop)
}

const LAYOUTS_KEY: &str = "mymux.layouts";

/// Named workspaces the user saved (groups, splits and their conversations).
pub fn read_layouts() -> BTreeMap<String, SavedWorkspace> {
    let all: BTreeMap<String, serde_json::Value> = storage::get_json(LAYOUTS_KEY).unwrap_or_default();
    all.into_iter().filter_map(|(name, w)| parse_workspace(Some(&w.to_string())).map(|p| (name, p))).collect()
}

fn write_layouts(all: &BTreeMap<String, SavedWorkspace>) {
    storage::set_json(LAYOUTS_KEY, all);
}

pub fn save_layout(name: &str) {
    let mut all = read_layouts();
    all.insert(name.to_string(), STORE.read().workspace());
    write_layouts(&all);
}

pub fn delete_layout(name: &str) {
    let mut all = read_layouts();
    all.remove(name);
    write_layouts(&all);
}

/// Replaces what is open with a saved layout. The conversations being closed stay resumable.
pub async fn load_layout(name: &str) {
    let Some(saved) = read_layouts().remove(name) else { return };
    let ids: Vec<String> = STORE.read().sessions.keys().cloned().collect();
    for id in ids {
        close_session(&id);
    }
    apply_workspace(saved).await;
}

/// Reopens the groups, splits and conversations that were open when the app last closed.
pub async fn restore_workspace() {
    let saved = parse_workspace(storage::get(WORKSPACE_KEY).as_deref());
    // Sessions created before the UI was up (dev hooks) own the initial pane; leave the layout alone then.
    if let Some(saved) = saved {
        if STORE.read().sessions.is_empty() {
            apply_workspace(saved).await;
        }
    }
}

/// Ends a session's process and removes it from the UI. The transcript stays on disk.
pub fn close_session(session_id: &str) {
    if let Some(a) = crate::runtime::agent_opt() {
        a.close_session(session_id);
    }
    browser().close_session(session_id);
    crate::ui::code_editor::forget_session(session_id);
    crate::ui::terminal_panel::close_session_terms(session_id);
    STORE.write().remove_session(session_id);
}

/// Continues the conversation from just before one of its prompts, in a copy of the transcript.
/// The original stays untouched and resumable. `in_place` swaps the copy into the same pane,
/// otherwise it opens in a new split. Returns the new session.
pub async fn branch_before(session_id: &str, pane_id: &str, uuid: Option<String>, text: &str, in_place: bool) -> Result<SessionMeta> {
    let meta = STORE.read().sessions.get(session_id).map(|s| s.meta.clone()).ok_or_else(|| anyhow!(t("Sesija više nije otvorena")))?;
    let sdk = agent()
        .fork(session_id, ForkOptions { before_uuid: uuid, before_text: Some(text.to_string()), title: Some(meta.title.clone()) })
        .await?;
    let opts = CreateSessionOptions {
        cwd: meta.cwd.clone(),
        title: sdk.as_ref().map(|_| meta.title.clone()),
        resume: sdk,
        permission_mode: Some(meta.permission_mode.clone()),
        model: meta.model.clone(),
        effort: meta.effort,
        ..Default::default()
    };
    if in_place {
        close_session(session_id);
        return open_session(Place::Pane(pane_id.to_string()), opts, false).await;
    }
    let pane = STORE.write().split_pane(pane_id, Dir::Horizontal);
    open_session(Place::Pane(pane), opts, false).await
}

/// Copies the whole conversation into a new session shown in a split next to the original.
pub async fn fork_to_split(session_id: &str, pane_id: &str) -> Result<()> {
    let Some(meta) = STORE.read().sessions.get(session_id).map(|s| s.meta.clone()) else { return Ok(()) };
    let title = tv("{title} (kopija)", &[("title", &meta.title)]);
    let sdk = agent().fork(session_id, ForkOptions { title: Some(title), ..Default::default() }).await?;
    let sdk = sdk.ok_or_else(|| anyhow!(t("Razgovor još nema poruka koje bi se kopirale")))?;
    let pane = STORE.write().split_pane(pane_id, Dir::Horizontal);
    open_session(
        Place::Pane(pane),
        CreateSessionOptions {
            cwd: meta.cwd,
            resume: Some(sdk),
            permission_mode: Some(meta.permission_mode),
            model: meta.model,
            effort: meta.effort,
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(())
}

fn open_with_transcript(sdk_session_id: &str) -> Option<String> {
    STORE.read().sessions.values().find(|s| s.meta.sdk_session_id.as_deref() == Some(sdk_session_id)).map(|s| s.meta.id.clone())
}

/// Deletes a stored transcript for good, closing the session first if it is open.
pub async fn delete_stored_session(sdk_session_id: String, cwd: Option<String>) -> Result<()> {
    if let Some(id) = open_with_transcript(&sdk_session_id) {
        close_session(&id);
    }
    let sdk = sdk_session_id.clone();
    blocking(move || mymux_store::transcripts::delete_session(&sdk, cwd.as_deref())).await?;
    forget_recent(&sdk_session_id);
    Ok(())
}

/// Hides a stored transcript from the session list (tag "archived"), closing it first if it is open.
pub async fn archive_stored_session(sdk_session_id: String, cwd: Option<String>, archived: bool) -> Result<()> {
    if archived {
        if let Some(id) = open_with_transcript(&sdk_session_id) {
            close_session(&id);
        }
        forget_recent(&sdk_session_id);
    }
    blocking(move || mymux_store::transcripts::tag_session(&sdk_session_id, archived.then_some("archived"), cwd.as_deref())).await
}

/// Markdown quote of selected text for the composer, naming the page it came from if any.
pub fn quote_selection(text: &str, source: Option<(&str, &str)>) -> String {
    let quoted = text.trim().lines().map(|l| if l.trim().is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n");
    let (title, url) = source.unwrap_or(("", ""));
    let url = if url.starts_with("data:") { "" } else { url };
    let from = if url.is_empty() {
        String::new()
    } else if !title.is_empty() && !url.contains(title) {
        format!("\n>\n> — {title} ({url})")
    } else {
        format!("\n>\n> — {url}")
    };
    format!("{quoted}{from}\n\n")
}

static BROWSER_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(pdf|docx?|pptx?|ppsx|xlsx?|xlsm|ods|png|jpe?g|gif|webp|bmp|ico|mp4|webm|mp3|wav|zip|exe|dll)$").unwrap());

/// Opens a file for the user: the code editor for text, the browser panel for documents and anything not editable.
pub fn open_file_in_panel(session_id: &str, cwd: &str, path: &str) {
    STORE.write().set_browser_open(session_id, true);
    let in_browser = |sid: &str, p: &str| {
        STORE.write().show_code(sid, None);
        browser().open_file(sid, Some(p.to_string()));
    };
    if BROWSER_ONLY.is_match(path) {
        return in_browser(session_id, path);
    }
    let (sid, cwd, path) = (session_id.to_string(), cwd.to_string(), path.to_string());
    spawn(async move {
        match mymux_store::files::read_text_file(&cwd, &path).await {
            Ok(f) => STORE.write().open_code(&sid, &f.path),
            Err(_) => in_browser(&sid, &path),
        }
    });
}

/// "Ask mymux": quote the selection into the conversation's composer.
pub fn ask_about(session_id: &str, text: &str, source: Option<(&str, &str)>) {
    STORE.write().append_draft(session_id, &quote_selection(text, source));
}

/// Sends `context` with a question of the pie menu right away. Ended sessions cannot send, so it waits in the composer.
pub fn send_quick_ask(session_id: &str, context: &str, quick_id: &str, images: Vec<ImageAttachment>) {
    let Some(ask) = SETTINGS.read().quick_asks.iter().find(|q| q.id == quick_id).cloned() else { return };
    let Some(ended) = STORE.read().sessions.get(session_id).map(|s| s.meta.ended) else { return };
    let text = format!("{context}{}", ask.text);
    if ended {
        return STORE.write().append_draft(session_id, &text);
    }
    if let Err(e) = agent().send(session_id, &text, images, false) {
        info(session_id, tv("Poruka nije poslana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error);
    }
}

/// How an element referenced in the browser panel reads in a message.
pub fn element_context(el: &ElementRef) -> String {
    let page = if el.url.is_empty() {
        "browser panel".to_string()
    } else if !el.title.is_empty() && !el.url.contains(&el.title) {
        format!("{} ({})", el.title, el.url)
    } else {
        el.url.clone()
    };
    let fence = if el.html.contains("```") { "````" } else { "```" };
    let mut lines = vec![tv("Mislim na ovaj element u browser panelu, stranica {page}:", &[("page", &page)]), format!("- {}: `{}`", t("selektor"), el.selector)];
    if !el.text.is_empty() {
        lines.push(format!("- {}: \"{}\"", t("tekst"), el.text));
    }
    lines.extend([String::new(), format!("{fence}html"), el.html.clone(), fence.to_string(), String::new(), String::new()]);
    lines.join("\n")
}

/// `@tab2` in a message points at the second tab of the browser panel, as numbered in the tab strip.
static TAB_MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\s)@tab(\d+)\b").unwrap());

/// What the `@tabN` mentions of a message refer to, resolved now so later tab changes can't shift them.
pub fn tab_context(text: &str, tabs: &[BrowserTab], active_tab: Option<&str>) -> String {
    let mut nums: Vec<usize> = TAB_MENTION.captures_iter(text).filter_map(|c| c[1].parse().ok()).collect();
    nums.sort_unstable();
    nums.dedup();
    let lines: Vec<String> = nums
        .into_iter()
        .map(|n| match n.checked_sub(1).and_then(|i| tabs.get(i)) {
            None => format!("- @tab{n}: {}", t("taj tab više ne postoji")),
            Some(tb) => {
                let active = if Some(tb.id.as_str()) == active_tab { format!(" ({})", t("trenutno aktivan")) } else { String::new() };
                let title = if tb.title.is_empty() { t("(bez naslova)") } else { tb.title.clone() };
                format!("- @tab{n} = browser tab id \"{}\"{active}: {title} {}", tb.id, tb.url)
            }
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("\n\n{}\n{}", t("Tabovi browser panela koje spominjem (prije čitanja prebaci se na tab s browser_tabs select):"), lines.join("\n"))
}

/// The cropped pictures of referenced elements, as message images.
pub fn element_images(els: &[ElementRef]) -> Vec<ImageAttachment> {
    els.iter().filter_map(|el| el.image.clone().map(|data| ImageAttachment { media_type: "image/png".into(), data })).collect()
}

/// "Google it": search for the selection in a new tab of the conversation's browser panel.
pub fn google_it(session_id: &str, text: &str) {
    STORE.write().set_browser_open(session_id, true);
    browser().new_tab(session_id, Some(crate::browser::google_url(text)));
}

/// Starts or cancels pointing at an element in the browser panel of a conversation, opening the panel if needed.
pub fn toggle_pick(session_id: &str) {
    let picking = {
        let st = STORE.read();
        let Some(s) = st.sessions.get(session_id) else { return };
        s.browser.as_ref().is_some_and(|b| b.picking)
    };
    STORE.write().set_browser_open(session_id, true);
    browser().pick(session_id, !picking);
}

/// "Nova aplikacija": creates the project folder (optionally a git repository), opens a
/// conversation there with the stepper and starts step 1 (the `app-brief` skill).
pub async fn new_app(dir: std::path::PathBuf, git_init: bool, idea: String) -> Result<SessionMeta> {
    let d = dir.clone();
    blocking(move || crate::state::new_app::prepare_folder(&d, git_init)).await?;
    let cwd = dir.to_string_lossy().into_owned();
    crate::state::new_app::register(&cwd);
    let title = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    let meta = open_session(Place::Focused, CreateSessionOptions { title, ..session_defaults(&cwd) }, false).await?;
    send_step(&meta.id, crate::state::new_app::Step::Idea, &idea);
    Ok(meta)
}

/// Sends the prompt of one step of "Nova aplikacija" to a conversation.
pub fn send_step(session_id: &str, step: crate::state::new_app::Step, idea: &str) {
    use crate::state::new_app::{step_prompt, Step};
    if step == Step::Build {
        if let Some(cwd) = STORE.read().sessions.get(session_id).map(|s| s.meta.cwd.clone()) {
            return start_build(&cwd);
        }
    }
    if let Err(e) = agent().send(session_id, &step_prompt(step, idea), vec![], false) {
        info(session_id, tv("Poruka nije poslana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error);
    }
}

/// Step 4 "Izrada" of a planned app in `cwd`: a lead ("Novi voditelj") in that folder gets the build
/// prompt (docs/brief.md, docs/architecture.md, docs/adr, docs/mockups) and splits the work by the
/// architecture's modules among its workers.
pub fn start_build(cwd: &str) {
    crate::state::new_app::mark_build_started(cwd);
    let cwd = cwd.to_string();
    spawn(async move {
        match open_lead(Some(cwd)).await {
            Ok(meta) => {
                if let Err(e) = agent().send(&meta.id, &crate::state::new_app::build_prompt(), vec![], false) {
                    info(&meta.id, tv("Poruka nije poslana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error);
                }
            }
            Err(e) => tracing::warn!("build lead not opened: {e:#}"),
        }
    });
}

/// Shows a file the app flow made (architecture.html, the mockup) in the conversation's browser panel.
pub fn show_in_panel(session_id: &str, cwd: &str, rel: &str) {
    STORE.write().set_browser_open(session_id, true);
    browser().open_file(session_id, Some(std::path::Path::new(cwd).join(rel).to_string_lossy().into_owned()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_tab_mentions_to_the_tab_at_that_position() {
        let tab = |id: &str, title: &str, url: &str| BrowserTab { id: id.into(), title: title.into(), url: url.into(), loading: false };
        let tabs = [tab("t1", "E-kolegiji", "https://moodle.srce.hr/course"), tab("t4", "Rekurzivne relacije", "https://moodle.srce.hr/a.pdf")];
        let ctx = tab_context("sažmi @tab2 pa usporedi s @tab1, opet @tab2", &tabs, Some("t1"));
        assert!(ctx.contains("@tab1 = browser tab id \"t1\" (trenutno aktivan): E-kolegiji"));
        assert!(ctx.contains("@tab2 = browser tab id \"t4\": Rekurzivne relacije https://moodle.srce.hr/a.pdf"));
        assert_eq!(ctx.matches("@tab2 =").count(), 1);
        assert_eq!(tab_context("bez taba, mail@tab1.hr", &tabs, None), "");
        assert!(tab_context("@tab9", &tabs, None).contains("@tab9: taj tab više ne postoji"));
    }

    #[test]
    fn quotes_a_selection_with_its_source() {
        assert_eq!(quote_selection("a\n\nb", Some(("Naslov", "https://x.hr"))), "> a\n>\n> b\n>\n> — Naslov (https://x.hr)\n\n");
        assert_eq!(quote_selection("a", None), "> a\n\n");
    }
}
