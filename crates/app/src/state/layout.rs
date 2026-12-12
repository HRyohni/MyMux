//! Pane layout helpers and the saved-workspace format.

use mymux_core::types::{EffortLevel, PermissionMode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    A,
    B,
}

/// Binary split tree, like a terminal multiplexer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Layout {
    Leaf {
        id: String,
        #[serde(rename = "sessionId")]
        session_id: Option<String>,
    },
    Split { id: String, dir: Dir, a: Box<Layout>, b: Box<Layout> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Leaf {
    pub id: String,
    pub session_id: Option<String>,
}

/// A conversation pulled out of its split to the edge of the window, and where it goes back to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TuckedPane {
    pub session_id: String,
    pub pane_id: String,
    pub split_id: String,
    pub dir: Dir,
    pub side: Side,
    /// The node that stayed in the split.
    pub sibling: String,
}

/// Where a pane sits in its parent split.
#[derive(Debug, Clone, PartialEq)]
pub struct TuckPlace {
    pub split_id: String,
    pub dir: Dir,
    pub side: Side,
    pub sibling: String,
}

/// A group is an independent pane layout (like a tmux window / wmux workspace).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub layout: Layout,
    pub focused_pane: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tucked: Vec<TuckedPane>,
}

impl Layout {
    pub fn leaf(id: impl Into<String>, session_id: Option<String>) -> Self {
        Self::Leaf { id: id.into(), session_id }
    }
    pub fn id(&self) -> &str {
        match self {
            Self::Leaf { id, .. } | Self::Split { id, .. } => id,
        }
    }
}

pub fn leaves(l: &Layout) -> Vec<Leaf> {
    let mut out = Vec::new();
    fn walk(l: &Layout, out: &mut Vec<Leaf>) {
        match l {
            Layout::Leaf { id, session_id } => out.push(Leaf { id: id.clone(), session_id: session_id.clone() }),
            Layout::Split { a, b, .. } => {
                walk(a, out);
                walk(b, out);
            }
        }
    }
    walk(l, &mut out);
    out
}

pub fn map_layout(l: &Layout, f: &mut dyn FnMut(&Leaf) -> Layout) -> Layout {
    match l {
        Layout::Leaf { id, session_id } => f(&Leaf { id: id.clone(), session_id: session_id.clone() }),
        Layout::Split { id, dir, a, b } => {
            Layout::Split { id: id.clone(), dir: *dir, a: Box::new(map_layout(a, f)), b: Box::new(map_layout(b, f)) }
        }
    }
}

/// Sets the session shown in every leaf `f` returns `Some` for.
pub fn map_sessions(l: &Layout, mut f: impl FnMut(&Leaf) -> Option<String>) -> Layout {
    map_layout(l, &mut |leaf| Layout::leaf(leaf.id.clone(), f(leaf)))
}

pub fn remove_leaf(l: &Layout, id: &str) -> Option<Layout> {
    match l {
        Layout::Leaf { id: lid, .. } => (lid != id).then(|| l.clone()),
        Layout::Split { id: sid, dir, a, b } => match (remove_leaf(a, id), remove_leaf(b, id)) {
            (Some(a), Some(b)) => Some(Layout::Split { id: sid.clone(), dir: *dir, a: Box::new(a), b: Box::new(b) }),
            (a, b) => a.or(b),
        },
    }
}

/// Where a pane sits in its parent split; None for a pane that fills the whole layout.
pub fn tuck_of(l: &Layout, pane_id: &str) -> Option<TuckPlace> {
    let Layout::Split { id, dir, a, b } = l else { return None };
    for (side, this, other) in [(Side::A, a, b), (Side::B, b, a)] {
        if matches!(&**this, Layout::Leaf { id, .. } if id == pane_id) {
            return Some(TuckPlace { split_id: id.clone(), dir: *dir, side, sibling: other.id().to_string() });
        }
    }
    tuck_of(a, pane_id).or_else(|| tuck_of(b, pane_id))
}

