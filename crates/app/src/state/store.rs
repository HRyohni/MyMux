//! Everything the UI shows: open sessions, groups and their pane layouts (port of store.ts).
//! A plain struct; the app keeps one in a global signal and calls these methods on it.

use super::layout::{
    group_of_session, home_of, leaves, map_layout, map_sessions, pane_of_session, remove_leaf, serialize_workspace, tuck_of, untuck, Dir,
    Group, Layout, SavedWorkspace, SessionSource, TuckedPane,
};
use super::reducer::{history_to_msg, nid, now_ms, reduce, with_subagent, ChatItem, InfoLevel, Items};
use crate::storage;
use mymux_core::t;
use mymux_core::types::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Text to put into the composer (edit of an earlier message); the nonce makes repeats distinct.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub text: String,
    pub nonce: u64,
    pub append: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodeFile {
    pub path: String,
    pub dirty: bool,
}

/// Files open in the code editor of the browser panel; `active` hides the web page while set.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CodeState {
    pub files: Vec<CodeFile>,
    pub active: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionState {
    pub meta: SessionMeta,
    pub items: Items,
    pub pending: Vec<PermissionRequest>,
    /// MCP servers waiting for the user's input.
    pub elicitations: Vec<ElicitationRequest>,
    /// `browser_login` waiting for the user to allow a sign-in with a saved account.
    pub logins: Vec<LoginRequest>,
    pub browser: Option<BrowserState>,
    pub browser_open: bool,
    pub downloads: Vec<DownloadInfo>,
    pub code: CodeState,
    /// Page elements referenced in the composer, sent with the next message.
    pub elements: Vec<ElementRef>,
    pub draft: Option<Draft>,
    pub find_open: bool,
    pub browser_find_open: bool,
    /// A turn finished while the conversation was out of view (Some(is_error)), until it is seen.
    pub unread: Option<bool>,
}

impl PartialEq for SessionState {
    fn eq(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.items, &o.items)
            && self.meta == o.meta
            && self.pending == o.pending
            && self.elicitations == o.elicitations
            && self.logins == o.logins
            && self.browser == o.browser
            && self.browser_open == o.browser_open
            && self.downloads == o.downloads
            && self.code == o.code
            && self.elements == o.elements
            && self.draft == o.draft
            && self.find_open == o.find_open
            && self.browser_find_open == o.browser_find_open
            && self.unread == o.unread
    }
}

impl SessionState {
    fn fresh(meta: SessionMeta, browser_open: bool) -> Self {
        Self {
            meta,
            items: Rc::default(),
            pending: vec![],
            elicitations: vec![],
            logins: vec![],
            browser: None,
            browser_open,
            downloads: vec![],
            code: CodeState::default(),
            elements: vec![],
            draft: None,
            find_open: false,
            browser_find_open: false,
            unread: None,
        }
    }
    /// Something waits for the user: a permission, a question, an MCP form or a sign-in.
    pub fn waiting(&self) -> bool {
        !self.pending.is_empty() || !self.elicitations.is_empty() || !self.logins.is_empty()
    }
}

