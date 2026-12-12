//! The project's Obsidian Kanban board (`todo_<project>_go_brrr.md`) beside the conversation:
//! columns except the private `braindump`, cards moved by dragging or from a menu, and "Radi ovaj
//! task", which sends the card to the conversation and moves it to "in progress". The file is
//! reread before every change and written back in the plugin's own format (mymux_store::kanban).

use super::bridge::use_bridge_handler;
use super::common::{basename, Icon, Spinner};
use super::icons;
use crate::runtime::{agent, blocking, err_text, STORE};
use crate::state::reducer::InfoLevel;
use crate::storage;
use dioxus::prelude::*;
use mymux_core::{t, tv};
use mymux_store::kanban::{self, LaneView};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

const SETTINGS_KEY: &str = "mymux.kanban";

/// Kanban settings (`mymux.kanban`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KanbanSettings {
    /// Vault folder; empty: the vaults Obsidian knows.
    pub vault: String,
    /// Working folder (lower case) -> the board chosen for it by hand.
    pub boards: BTreeMap<String, String>,
}

pub static KANBAN_SETTINGS: GlobalSignal<KanbanSettings> =
    Signal::global(|| storage::get(SETTINGS_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());

pub fn save_settings(s: KanbanSettings) {
    storage::set_json(SETTINGS_KEY, &s);
    *KANBAN_SETTINGS.write() = s;
}

fn cwd_key(cwd: &str) -> String {
    cwd.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Vault folders to search: the one set in the settings, else those Obsidian knows.
pub fn vaults(setting: &str) -> Vec<PathBuf> {
    if setting.trim().is_empty() {
        kanban::obsidian_vaults().into_iter().filter(|p| p.is_dir()).collect()
    } else {
        vec![PathBuf::from(setting.trim())]
    }
}

/// Every board in the vaults.
fn all_boards(setting: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vaults(setting).iter().flat_map(|v| kanban::find_boards(v)).collect();
    out.sort();
    out.dedup();
    out
}

/// Card text as shown: wikilinks as their names, embeds and agents' `wip:` stamps shortened.
fn display_text(text: &str) -> String {
    static EMBED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!\[\[([^\]]+)\]\]").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]|]+)(?:\|([^\]]+))?\]\]").unwrap());
    let s = kanban::card_prompt_text(text);
    let s = EMBED.replace_all(&s, "[$1]");
    LINK.replace_all(&s, |c: &regex::Captures| c.get(2).unwrap_or_else(|| c.get(1).unwrap()).as_str().to_string()).into_owned()
}

fn is_in_progress(title: &str) -> bool {
    title.trim().eq_ignore_ascii_case("in progress")
}

/// What one drag carries: the column it came from and the card's verbatim text.
#[derive(Serialize, Deserialize)]
struct Dragged {
    from: String,
    raw: String,
}