fn has_node(l: &Layout, id: &str) -> bool {
    l.id() == id || matches!(l, Layout::Split { a, b, .. } if has_node(a, id) || has_node(b, id))
}

fn wrap_node(l: &Layout, id: &str, f: &dyn Fn(Layout) -> Layout) -> Layout {
    if l.id() == id {
        return f(l.clone());
    }
    match l {
        Layout::Leaf { .. } => l.clone(),
        Layout::Split { id: sid, dir, a, b } => {
            Layout::Split { id: sid.clone(), dir: *dir, a: Box::new(wrap_node(a, id, f)), b: Box::new(wrap_node(b, id, f)) }
        }
    }
}

/// Puts a tucked pane back next to its sibling, or next to `fallback` if the sibling is gone.
pub fn untuck(l: &Layout, t: &TuckedPane, fallback: &str) -> Layout {
    let pane = Layout::leaf(t.pane_id.clone(), Some(t.session_id.clone()));
    let target = if has_node(l, &t.sibling) { t.sibling.as_str() } else { fallback };
    let side = if target == t.sibling { t.side } else { Side::B };
    wrap_node(l, target, &|node| {
        let (a, b) = if side == Side::A { (pane.clone(), node) } else { (node, pane.clone()) };
        Layout::Split { id: t.split_id.clone(), dir: t.dir, a: Box::new(a), b: Box::new(b) }
    })
}

pub fn pane_of_session(l: &Layout, session_id: &str) -> Option<String> {
    leaves(l).into_iter().find(|x| x.session_id.as_deref() == Some(session_id)).map(|x| x.id)
}

/// Which group shows a session, if any.
pub fn group_of_session<'a>(groups: &'a [Group], session_id: &str) -> Option<&'a Group> {
    groups.iter().find(|g| pane_of_session(&g.layout, session_id).is_some())
}

/// The group a conversation belongs to (the sidebar lists only the active group's). Its recorded home
/// if that group still exists, else the group showing or tucking it, else the active group.
pub fn home_of(groups: &[Group], active_group: &str, homes: &BTreeMap<String, String>, session_id: &str) -> String {
    if let Some(home) = homes.get(session_id) {
        if groups.iter().any(|g| &g.id == home) {
            return home.clone();
        }
    }
    group_of_session(groups, session_id)
        .or_else(|| groups.iter().find(|g| g.tucked.iter().any(|t| t.session_id == session_id)))
        .map(|g| g.id.clone())
        .unwrap_or_else(|| active_group.to_string())
}

// ---------------------------------------------------------------------------
// Saved workspace: what is needed to rebuild groups, splits and open conversations after a restart.

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSession {
    /// The session's id at save time; panes refer to it.
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdk_session_id: Option<String>,
    pub cwd: String,
    pub title: String,
    pub permission_mode: PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortLevel>,
    pub browser_open: bool,
    /// Id of the group the conversation belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Lead or worker of a team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<mymux_core::team::TeamRole>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedWorkspace {
    pub v: u32,
    pub groups: Vec<Group>,
    pub active_group: String,
    pub sessions: Vec<SavedSession>,
    /// Sidebar order, by session key.
    #[serde(default)]
    pub order: Vec<String>,
}

/// What a saved session needs from an open one.
pub struct SessionSource<'a> {
    pub id: &'a str,
    pub sdk_session_id: Option<&'a str>,
    pub cwd: &'a str,
    pub title: &'a str,
    pub permission_mode: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<EffortLevel>,
    pub browser_open: bool,
    pub team: Option<&'a mymux_core::team::TeamRole>,
}