/// Where a new session is shown.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// The focused pane of the active group.
    Focused,
    /// Only listed in the sidebar, not shown in a pane.
    Sidebar,
    Pane(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Store {
    pub sessions: BTreeMap<String, SessionState>,
    pub order: Vec<String>,
    pub groups: Vec<Group>,
    pub active_group: String,
    /// Session id -> id of the group it belongs to; the sidebar lists only the active group's.
    pub homes: BTreeMap<String, String>,
    pub sidebar_collapsed: bool,
    /// Open modal dialogs. The embedded browser views draw above the DOM, so they hide while this is > 0.
    pub overlays: u32,
    pub settings_open: bool,
    /// The walkthrough, opened again from the settings.
    pub guide_open: bool,
    pub overview_open: bool,
    /// "Čeka tebe": everything waiting for the user across all conversations.
    pub inbox_open: bool,
    pub palette_open: bool,
    /// Group whose conversations a message is being broadcast to.
    pub broadcast: Option<String>,
    /// Models the CLI offers, learned from the first live session.
    pub models: Vec<ModelOption>,
    /// "Voditelj" trees by team id, as the agent last reported them.
    pub teams: BTreeMap<String, mymux_core::team::Team>,
}

fn base36_now(prefix: char) -> String {
    let id = nid();
    format!("{prefix}{}", &id[1..])
}

impl Default for Store {
    fn default() -> Self {
        let pane = base36_now('p');
        let group = base36_now('g');
        Self {
            sessions: BTreeMap::new(),
            order: vec![],
            groups: vec![Group { id: group.clone(), name: "Grupa 1".into(), layout: Layout::leaf(pane.clone(), None), focused_pane: pane, tucked: vec![] }],
            active_group: group,
            homes: BTreeMap::new(),
            sidebar_collapsed: false,
            overlays: 0,
            settings_open: false,
            guide_open: false,
            overview_open: false,
            inbox_open: false,
            palette_open: false,
            broadcast: None,
            models: vec![],
            teams: BTreeMap::new(),
        }
    }
}

impl Store {
    pub fn new() -> Self {
        Self { sidebar_collapsed: storage::get("mymux.sidebarCollapsed").as_deref() == Some("1"), ..Default::default() }
    }

    pub fn active(&self) -> &Group {
        self.groups.iter().find(|g| g.id == self.active_group).unwrap_or(&self.groups[0])
    }
    pub fn focused_pane(&self) -> String {
        self.active().focused_pane.clone()
    }
    /// The session shown in the focused pane.
    pub fn focused_session(&self) -> Option<String> {
        let g = self.active();
        leaves(&g.layout).into_iter().find(|l| l.id == g.focused_pane).and_then(|l| l.session_id)
    }
    pub fn home_of(&self, session_id: &str) -> String {
        home_of(&self.groups, &self.active_group, &self.homes, session_id)
    }

    fn group_mut(&mut self, id: &str) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }
    fn active_mut(&mut self) -> &mut Group {
        let id = self.active().id.clone();
        self.group_mut(&id).unwrap()
    }
    fn session_mut(&mut self, id: &str) -> Option<&mut SessionState> {
        self.sessions.get_mut(id)
    }

    pub fn toggle_sidebar(&mut self) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        storage::set("mymux.sidebarCollapsed", if self.sidebar_collapsed { "1" } else { "0" });
    }
    pub fn push_overlay(&mut self) {
        self.overlays += 1;
    }
    pub fn pop_overlay(&mut self) {
        self.overlays = self.overlays.saturating_sub(1);
    }

    // groups

    pub fn add_group(&mut self) {
        let pane = nid();
        let n = self.groups.len() + 1;
        let g = Group { id: nid(), name: mymux_core::tv("Grupa {n}", &[("n", &n)]), layout: Layout::leaf(pane.clone(), None), focused_pane: pane, tucked: vec![] };
        self.active_group = g.id.clone();
        self.groups.push(g);
    }

    pub fn remove_group(&mut self, id: &str) {
        if self.groups.len() <= 1 {
            // Last group: just empty it.
            if let Some(g) = self.group_mut(id) {
                g.layout = map_sessions(&g.layout, |_| None);
            }
            return;
        }
        let Some(idx) = self.groups.iter().position(|g| g.id == id) else { return };
        // The closed group's conversations stay open; they move to the neighbouring group.
        let moved: Vec<String> = self.sessions.keys().filter(|sid| self.home_of(sid) == id).cloned().collect();
        self.groups.remove(idx);
        let neighbour = self.groups[idx.saturating_sub(1)].id.clone();
        if self.active_group == id {
            self.active_group = neighbour.clone();
        }
        for sid in moved {
            self.homes.insert(sid, neighbour.clone());
        }
    }

    pub fn switch_group(&mut self, id: &str) {
        if self.groups.iter().any(|g| g.id == id) && self.active_group != id {
            self.active_group = id.to_string();
        }
    }

    pub fn rename_group(&mut self, id: &str, name: &str) {
        if let Some(g) = self.group_mut(id) {
            let n = name.trim();
            g.name = if n.is_empty() { t("Grupa") } else { n.to_string() };
        }
    }

    /// Replaces the layout wholesale (workspace restore).
    pub fn hydrate(&mut self, groups: Vec<Group>, active_group: String, order: Vec<String>, homes: BTreeMap<String, String>) {
        let mut next = order.clone();
        next.extend(self.order.iter().filter(|id| !order.contains(id)).cloned());
        self.groups = groups;
        self.active_group = active_group;
        self.order = next;
        self.homes.extend(homes);
    }

    // sessions

    pub fn add_session(&mut self, meta: SessionMeta, place: Place, browser_open: bool) {
        let id = meta.id.clone();
        self.sessions.insert(id.clone(), SessionState::fresh(meta, browser_open));
        self.order.retain(|x| *x != id);
        self.order.insert(0, id.clone());
        let target = match place {
            Place::Sidebar => {
                self.homes.insert(id, self.active_group.clone());
                return;
            }
            Place::Focused => self.focused_pane(),
            Place::Pane(p) => p,
        };
        let Some(owner) = self.groups.iter().position(|g| leaves(&g.layout).iter().any(|l| l.id == target)) else {
            self.homes.insert(id, self.active_group.clone());
            return;
        };
        let g = &mut self.groups[owner];
        self.homes.insert(id.clone(), g.id.clone());
        g.layout = map_sessions(&g.layout, |l| if l.id == target { Some(id.clone()) } else { l.session_id.clone() });
        g.focused_pane = target;
    }

    /// A worker the lead started: listed in the lead's group, not put in a pane.
    pub fn add_worker(&mut self, meta: SessionMeta, lead_session: &str) {
        let id = meta.id.clone();
        if self.sessions.contains_key(&id) {
            return;
        }
        let home = self.home_of(lead_session);
        self.sessions.insert(id.clone(), SessionState::fresh(meta, false));
        self.order.retain(|x| *x != id);
        let at = self.order.iter().position(|x| x == lead_session).map_or(0, |i| i + 1);
        self.order.insert(at, id.clone());
        self.homes.insert(id, home);
    }

    pub fn remove_session(&mut self, id: &str) {
        self.sessions.remove(id);
        self.homes.remove(id);
        self.order.retain(|x| x != id);
        for g in &mut self.groups {
            g.tucked.retain(|t| t.session_id != id);
            g.layout = map_sessions(&g.layout, |l| l.session_id.clone().filter(|s| s != id));
        }
    }

    pub fn apply_meta(&mut self, meta: SessionMeta) {
        remember_recent(&meta);
        if let Some(cur) = self.session_mut(&meta.id) {
            if meta.running {
                cur.unread = None;
            }
            cur.meta = meta;
            return;
        }
        // Session created outside the UI (dev autoprompt): adopt it into the focused pane if empty.
        let id = meta.id.clone();
        self.sessions.insert(id.clone(), SessionState::fresh(meta, false));
        self.order.insert(0, id.clone());
        self.homes.insert(id.clone(), self.active_group.clone());
        let g = self.active_mut();
        let focused = g.focused_pane.clone();
        if leaves(&g.layout).iter().any(|l| l.id == focused && l.session_id.is_none()) {
            g.layout = map_sessions(&g.layout, |l| if l.id == focused { Some(id.clone()) } else { l.session_id.clone() });
        }
    }

    pub fn apply_message(&mut self, session_id: &str, msg: &SdkMessage) {
        if let Some(cur) = self.session_mut(session_id) {
            let items = reduce(&cur.items, msg);
            if !Rc::ptr_eq(&items, &cur.items) {
                cur.items = items;
            }
        }
    }

    pub fn load_history(&mut self, session_id: &str, msgs: &[HistoryMessage]) {
        let Some(cur) = self.session_mut(session_id) else { return };
        let mut items: Items = Rc::default();
        for m in msgs {
            if m.kind == "system" {
                continue;
            }
            items = reduce(&items, &history_to_msg(m));
        }
        let mut all = (*items).clone();
        all.extend(cur.items.iter().cloned());
        cur.items = Rc::new(all);
    }

    pub fn add_info(&mut self, session_id: &str, text: impl Into<String>, level: InfoLevel) {
        if let Some(cur) = self.session_mut(session_id) {
            let mut v = (*cur.items).clone();
            v.push(Rc::new(ChatItem::info(text, level)));
            cur.items = Rc::new(v);
        }
    }

    /// Sessions shown in a pane of the active group.
    pub fn visible_sessions(&self) -> Vec<String> {
        leaves(&self.active().layout).into_iter().filter_map(|l| l.session_id).collect()
    }
    /// A turn ended: remembered as unread unless the conversation is on screen.
    pub fn mark_finished(&mut self, session_id: &str, is_error: bool) {
        let visible = self.visible_sessions().iter().any(|s| s == session_id);
        if let Some(cur) = self.session_mut(session_id) {
            if !visible {
                cur.unread = Some(is_error);
            }
        }
    }
    /// Clears the unread mark of the conversations on screen; returns whether any changed.
    pub fn mark_visible_read(&mut self) -> bool {
        let mut changed = false;
        for id in self.visible_sessions() {
            if let Some(cur) = self.session_mut(&id).filter(|c| c.unread.is_some()) {
                cur.unread = None;
                changed = true;
            }
        }
        changed
    }
    pub fn mark_read(&mut self, session_id: &str) {
        if let Some(cur) = self.session_mut(session_id).filter(|c| c.unread.is_some()) {
            cur.unread = None;
        }
    }

    /// Conversations of a group (the sidebar's list for it), most recent first.
    pub fn group_sessions(&self, group_id: &str) -> Vec<String> {
        self.order.iter().filter(|id| self.sessions.contains_key(*id) && self.home_of(id) == group_id).cloned().collect()
    }

    pub fn add_permission(&mut self, req: PermissionRequest) {
        if let Some(cur) = self.session_mut(&req.session_id.clone()) {
            cur.pending.push(req);
        }
    }
    pub fn resolve_permission(&mut self, session_id: &str, request_id: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.pending.retain(|p| p.request_id != request_id);
        }
    }
    pub fn add_elicitation(&mut self, req: ElicitationRequest) {
        if let Some(cur) = self.session_mut(&req.session_id.clone()) {
            cur.elicitations.push(req);
        }
    }
    pub fn resolve_elicitation(&mut self, session_id: &str, request_id: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.elicitations.retain(|e| e.request_id != request_id);
        }
    }
    pub fn add_login(&mut self, req: LoginRequest) {
        if let Some(cur) = self.session_mut(&req.session_id.clone()) {
            cur.logins.push(req);
        }
    }
    pub fn resolve_login(&mut self, session_id: &str, request_id: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.logins.retain(|l| l.request_id != request_id);
        }
    }

    /// Attaches a stored subagent transcript to its Agent call.
    pub fn load_subagent(&mut self, session_id: &str, tool_id: &str, msgs: &[HistoryMessage]) {
        if let Some(cur) = self.session_mut(session_id) {
            let items = with_subagent(&cur.items, tool_id, msgs);
            if !Rc::ptr_eq(&items, &cur.items) {
                cur.items = items;
            }
        }
    }

    pub fn apply_browser_state(&mut self, state: BrowserState) {
        if let Some(cur) = self.session_mut(&state.session_id.clone()) {
            if cur.browser.as_ref() != Some(&state) {
                cur.browser = Some(state);
            }
        }
    }

    pub fn set_browser_open(&mut self, session_id: &str, open: bool) {
        if let Some(cur) = self.session_mut(session_id) {
            if cur.browser_open != open {
                cur.browser_open = open;
            }
        }
    }

    pub fn apply_download(&mut self, d: DownloadInfo) {
        if let Some(cur) = self.session_mut(&d.session_id.clone()) {
            match cur.downloads.iter_mut().find(|x| x.id == d.id) {
                Some(x) => *x = d,
                None => cur.downloads.push(d),
            }
        }
    }
    pub fn clear_downloads(&mut self, session_id: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.downloads.retain(|d| d.state == "progressing");
        }
    }

    pub fn set_draft(&mut self, session_id: &str, text: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.draft = Some(Draft { text: text.into(), nonce: now_ms() as u64 + nonce_bump(), append: false });
        }
    }
    /// Adds text to the end of whatever the composer already holds ("Ask mymux" on a selection).
    pub fn append_draft(&mut self, session_id: &str, text: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.draft = Some(Draft { text: text.into(), nonce: now_ms() as u64 + nonce_bump(), append: true });
        }
    }

    pub fn open_code(&mut self, session_id: &str, path: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.browser_open = true;
            if !cur.code.files.iter().any(|f| f.path == path) {
                cur.code.files.push(CodeFile { path: path.into(), dirty: false });
            }
            cur.code.active = Some(path.into());
        }
    }
    /// Shows a file's editor, or the web page with None.
    pub fn show_code(&mut self, session_id: &str, path: Option<&str>) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.code.active = path.map(str::to_string);
        }
    }
    pub fn close_code(&mut self, session_id: &str, path: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.code.files.retain(|f| f.path != path);
            if cur.code.active.as_deref() == Some(path) {
                cur.code.active = cur.code.files.last().map(|f| f.path.clone());
            }
        }
    }
    pub fn set_code_dirty(&mut self, session_id: &str, path: &str, dirty: bool) {
        if let Some(cur) = self.session_mut(session_id) {
            if let Some(f) = cur.code.files.iter_mut().find(|f| f.path == path && f.dirty != dirty) {
                f.dirty = dirty;
            }
        }
    }

    pub fn add_element(&mut self, session_id: &str, element: ElementRef) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.elements.push(element);
        }
    }
    pub fn remove_element(&mut self, session_id: &str, id: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.elements.retain(|e| e.id != id);
        }
    }
    pub fn clear_elements(&mut self, session_id: &str) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.elements.clear();
        }
    }
    pub fn set_find_open(&mut self, session_id: &str, open: bool) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.find_open = open;
        }
    }
    pub fn set_browser_find_open(&mut self, session_id: &str, open: bool) {
        if let Some(cur) = self.session_mut(session_id) {
            cur.browser_find_open = open;
        }
    }

    // panes

    pub fn focus_pane(&mut self, pane_id: &str) {
        if self.active().focused_pane != pane_id {
            self.active_mut().focused_pane = pane_id.to_string();
        }
    }

    pub fn split_pane(&mut self, pane_id: &str, dir: Dir) -> String {
        let fresh = nid();
        let g = self.active_mut();
        let f = fresh.clone();
        g.layout = map_layout(&g.layout, &mut |l| {
            let leaf = Layout::leaf(l.id.clone(), l.session_id.clone());
            if l.id == pane_id {
                Layout::Split { id: nid(), dir, a: Box::new(leaf), b: Box::new(Layout::leaf(f.clone(), None)) }
            } else {
                leaf
            }
        });
        g.focused_pane = fresh.clone();
        fresh
    }

    pub fn close_pane(&mut self, pane_id: &str) {
        let g = self.active_mut();
        match remove_leaf(&g.layout, pane_id) {
            // Last pane: just empty it.
            None => g.layout = map_sessions(&g.layout, |_| None),
            Some(next) => {
                let ids = leaves(&next);
                if !ids.iter().any(|l| l.id == g.focused_pane) {
                    g.focused_pane = ids[0].id.clone();
                }
                g.layout = next;
            }
        }
    }

    pub fn set_pane_session(&mut self, pane_id: &str, session_id: Option<&str>) {
        if let Some(sid) = session_id {
            if let Some(other) = group_of_session(&self.groups, sid) {
                let pane = pane_of_session(&other.layout, sid).unwrap();
                let gid = other.id.clone();
                if gid != self.active_group || pane != pane_id {
                    self.active_group = gid.clone();
                    self.group_mut(&gid).unwrap().focused_pane = pane;
                    return;
                }
            }
        }
        let active = self.active_group.clone();
        let g = self.active_mut();
        g.layout = map_sessions(&g.layout, |l| if l.id == pane_id { session_id.map(str::to_string) } else { l.session_id.clone() });
        g.focused_pane = pane_id.to_string();
        if let Some(sid) = session_id {
            self.homes.insert(sid.to_string(), active);
        }
    }

    /// Shows a session in the given pane, taking it out of whichever pane had it (drag and drop).
    pub fn move_session(&mut self, session_id: &str, pane_id: &str) {
        if !self.sessions.contains_key(session_id) {
            return;
        }
        let Some(owner) = self.groups.iter().find(|g| leaves(&g.layout).iter().any(|l| l.id == pane_id)).map(|g| g.id.clone()) else {
            return;
        };
        self.active_group = owner.clone();
        self.homes.insert(session_id.into(), owner.clone());
        for g in &mut self.groups {
            g.tucked.retain(|t| t.session_id != session_id);
            g.layout = map_sessions(&g.layout, |l| {
                if l.id == pane_id {
                    Some(session_id.to_string())
                } else {
                    l.session_id.clone().filter(|s| s != session_id)
                }
            });
            if g.id == owner {
                g.focused_pane = pane_id.into();
            }
        }
    }

    pub fn show_session(&mut self, session_id: &str) {
        if self.groups.iter().any(|g| g.tucked.iter().any(|t| t.session_id == session_id)) {
            return self.untuck_session(session_id);
        }
        if let Some(other) = group_of_session(&self.groups, session_id) {
            let pane = pane_of_session(&other.layout, session_id).unwrap();
            let gid = other.id.clone();
            self.active_group = gid.clone();
            self.group_mut(&gid).unwrap().focused_pane = pane;
        } else {
            // Not on screen: show it in its own group.
            let home = self.home_of(session_id);
            self.active_group = home;
            let pane = self.focused_pane();
            self.set_pane_session(&pane, Some(session_id));
        }
    }

    /// Pulls a conversation out of its split to the edge of the window; it keeps running.
    pub fn tuck_pane(&mut self, pane_id: &str) {
        let g = self.active_mut();
        let session_id = leaves(&g.layout).into_iter().find(|l| l.id == pane_id).and_then(|l| l.session_id);
        let (Some(session_id), Some(place), Some(layout)) = (session_id, tuck_of(&g.layout, pane_id), remove_leaf(&g.layout, pane_id)) else {
            return;
        };
        let ids = leaves(&layout);
        if !ids.iter().any(|l| l.id == g.focused_pane) {
            g.focused_pane = ids[0].id.clone();
        }
        g.layout = layout;
        g.tucked.push(TuckedPane { session_id, pane_id: pane_id.into(), split_id: place.split_id, dir: place.dir, side: place.side, sibling: place.sibling });
    }

    /// Puts a tucked conversation back where it was.
    pub fn untuck_session(&mut self, session_id: &str) {
        let Some(gi) = self.groups.iter().position(|g| g.tucked.iter().any(|t| t.session_id == session_id)) else { return };
        self.active_group = self.groups[gi].id.clone();
        let g = &mut self.groups[gi];
        let pos = g.tucked.iter().position(|t| t.session_id == session_id).unwrap();
        let entry = g.tucked.remove(pos);
        g.layout = untuck(&g.layout, &entry, &g.focused_pane);
        g.focused_pane = entry.pane_id;
    }

    /// The saved form of the workspace.
    pub fn workspace(&self) -> SavedWorkspace {
        serialize_workspace(
            &self.groups,
            &self.active_group,
            &self.order,
            &self.homes,
            self.sessions.values().map(|s| SessionSource {
                id: &s.meta.id,
                sdk_session_id: s.meta.sdk_session_id.as_deref(),
                cwd: &s.meta.cwd,
                title: &s.meta.title,
                permission_mode: &s.meta.permission_mode,
                model: s.meta.model.as_deref(),
                effort: s.meta.effort,
                browser_open: s.browser_open,
                team: s.meta.team.as_ref(),
            }),
        )
    }
}