#[component]
fn Lane(drop_key: String, lane: LaneView, titles: Vec<String>, busy: bool, on_move: EventHandler<(String, String, String)>, on_work: EventHandler<(String, String, String)>) -> Element {
    let to = lane.title.clone();
    use_bridge_handler(drop_key.clone(), move |m| {
        if let Some(d) = m["value"].as_str().and_then(|v| serde_json::from_str::<Dragged>(v).ok()) {
            if d.from != to {
                on_move.call((d.from, d.raw, to.clone()));
            }
        }
    });
    let n = lane.cards.len();
    rsx! {
        div { class: "w-56 shrink-0 flex flex-col min-h-0 rounded-lg bg-bg-elev border border-border", "data-drop": "kcard:{drop_key}",
            div { class: "h-8 shrink-0 flex items-center gap-2 px-2.5 text-[12px] font-medium border-b border-border",
                span { class: "truncate flex-1", "{lane.title}" }
                span { class: "text-[11px] text-fg-faint tabular-nums", "{n}" }
            }
            div { class: "flex-1 min-h-0 overflow-y-auto p-1.5 space-y-1.5",
                for (i, card) in lane.cards.iter().cloned().enumerate() {
                    div {
                        key: "{i}-{card.raw.len()}",
                        class: "group rounded-md border border-border bg-bg px-2 py-1.5 text-[12px] leading-snug cursor-grab hover:border-border-strong",
                        "data-drag-kind": "kcard",
                        "data-drag-value": serde_json::to_string(&Dragged { from: lane.title.clone(), raw: card.raw.clone() }).unwrap_or_default(),
                        "data-drag-label": display_text(&card.text).lines().next().unwrap_or("").chars().take(60).collect::<String>(),
                        div { class: if card.checked { "whitespace-pre-wrap break-words line-clamp-6 text-fg-faint line-through" } else { "whitespace-pre-wrap break-words line-clamp-6" }, title: "{card.text}",
                            {display_text(&card.text)}
                        }
                        div { class: "hidden group-hover:flex items-center gap-1 mt-1.5",
                            if !is_in_progress(&lane.title) {
                                button {
                                    class: "h-6 px-2 rounded-md bg-accent text-white text-[11.5px] flex items-center gap-1 disabled:opacity-40",
                                    disabled: busy,
                                    title: t("Pošalji karticu ovom razgovoru i premjesti je u \"in progress\""),
                                    onclick: {
                                        let (from, raw, text) = (lane.title.clone(), card.raw.clone(), card.text.clone());
                                        move |_| on_work.call((from.clone(), raw.clone(), text.clone()))
                                    },
                                    Icon { svg: icons::ZAP, size: 11 }
                                    {t("Radi ovaj task")}
                                }
                            }
                            select {
                                class: "h-6 min-w-0 flex-1 rounded-md border border-border bg-bg-elev text-[11.5px] text-fg-muted outline-none",
                                disabled: busy,
                                title: t("Premjesti u stupac"),
                                value: "",
                                onchange: {
                                    let (from, raw) = (lane.title.clone(), card.raw.clone());
                                    move |e: FormEvent| {
                                        let to = e.value();
                                        if !to.is_empty() {
                                            on_move.call((from.clone(), raw.clone(), to));
                                        }
                                    }
                                },
                                option { value: "", {t("Premjesti u…")} }
                                for title in titles.iter().filter(|x| **x != lane.title) {
                                    option { key: "{title}", value: "{title}", "{title}" }
                                }
                            }
                        }
                    }
                }
                if lane.cards.is_empty() {
                    div { class: "py-4 text-center text-[11.5px] text-fg-faint", {t("prazno")} }
                }
            }
        }
    }
}