pub fn serialize_workspace<'a>(
    groups: &[Group],
    active_group: &str,
    order: &[String],
    homes: &BTreeMap<String, String>,
    sessions: impl IntoIterator<Item = SessionSource<'a>>,
) -> SavedWorkspace {
    let sessions: Vec<SavedSession> = sessions
        .into_iter()
        .map(|s| SavedSession {
            key: s.id.into(),
            sdk_session_id: s.sdk_session_id.map(str::to_string),
            cwd: s.cwd.into(),
            title: s.title.into(),
            permission_mode: s.permission_mode.into(),
            model: s.model.map(str::to_string),
            effort: s.effort,
            browser_open: s.browser_open,
            group: Some(home_of(groups, active_group, homes, s.id)),
            team: s.team.cloned(),
        })
        .collect();
    SavedWorkspace {
        v: 1,
        groups: groups.to_vec(),
        active_group: active_group.into(),
        order: order.iter().filter(|id| sessions.iter().any(|s| &s.key == *id)).cloned().collect(),
        sessions,
    }
}

pub fn parse_workspace(json: Option<&str>) -> Option<SavedWorkspace> {
    let w: SavedWorkspace = serde_json::from_str(json?).ok()?;
    (w.v == 1 && !w.groups.is_empty()).then_some(w)
}

pub struct Restored {
    pub groups: Vec<Group>,
    pub active_group: String,
    pub order: Vec<String>,
    pub homes: BTreeMap<String, String>,
}