fn nonce_bump() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// Recent sessions (persisted for "restore" on the welcome screen)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentEntry {
    pub sdk_session_id: String,
    pub cwd: String,
    pub title: String,
    pub at: i64,
}

const RECENT_KEY: &str = "mymux.recent";

pub fn read_recent() -> Vec<RecentEntry> {
    storage::get_json(RECENT_KEY).unwrap_or_default()
}

fn remember_recent(meta: &SessionMeta) {
    let Some(sdk) = meta.sdk_session_id.as_ref() else { return };
    if meta.title == "Novi razgovor" {
        return;
    }
    let mut list: Vec<RecentEntry> = read_recent().into_iter().filter(|r| &r.sdk_session_id != sdk).collect();
    list.insert(0, RecentEntry { sdk_session_id: sdk.clone(), cwd: meta.cwd.clone(), title: meta.title.clone(), at: now_ms() });
    list.truncate(20);
    storage::set_json(RECENT_KEY, &list);
}

pub fn forget_recent(sdk_session_id: &str) {
    let list: Vec<RecentEntry> = read_recent().into_iter().filter(|r| r.sdk_session_id != sdk_session_id).collect();
    storage::set_json(RECENT_KEY, &list);
}

pub const WORKSPACE_KEY: &str = "mymux.workspace";