#[component]
pub fn KanbanPanel(session_id: String, cwd: String) -> Element {
    let mut boards = use_signal(|| None::<Vec<PathBuf>>);
    let mut chosen = use_signal(|| None::<PathBuf>);
    let mut lanes = use_signal(|| None::<Result<Vec<LaneView>, String>>);
    let mut mtime = use_signal(|| 0i64);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut scan = use_signal(|| 0u32);

    // Find the boards and the one for this folder: chosen by hand, else matched by folder name.
    use_effect({
        let cwd = cwd.clone();
        move || {
            let _ = scan();
            let vault = KANBAN_SETTINGS.read().vault.clone();
            let remembered = KANBAN_SETTINGS.peek().boards.get(&cwd_key(&cwd)).cloned();
            let cwd = cwd.clone();
            spawn(async move {
                let list = blocking(move || all_boards(&vault)).await;
                let pick = remembered.map(PathBuf::from).filter(|p| p.is_file()).or_else(|| kanban::match_board(&cwd, &list));
                boards.set(Some(list));
                chosen.set(pick);
                mtime.set(0);
            });
        }
    });

    let reload = move || {
        let Some(path) = chosen.peek().clone() else { return };
        spawn(async move {
            // Only the shown columns leave the blocking task: braindump never reaches the UI.
            let r = blocking(move || kanban::read_board(&path).map(|(b, m)| (b.lanes(), m))).await;
            match r {
                Ok((l, m)) => {
                    mtime.set(m);
                    lanes.set(Some(Ok(l)));
                }
                Err(e) => lanes.set(Some(Err(err_text(&e)))),
            }
        });
    };

    // Follow the file: agents and Obsidian change it too.
    use_future(move || async move {
        loop {
            if let Some(path) = chosen.peek().clone() {
                let m = blocking(move || kanban::mtime_ms(&path)).await;
                if m != *mtime.peek() {
                    mtime.set(m);
                    reload();
                }
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
    });

    let do_move = move |(from, raw, to): (String, String, String)| {
        let Some(path) = chosen.peek().clone() else { return };
        busy.set(true);
        spawn(async move {
            let r = blocking(move || kanban::move_card_on_disk(&path, &from, &raw, &to)).await;
            busy.set(false);
            match r {
                Ok(()) => error.set(String::new()),
                Err(e) => error.set(tv("Kartica nije premještena: {error}", &[("error", &err_text(&e))])),
            }
            mtime.set(0);
        });
    };

    let do_work = {
        let sid = session_id.clone();
        move |(from, raw, text): (String, String, String)| {
            let Some(path) = chosen.peek().clone() else { return };
            let target = lanes.peek().as_ref().and_then(|l| l.as_ref().ok()).and_then(|l| l.iter().find(|x| is_in_progress(&x.title)).map(|x| x.title.clone()));
            let sid = sid.clone();
            busy.set(true);
            spawn(async move {
                let board = path.to_string_lossy().into_owned();
                if let Some(to) = target.clone() {
                    let (p, f, r) = (path.clone(), from.clone(), raw.clone());
                    if let Err(e) = blocking(move || kanban::move_card_on_disk(&p, &f, &r, &to)).await {
                        busy.set(false);
                        return error.set(tv("Kartica nije premještena: {error}", &[("error", &err_text(&e))]));
                    }
                }
                busy.set(false);
                mtime.set(0);
                let prompt = if target.is_some() {
                    tv("Radi ovaj task s Kanban ploče {board}:\n\n{task}\n\nKarticu sam već premjestio u \"in progress\" za ovaj razgovor.", &[("board", &board), ("task", &kanban::card_prompt_text(&text))])
                } else {
                    tv("Radi ovaj task s Kanban ploče {board}:\n\n{task}", &[("board", &board), ("task", &kanban::card_prompt_text(&text))])
                };
                let ended = STORE.peek().sessions.get(&sid).is_none_or(|s| s.meta.ended);
                if ended {
                    STORE.write().append_draft(&sid, &prompt);
                } else if let Err(e) = agent().send(&sid, &prompt, vec![], false) {
                    STORE.write().add_info(&sid, tv("Poruka nije poslana: {error}", &[("error", &err_text(&e))]), InfoLevel::Error);
                }
            });
        }
    };

    let pick_board = {
        let cwd = cwd.clone();
        move |e: FormEvent| {
            let v = e.value();
            let mut s = KANBAN_SETTINGS.peek().clone();
            if v.is_empty() {
                s.boards.remove(&cwd_key(&cwd));
            } else {
                s.boards.insert(cwd_key(&cwd), v.clone());
            }
            save_settings(s);
            lanes.set(None);
        }
    };

    let vault_setting = KANBAN_SETTINGS.read().vault.clone();
    let remembered = KANBAN_SETTINGS.read().boards.get(&cwd_key(&cwd)).cloned().unwrap_or_default();
    let list = boards();
    let current = chosen();
    let base = vaults(&vault_setting);
    let rel = move |p: &PathBuf| base.iter().find_map(|v| p.strip_prefix(v).ok()).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned());
    let titles: Vec<String> = lanes.read().as_ref().and_then(|l| l.as_ref().ok()).map(|l| l.iter().map(|x| x.title.clone()).collect()).unwrap_or_default();

    rsx! {
        div { class: "flex-1 min-h-0 flex flex-col bg-bg",
            div { class: "h-9 shrink-0 flex items-center gap-2 px-2 border-b border-border text-[12px] min-w-0",
                Icon { svg: super::side_panel::KANBAN_ICON, size: 14, class: "text-accent" }
                if let Some(list) = list.clone() {
                    select {
                        class: "h-7 min-w-0 flex-1 rounded-md border border-border bg-bg-elev px-1.5 text-[12px] outline-none",
                        value: "{remembered}",
                        title: current.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                        onchange: pick_board,
                        option { value: "", {match &current { Some(p) if remembered.is_empty() => tv("Automatski: {name}", &[("name", &basename(&p.to_string_lossy()))]), _ => t("Automatski (po imenu mape)") }} }
                        for p in list.iter() {
                            option { key: "{p.display()}", value: "{p.display()}", {rel(p)} }
                        }
                    }
                } else {
                    Spinner {}
                    span { class: "text-fg-faint", {t("Tražim ploče…")} }
                }
                button {
                    class: "w-7 h-7 shrink-0 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2",
                    title: t("Ponovno potraži ploče"),
                    onclick: move |_| scan += 1,
                    Icon { svg: icons::REFRESH_CW, size: 13 }
                }
            }
            if !error.read().is_empty() {
                div { class: "shrink-0 px-3 py-1.5 border-b border-border text-[12px] text-danger", "{error}" }
            }
            match (list.as_ref(), current.as_ref(), lanes.read().clone()) {
                (None, _, _) => rsx! { div { class: "flex-1" } },
                (Some(l), None, _) => rsx! {
                    div { class: "flex-1 flex flex-col items-center justify-center gap-2 px-6 text-center text-[12.5px] text-fg-faint",
                        if l.is_empty() {
                            span { {t("Nije pronađena nijedna ploča todo_<projekt>_go_brrr.md.")} }
                            span { {t("Postavi mapu Obsidian vaulta u Postavke → Obsidian.")} }
                        } else {
                            span { {tv("Nijedna ploča ne odgovara mapi {folder}.", &[("folder", &basename(&cwd))])} }
                            span { {t("Odaberi je gore; izbor se pamti za ovu mapu.")} }
                        }
                    }
                },
                (_, Some(_), None) => rsx! { div { class: "flex-1 flex items-center justify-center", Spinner {} } },
                (_, Some(_), Some(Err(e))) => rsx! { div { class: "p-4 text-[12.5px] text-danger", "{e}" } },
                (_, Some(_), Some(Ok(cols))) => rsx! {
                    div { class: "flex-1 min-h-0 flex gap-2 p-2 overflow-x-auto",
                        for (i, lane) in cols.into_iter().enumerate() {
                            Lane {
                                key: "{lane.title}",
                                drop_key: format!("kanban:{session_id}:{i}"),
                                lane,
                                titles: titles.clone(),
                                busy: busy(),
                                on_move: do_move,
                                on_work: do_work.clone(),
                            }
                        }
                    }
                },
            }
        }
    }
}

/// The "Obsidian" page of the settings: the vault and the boards remembered per folder.
#[component]
pub fn ObsidianSettings() -> Element {
    let s = KANBAN_SETTINGS.read().clone();
    let detected = use_resource(|| async { blocking(kanban::obsidian_vaults).await });
    let input = "flex-1 bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong font-mono";
    let button = "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2";
    let set_vault = |v: String| {
        let mut s = KANBAN_SETTINGS.peek().clone();
        s.vault = v;
        save_settings(s);
    };
    rsx! {
        div { class: "divide-y divide-border",
            div { class: "py-2.5",
                div { class: "text-[13px]", {t("Obsidian vault")} }
                div { class: "text-[11.5px] text-fg-faint mt-0.5 mb-1.5",
                    {t("Mapa u kojoj se traže ploče todo_<projekt>_go_brrr.md. Prazno: vaultovi koje Obsidian zna.")}
                }
                div { class: "flex gap-2",
                    input { class: input, value: "{s.vault}", placeholder: t("automatski"), onchange: move |e| set_vault(e.value()) }
                    button {
                        class: button,
                        onclick: move |_| {
                            spawn(async move {
                                if let Some(dir) = crate::platform::pick_folder().await {
                                    set_vault(dir);
                                }
                            });
                        },
                        Icon { svg: icons::FOLDER_OPEN, size: 14 }
                    }
                }
                if let Some(list) = detected.read().as_ref() {
                    div { class: "text-[11.5px] text-fg-faint mt-1.5",
                        if list.is_empty() {
                            {t("Obsidian nema zapisanih vaultova (%APPDATA%\\obsidian\\obsidian.json).")}
                        } else {
                            {tv("Pronađeno: {list}", &[("list", &list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; "))])}
                        }
                    }
                }
            }
            div { class: "py-2.5",
                div { class: "text-[13px] mb-1", {t("Ploče odabrane ručno")} }
                if s.boards.is_empty() {
                    div { class: "text-[11.5px] text-fg-faint", {t("Nijedna: ploča se bira po imenu mape projekta.")} }
                }
                for (cwd, board) in s.boards.clone() {
                    div { key: "{cwd}", class: "flex items-center gap-2 py-1 text-[12px]",
                        span { class: "font-mono truncate flex-1", title: "{cwd}", "{cwd}" }
                        span { class: "truncate flex-1 text-fg-muted", title: "{board}", {basename(&board)} }
                        button {
                            class: "w-6 h-6 rounded-md flex items-center justify-center text-fg-muted hover:text-danger hover:bg-bg-elev2",
                            title: t("Zaboravi izbor"),
                            onclick: move |_| {
                                let mut s = KANBAN_SETTINGS.peek().clone();
                                s.boards.remove(&cwd);
                                save_settings(s);
                            },
                            Icon { svg: icons::X, size: 12 }
                        }
                    }
                }
            }
            div { class: "py-2.5 text-[11.5px] text-fg-faint", {t("Stupac braindump je privatan: mymux ga nikad ne prikazuje, ne šalje ni ne mijenja.")} }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_wikilinks_by_name() {
        assert_eq!(display_text("[[dokumenti]] i [[a/b|alias]] ![[Pasted image 1.png]] `wip: session_1`"), "dokumenti i alias [Pasted image 1.png]");
    }
}