/// Rebuilds groups from a saved workspace once its sessions have been reopened.
/// `id_of` maps a saved session key to the id of the reopened session; panes of sessions that could
/// not be reopened become empty.
pub fn restore_groups(w: &SavedWorkspace, id_of: &HashMap<String, String>) -> Restored {
    let groups: Vec<Group> = w
        .groups
        .iter()
        .map(|g| {
            let layout = map_sessions(&g.layout, |l| l.session_id.as_ref().and_then(|s| id_of.get(s).cloned()));
            let ids: Vec<String> = leaves(&layout).into_iter().map(|l| l.id).collect();
            let tucked = g
                .tucked
                .iter()
                .filter_map(|t| id_of.get(&t.session_id).map(|sid| TuckedPane { session_id: sid.clone(), ..t.clone() }))
                .collect();
            let focused_pane = if ids.contains(&g.focused_pane) { g.focused_pane.clone() } else { ids[0].clone() };
            Group { layout, tucked, focused_pane, ..g.clone() }
        })
        .collect();
    let active_group = if groups.iter().any(|g| g.id == w.active_group) { w.active_group.clone() } else { groups[0].id.clone() };
    let mut homes = BTreeMap::new();
    for saved in &w.sessions {
        let Some(id) = id_of.get(&saved.key) else { continue };
        // Workspaces saved before groups owned conversations have no group: place by pane, else the active group.
        let recorded: BTreeMap<String, String> = saved.group.iter().map(|g| (id.clone(), g.clone())).collect();
        homes.insert(id.clone(), home_of(&groups, &active_group, &recorded, id));
    }
    Restored { order: w.order.iter().filter_map(|k| id_of.get(k).cloned()).collect(), groups, active_group, homes }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: &str, s: Option<&str>) -> Layout {
        Layout::leaf(id, s.map(str::to_string))
    }
    fn split(id: &str, a: Layout, b: Layout) -> Layout {
        Layout::Split { id: id.into(), dir: Dir::Horizontal, a: Box::new(a), b: Box::new(b) }
    }
    fn group(id: &str, name: &str, layout: Layout, focused: &str) -> Group {
        Group { id: id.into(), name: name.into(), layout, focused_pane: focused.into(), tucked: vec![] }
    }
    fn ids(l: &Layout) -> Vec<String> {
        leaves(l).into_iter().map(|l| l.id).collect()
    }

    #[test]
    fn lists_leaves_in_order_and_finds_sessions() {
        let tree = split("s1", leaf("p1", Some("A")), split("s2", leaf("p2", None), leaf("p3", Some("B"))));
        assert_eq!(ids(&tree), ["p1", "p2", "p3"]);
        assert_eq!(pane_of_session(&tree, "B").as_deref(), Some("p3"));
        assert_eq!(pane_of_session(&tree, "Z"), None);
        assert_eq!(ids(&remove_leaf(&tree, "p2").unwrap()), ["p1", "p3"]);
        assert_eq!(remove_leaf(&leaf("only", None), "only"), None);
        let groups = [group("g1", "Grupa 1", leaf("x", None), "x"), group("g2", "Grupa 2", tree, "p1")];
        assert_eq!(group_of_session(&groups, "B").map(|g| g.id.as_str()), Some("g2"));
        assert!(group_of_session(&groups, "Z").is_none());
    }

    #[test]
    fn puts_a_pane_back_on_its_side_next_to_a_sibling_subtree() {
        let inner = Layout::Split { id: "s2".into(), dir: Dir::Vertical, a: Box::new(leaf("p2", Some("B"))), b: Box::new(leaf("p3", Some("C"))) };
        let root = split("s1", leaf("p1", Some("A")), inner);
        let place = tuck_of(&root, "p1").unwrap();
        assert_eq!(place, TuckPlace { split_id: "s1".into(), dir: Dir::Horizontal, side: Side::A, sibling: "s2".into() });
        let rest = remove_leaf(&root, "p1").unwrap();
        let t = TuckedPane { session_id: "A".into(), pane_id: "p1".into(), split_id: place.split_id, dir: place.dir, side: place.side, sibling: place.sibling };
        assert_eq!(untuck(&rest, &t, "p2"), root);
    }

    #[test]
    fn finds_a_place_next_to_the_fallback_pane_when_the_sibling_is_gone() {
        let t = TuckedPane { session_id: "A".into(), pane_id: "p1".into(), split_id: "s1".into(), dir: Dir::Vertical, side: Side::A, sibling: "gone".into() };
        let r = untuck(&leaf("p9", Some("Z")), &t, "p9");
        let Layout::Split { dir, a, b, .. } = r else { panic!() };
        assert_eq!(dir, Dir::Vertical);
        assert_eq!(a.id(), "p9");
        assert_eq!(*b, leaf("p1", Some("A")));
        assert!(tuck_of(&leaf("p1", Some("A")), "p1").is_none());
    }

    struct S {
        id: &'static str,
        sdk: Option<&'static str>,
        browser: bool,
    }
    fn sources(list: &[S]) -> Vec<SessionSource<'static>> {
        list.iter()
            .map(|s| SessionSource {
                id: s.id,
                sdk_session_id: s.sdk,
                cwd: Box::leak(format!("C:/{}", s.id).into_boxed_str()),
                title: s.id,
                permission_mode: "default",
                model: None,
                effort: None,
                browser_open: s.browser,
                team: None,
            })
            .collect()
    }
    fn base_groups() -> Vec<Group> {
        vec![group("g1", "Rad", split("s1", leaf("p1", Some("A")), leaf("p2", Some("B"))), "p2")]
    }
    fn ab() -> Vec<S> {
        vec![S { id: "A", sdk: Some("sdk-a"), browser: true }, S { id: "B", sdk: None, browser: false }]
    }
    fn order(o: &[&str]) -> Vec<String> {
        o.iter().map(|s| s.to_string()).collect()
    }
    fn round_trip(w: &SavedWorkspace) -> SavedWorkspace {
        parse_workspace(Some(&serde_json::to_string(w).unwrap())).unwrap()
    }

    #[test]
    fn round_trips_through_json() {
        let w = serialize_workspace(&base_groups(), "g1", &order(&["B", "A", "gone"]), &BTreeMap::new(), sources(&ab()));
        let saved = round_trip(&w);
        assert_eq!(saved.order, ["B", "A"]);
        let a = saved.sessions.iter().find(|s| s.key == "A").unwrap();
        assert_eq!((a.sdk_session_id.as_deref(), a.browser_open, a.cwd.as_str()), (Some("sdk-a"), true, "C:/A"));
    }

    #[test]
    fn remaps_reopened_sessions_and_empties_panes_of_the_ones_that_failed() {
        let saved = round_trip(&serialize_workspace(&base_groups(), "g1", &order(&["B", "A"]), &BTreeMap::new(), sources(&ab())));
        let r = restore_groups(&saved, &HashMap::from([("A".to_string(), "new-a".to_string())]));
        assert_eq!(leaves(&r.groups[0].layout).into_iter().map(|l| l.session_id).collect::<Vec<_>>(), [Some("new-a".to_string()), None]);
        assert_eq!(r.groups[0].focused_pane, "p2");
        assert_eq!(r.order, ["new-a"]);
        assert_eq!(r.active_group, "g1");
    }

    #[test]
    fn keeps_the_group_each_conversation_belongs_to() {
        let mut two = base_groups();
        two.push(group("g2", "Faks", leaf("q1", None), "q1"));
        let mut list = ab();
        list.push(S { id: "C", sdk: Some("sdk-c"), browser: false });
        let homes = BTreeMap::from([("C".to_string(), "g2".to_string())]);
        let saved = round_trip(&serialize_workspace(&two, "g1", &order(&["C", "B", "A"]), &homes, sources(&list)));
        assert_eq!(saved.sessions.iter().find(|s| s.key == "C").unwrap().group.as_deref(), Some("g2"));
        assert_eq!(saved.sessions.iter().find(|s| s.key == "A").unwrap().group.as_deref(), Some("g1"));
        let r = restore_groups(&saved, &HashMap::from([("A".into(), "a2".into()), ("C".into(), "c2".into())]));
        assert_eq!(r.homes, BTreeMap::from([("a2".to_string(), "g1".to_string()), ("c2".to_string(), "g2".to_string())]));
    }

    #[test]
    fn places_conversations_from_old_workspaces_by_pane() {
        let mut two = vec![group("g0", "Prva", leaf("z", None), "z")];
        two.extend(base_groups());
        let mut old = serialize_workspace(&two, "g0", &order(&["A", "B"]), &BTreeMap::new(), sources(&ab()));
        for s in &mut old.sessions {
            s.group = None;
        }
        let r = restore_groups(&round_trip(&old), &HashMap::from([("A".into(), "a2".into()), ("B".into(), "b2".into())]));
        assert_eq!(r.homes, BTreeMap::from([("a2".to_string(), "g1".to_string()), ("b2".to_string(), "g1".to_string())]));
        assert_eq!(home_of(&two, "g0", &BTreeMap::new(), "nowhere"), "g0");
        assert_eq!(home_of(&two, "g0", &BTreeMap::from([("x".into(), "deleted".into())]), "x"), "g0");
    }

    #[test]
    fn rejects_missing_corrupt_and_structurally_invalid_data() {
        let groups = serde_json::to_value(base_groups()).unwrap();
        assert!(parse_workspace(None).is_none());
        assert!(parse_workspace(Some("{not json")).is_none());
        assert!(parse_workspace(Some(&serde_json::json!({ "v": 2, "groups": groups, "activeGroup": "g1", "sessions": [] }).to_string())).is_none());
        let bad = serde_json::json!({ "v": 1, "activeGroup": "g", "groups": [{ "id": "g", "name": "x", "focusedPane": "p", "layout": { "kind": "split", "id": "s" } }], "sessions": [] });
        assert!(parse_workspace(Some(&bad.to_string())).is_none());
    }

    #[test]
    fn falls_back_when_the_saved_focus_or_active_group_no_longer_exists() {
        let mut w = serialize_workspace(&base_groups(), "g1", &[], &BTreeMap::new(), sources(&ab()));
        w.active_group = "nema".into();
        w.groups[0].focused_pane = "nema".into();
        let r = restore_groups(&round_trip(&w), &HashMap::new());
        assert_eq!(r.active_group, "g1");
        assert_eq!(r.groups[0].focused_pane, "p1");
    }
}