pub struct ModeInfo {
    pub value: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
}

pub const PERMISSION_MODES: &[ModeInfo] = &[
    ModeInfo { value: "default", label: "Pitaj", hint: "Traži odobrenje za alate koji mijenjaju stanje" },
    ModeInfo { value: "acceptEdits", label: "Prihvati izmjene", hint: "Izmjene datoteka bez pitanja, ostalo pita" },
    ModeInfo { value: "bypassPermissions", label: "Bez pitanja", hint: "Sve dopušteno, koristi oprezno" },
    ModeInfo { value: "plan", label: "Plan", hint: "Samo čitanje i planiranje" },
];

/// Shown until a live session reports what the CLI really offers.
pub fn fallback_models() -> Vec<ModelOption> {
    [("fable", "Fable"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")]
        .into_iter()
        .map(|(value, label)| ModelOption { value: value.into(), resolved: None, label: label.into(), description: None, efforts: None })
        .collect()
}

pub fn effort_label(e: EffortLevel) -> &'static str {
    match e {
        EffortLevel::Low => "nizak",
        EffortLevel::Medium => "srednji",
        EffortLevel::High => "visok",
        EffortLevel::Xhigh => "vrlo visok",
        EffortLevel::Max => "maksimalan",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str) -> SessionMeta {
        SessionMeta { id: id.into(), cwd: "C:/p".into(), title: "Novi razgovor".into(), permission_mode: "default".into(), ..Default::default() }
    }

    #[test]
    fn splits_tucks_and_untucks_a_pane() {
        let mut s = Store::default();
        s.add_session(meta("A"), Place::Focused, false);
        let first = s.focused_pane();
        let second = s.split_pane(&first, Dir::Horizontal);
        s.add_session(meta("B"), Place::Pane(second.clone()), false);
        assert_eq!(s.focused_session().as_deref(), Some("B"));
        s.tuck_pane(&second);
        assert_eq!(leaves(&s.active().layout).len(), 1);
        assert_eq!(s.active().tucked.len(), 1);
        s.show_session("B");
        assert!(s.active().tucked.is_empty());
        assert_eq!(s.focused_session().as_deref(), Some("B"));
    }

    #[test]
    fn closing_a_group_moves_its_conversations_to_the_neighbour() {
        let mut s = Store::default();
        let g1 = s.active_group.clone();
        s.add_group();
        s.add_session(meta("A"), Place::Focused, false);
        let g2 = s.active_group.clone();
        s.remove_group(&g2);
        assert_eq!(s.active_group, g1);
        assert_eq!(s.home_of("A"), g1);
        assert!(s.sessions.contains_key("A"));
    }

    #[test]
    fn moving_a_session_takes_it_out_of_its_old_pane() {
        let mut s = Store::default();
        s.add_session(meta("A"), Place::Focused, false);
        let first = s.focused_pane();
        let second = s.split_pane(&first, Dir::Vertical);
        s.move_session("A", &second);
        let l = leaves(&s.active().layout);
        assert_eq!((l[0].session_id.as_deref(), l[1].session_id.as_deref()), (None, Some("A")));
    }
}
