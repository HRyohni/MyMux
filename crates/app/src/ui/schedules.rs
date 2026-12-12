//! Scheduled prompts: the scheduler that runs them while mymux runs (the window may sit in the tray),
//! and their page in the settings. Runs open in the group "Zakazano" so they are easy to find; runs
//! missed while the app was closed are reported at the next start, or run once if the schedule says so.

use super::common::Icon;
use super::icons;
use crate::actions::{open_session, session_defaults};
use crate::runtime::{agent, blocking, err_text, format_short_date, SETTINGS, STORE};
use crate::state::reducer::{nid, now_ms};
use crate::state::schedule::{next_after, parse, runs_between, Schedule, ScheduleState, Spec};
use crate::state::store::{fallback_models, Place, PERMISSION_MODES};
use crate::storage;
use anyhow::{anyhow, Result};
use chrono::{Local, NaiveDateTime, TimeZone};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use mymux_core::types::CreateSessionOptions;
use mymux_core::{t, tv};
use std::time::Duration;

const LIST_KEY: &str = "mymux.schedules";
const STATE_KEY: &str = "mymux.schedulesState";
/// Name of the group scheduled runs open in.
const GROUP: &str = "Zakazano";

pub static SCHEDULES: GlobalSignal<Vec<Schedule>> = Signal::global(|| storage::get(LIST_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
pub static SCHEDULE_STATE: GlobalSignal<ScheduleState> =
    Signal::global(|| storage::get(STATE_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());

fn save_list(list: Vec<Schedule>) {
    storage::set_json(LIST_KEY, &list);
    *SCHEDULES.write() = list;
}

fn save_state(f: impl FnOnce(&mut ScheduleState)) {
    let mut s = SCHEDULE_STATE.peek().clone();
    f(&mut s);
    storage::set_json(STATE_KEY, &s);
    *SCHEDULE_STATE.write() = s;
}

fn local(ms: i64) -> NaiveDateTime {
    Local.timestamp_millis_opt(ms).single().map(|d| d.naive_local()).unwrap_or_default()
}

fn to_ms(t: NaiveDateTime) -> i64 {
    // A time in a DST gap does not exist: take the moment an hour later.
    Local.from_local_datetime(&t).earliest().or_else(|| Local.from_local_datetime(&(t + chrono::Duration::hours(1))).earliest()).map(|d| d.timestamp_millis()).unwrap_or(0)
}

/// Where "every N minutes" counts from: the last run, else when the schedule was made.
fn anchor(s: &Schedule, state: &ScheduleState) -> NaiveDateTime {
    local(state.last_run.get(&s.id).copied().unwrap_or(s.created_at))
}

/// The next run of a schedule after now (unix ms).
pub fn next_run(s: &Schedule, state: &ScheduleState) -> Option<i64> {
    let spec = parse(&s.when).ok()?;
    next_after(&spec, local(now_ms()), anchor(s, state)).map(to_ms)
}

/// The pane scheduled runs open in: the focused pane of the group "Zakazano", made if missing,
/// without leaving the group the user is looking at.
fn scheduled_pane() -> String {
    let mut st = STORE.write();
    let name = t(GROUP);
    if let Some(g) = st.groups.iter().find(|g| g.name == name || g.name == GROUP) {
        return g.focused_pane.clone();
    }
    let prev = st.active_group.clone();
    st.add_group();
    let id = st.active_group.clone();
    st.rename_group(&id, &name);
    let pane = st.active().focused_pane.clone();
    st.switch_group(&prev);
    pane
}

/// Runs a schedule now: its prompt goes to the named conversation (open, or resumed from its
/// transcript), else to a new one. Returns the session it went to.
pub async fn run_schedule(s: Schedule) -> Result<String> {
    if s.prompt.trim().is_empty() {
        return Err(anyhow!(t("Prompt je prazan")));
    }
    let cwd = if s.cwd.trim().is_empty() { std::env::var("USERPROFILE").unwrap_or_default() } else { s.cwd.trim().to_string() };
    let target = s.target.trim().to_string();
    let open = (!target.is_empty())
        .then(|| STORE.peek().sessions.values().find(|x| x.meta.title.eq_ignore_ascii_case(&target) && !x.meta.ended).map(|x| x.meta.id.clone()))
        .flatten();
    let sid = match open {
        Some(id) => id,
        None => {
            let resume = if target.is_empty() {
                None
            } else {
                let (c, want) = (cwd.clone(), target.to_lowercase());
                blocking(move || {
                    mymux_store::transcripts::list_sessions(Some(&c), 300)
                        .into_iter()
                        .find(|x| x.custom_title.as_deref().unwrap_or(&x.summary).trim().to_lowercase() == want)
                        .map(|x| x.session_id)
                })
                .await
            };
            let defaults = session_defaults(&cwd);
            let opts = CreateSessionOptions {
                cwd: cwd.clone(),
                title: Some(if target.is_empty() { s.name.clone() } else { target.clone() }).filter(|x| !x.trim().is_empty()),
                resume,
                permission_mode: Some(s.mode.clone()).filter(|m| !m.is_empty()).or(defaults.permission_mode),
                model: Some(s.model.clone()).filter(|m| !m.is_empty()).or(defaults.model),
                effort: defaults.effort,
                ..Default::default()
            };
            let pane = scheduled_pane();
            let meta = open_session(Place::Pane(pane), opts, false).await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            meta.id
        }
    };
    agent().send(&sid, &s.prompt, vec![], false)?;
    Ok(sid)
}

/// Runs one schedule and records the outcome.
fn fire(s: Schedule) {
    let at = now_ms();
    save_state(|st| {
        st.last_run.insert(s.id.clone(), at);
        st.missed.remove(&s.id);
    });
    // Not tied to the component that asked (the settings may close meanwhile).
    spawn_forever(async move {
        let name = s.name.clone();
        match run_schedule(s.clone()).await {
            Ok(sid) => {
                save_state(|st| {
                    st.last_error.remove(&s.id);
                });
                crate::platform::toast(&tv("Zakazani prompt \"{name}\" je pokrenut", &[("name", &name)]), Some(sid));
            }
            Err(e) => {
                let msg = err_text(&e);
                save_state(|st| {
                    st.last_error.insert(s.id.clone(), msg.clone());
                });
                crate::platform::toast(&tv("Zakazani prompt \"{name}\" nije pokrenut: {error}", &[("name", &name), ("error", &msg)]), None);
            }
        }
    });
}

/// The scheduler, for the life of the app: first the runs missed while it was closed, then a look every 15 seconds.
pub async fn run_scheduler() {
    // Let the workspace come back first, so a run finds the conversations it targets.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let now = local(now_ms());
    let seen = SCHEDULE_STATE.peek().last_seen;
    if seen > 0 {
        let list = SCHEDULES.peek().clone();
        for s in list.into_iter().filter(|s| s.enabled) {
            let Ok(spec) = parse(&s.when) else { continue };
            let state = SCHEDULE_STATE.peek().clone();
            let from = local(seen.max(state.last_run.get(&s.id).copied().unwrap_or(0)).max(s.created_at));
            if let Some((first, n)) = runs_between(&spec, from, now, anchor(&s, &state)) {
                if s.catch_up {
                    fire(s);
                } else {
                    save_state(|st| {
                        st.missed.insert(s.id.clone(), (to_ms(first), n));
                    });
                    crate::platform::toast(&tv("Propušteno dok je mymux bio zatvoren: \"{name}\" ({n}×, prvi put {when})", &[("name", &s.name), ("n", &n), ("when", &format_short_date(to_ms(first)))]), None);
                }
            }
        }
    }
    let mut cursor = now;
    let mut last_save = 0i64;
    loop {
        let now_ms = now_ms();
        let now = local(now_ms);
        let list = SCHEDULES.peek().clone();
        for s in list.into_iter().filter(|s| s.enabled) {
            let Ok(spec) = parse(&s.when) else { continue };
            let state = SCHEDULE_STATE.peek().clone();
            // A schedule made after the last look counts from its creation.
            let from = cursor.max(local(s.created_at));
            let due = match spec {
                Spec::Every(_) => next_after(&spec, from, anchor(&s, &state)),
                Spec::Cron(_) => next_after(&spec, from, from),
            };
            if due.is_some_and(|d| d <= now) {
                fire(s);
            }
        }
        cursor = now;
        if now_ms - last_save > 60_000 {
            last_save = now_ms;
            save_state(|st| st.last_seen = now_ms);
        }
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

const INPUT: &str = "w-full bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong";
const BUTTON: &str = "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2 disabled:opacity-40";

#[component]
fn Field(label: String, hint: Option<String>, children: Element) -> Element {
    rsx! {
        label { class: "block",
            div { class: "text-[12px] text-fg-muted mb-1", "{label}" }
            {children}
            if let Some(h) = hint {
                div { class: "text-[11px] text-fg-faint mt-0.5", "{h}" }
            }
        }
    }
}

#[component]
fn Editor(initial: Schedule, on_done: EventHandler<()>) -> Element {
    let mut s = use_signal(|| initial.clone());
    let cur = s();
    let parsed = parse(&cur.when);
    let preview = match &parsed {
        Ok(_) => next_run(&cur, &SCHEDULE_STATE.peek()).map(|ms| tv("Sljedeće pokretanje: {when}", &[("when", &format_short_date(ms))])).unwrap_or_default(),
        Err(_) if cur.when.trim().is_empty() => String::new(),
        Err(_) => t("Ne razumijem ovaj raspored."),
    };
    let models = STORE.read().models.clone();
    let models: Vec<_> = (if models.is_empty() { fallback_models() } else { models }).into_iter().filter(|m| m.value != "default").collect();
    let titles: Vec<String> = STORE.read().sessions.values().map(|x| x.meta.title.clone()).filter(|x| x != "Novi razgovor").collect();
    let valid = parsed.is_ok() && !cur.name.trim().is_empty() && !cur.prompt.trim().is_empty();
    rsx! {
        div { class: "rounded-xl border border-border-strong bg-bg p-3 space-y-3",
            div { class: "grid grid-cols-2 gap-3",
                Field { label: t("Naziv"),
                    input { class: INPUT, value: "{cur.name}", placeholder: t("npr. Dnevni pregled"), oninput: move |e| s.write().name = e.value() }
                }
                Field { label: t("Kada"), hint: Some(if preview.is_empty() { t("npr. radnim danom u 17:00, svaki dan u 9:00, svakih 30 minuta, mon,wed at 8:00 ili cron */15 9-17 * * 1-5") } else { preview.clone() }),
                    input { class: if parsed.is_err() && !cur.when.trim().is_empty() { format!("{INPUT} border-danger") } else { INPUT.to_string() }, value: "{cur.when}", oninput: move |e| s.write().when = e.value() }
                }
            }
            Field { label: t("Radna mapa"),
                div { class: "flex gap-2",
                    input { class: INPUT, value: "{cur.cwd}", placeholder: "C:\\projekti\\…", oninput: move |e| s.write().cwd = e.value() }
                    button {
                        class: BUTTON,
                        onclick: move |_| {
                            spawn(async move {
                                if let Some(dir) = crate::platform::pick_folder().await {
                                    s.write().cwd = dir;
                                }
                            });
                        },
                        Icon { svg: icons::FOLDER_OPEN, size: 14 }
                    }
                }
            }
            Field { label: t("Prompt"),
                textarea { class: "{INPUT} h-24 resize-y font-mono text-[12.5px]", value: "{cur.prompt}", oninput: move |e| s.write().prompt = e.value() }
            }
            div { class: "grid grid-cols-3 gap-3",
                Field { label: t("Razgovor"), hint: Some(t("Prazno: novi razgovor. Inače naslov postojećeg (otvorenog ili spremljenog u toj mapi).")),
                    input { class: INPUT, value: "{cur.target}", list: "schedule-titles", placeholder: t("novi razgovor"), oninput: move |e| s.write().target = e.value() }
                    datalist { id: "schedule-titles",
                        for title in titles {
                            option { key: "{title}", value: "{title}" }
                        }
                    }
                }
                Field { label: t("Model"),
                    select { class: INPUT, value: "{cur.model}", onchange: move |e| s.write().model = e.value(),
                        option { value: "", {t("Zadani")} }
                        for m in models.iter() {
                            option { key: "{m.value}", value: "{m.value}", "{m.label}" }
                        }
                    }
                }
                Field { label: t("Način odobravanja"),
                    select { class: INPUT, value: "{cur.mode}", onchange: move |e| s.write().mode = e.value(),
                        for m in PERMISSION_MODES {
                            option { key: "{m.value}", value: m.value, {t(m.label)} }
                        }
                    }
                }
            }
            label { class: "flex items-center gap-2 text-[12.5px]",
                input { r#type: "checkbox", class: "accent-accent w-4 h-4", checked: cur.catch_up, onchange: move |e| s.write().catch_up = e.checked() }
                {t("Ako je mymux bio zatvoren u vrijeme pokretanja, pokreni jednom pri sljedećem pokretanju (inače se samo javi)")}
            }
            div { class: "flex justify-end gap-2",
                button { class: BUTTON, onclick: move |_| on_done.call(()), {t("Odustani")} }
                button {
                    class: "px-3 py-1.5 rounded-lg bg-accent text-white text-[12.5px] disabled:opacity-40",
                    disabled: !valid,
                    onclick: move |_| {
                        let mut item = s();
                        if item.id.is_empty() {
                            item.id = nid();
                            item.created_at = now_ms();
                        }
                        let mut list = SCHEDULES.peek().clone();
                        match list.iter_mut().find(|x| x.id == item.id) {
                            Some(x) => *x = item,
                            None => list.push(item),
                        }
                        save_list(list);
                        on_done.call(());
                    },
                    {t("Spremi")}
                }
            }
        }
    }
}

/// The "Zakazano" page of the settings.
#[component]
pub fn SchedulesSettings() -> Element {
    let mut editing = use_signal(|| None::<Schedule>);
    let list = SCHEDULES.read().clone();
    let state = SCHEDULE_STATE.read().clone();
    // The next-run times move with the clock.
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            tick += 1;
        }
    });
    let _ = tick();
    rsx! {
        div { class: "space-y-3 py-2",
            div { class: "text-[12px] text-fg-faint",
                {t("Prompti koji se šalju sami dok mymux radi (i kad je samo u traci). Pokretanja se otvaraju u grupi \"Zakazano\".")}
            }
            for s in list.iter().cloned() {
                if editing().is_some_and(|e| e.id == s.id) {
                    Editor { key: "{s.id}-edit", initial: s.clone(), on_done: move |_| editing.set(None) }
                } else {
                    {
                        let next = s.enabled.then(|| next_run(&s, &state)).flatten();
                        let bad = parse(&s.when).is_err();
                        let last = state.last_run.get(&s.id).copied();
                        let missed = state.missed.get(&s.id).copied();
                        let error = state.last_error.get(&s.id).cloned();
                        let (s1, s2, s3, s4) = (s.clone(), s.clone(), s.clone(), s.clone());
                        rsx! {
                            div { key: "{s.id}", class: "rounded-xl border border-border px-3 py-2 flex items-start gap-3",
                                input {
                                    r#type: "checkbox",
                                    class: "accent-accent w-4 h-4 mt-0.5",
                                    title: t("Uključeno"),
                                    checked: s.enabled,
                                    onchange: move |e| {
                                        let mut list = SCHEDULES.peek().clone();
                                        if let Some(x) = list.iter_mut().find(|x| x.id == s1.id) {
                                            x.enabled = e.checked();
                                        }
                                        save_list(list);
                                    },
                                }
                                div { class: "flex-1 min-w-0",
                                    div { class: "flex items-center gap-2 text-[13px]",
                                        span { class: if s.enabled { "truncate" } else { "truncate text-fg-faint" }, "{s.name}" }
                                        span { class: if bad { "text-[11.5px] text-danger" } else { "text-[11.5px] text-fg-faint" }, "{s.when}" }
                                    }
                                    div { class: "text-[11.5px] text-fg-faint truncate", title: "{s.prompt}",
                                        {format!("{} · {}", if s.target.trim().is_empty() { t("novi razgovor") } else { s.target.clone() }, s.cwd)}
                                    }
                                    div { class: "flex flex-wrap gap-x-3 text-[11.5px] text-fg-muted mt-0.5",
                                        span { {tv("Zadnje: {when}", &[("when", &last.map(format_short_date).unwrap_or_else(|| t("nikad")))])} }
                                        if let Some(n) = next {
                                            span { {tv("Sljedeće: {when}", &[("when", &format_short_date(n))])} }
                                        }
                                        if let Some((first, n)) = missed {
                                            span { class: "text-warn", {tv("Propušteno {n}× (prvi put {when})", &[("n", &n), ("when", &format_short_date(first))])} }
                                        }
                                    }
                                    if let Some(e) = error {
                                        div { class: "text-[11.5px] text-danger truncate", title: "{e}", "{e}" }
                                    }
                                }
                                button { class: BUTTON, title: t("Pokreni sada"), onclick: move |_| fire(s2.clone()),
                                    {t("Pokreni sada")}
                                }
                                button { class: "w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2", title: t("Uredi"), onclick: move |_| editing.set(Some(s3.clone())),
                                    Icon { svg: icons::PENCIL, size: 14 }
                                }
                                button {
                                    class: "w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-danger hover:bg-bg-elev2",
                                    title: t("Obriši"),
                                    onclick: move |_| {
                                        let list: Vec<Schedule> = SCHEDULES.peek().iter().filter(|x| x.id != s4.id).cloned().collect();
                                        save_list(list);
                                    },
                                    Icon { svg: icons::TRASH_2, size: 14 }
                                }
                            }
                        }
                    }
                }
            }
            if list.is_empty() && editing().is_none() {
                div { class: "py-6 text-center text-[13px] text-fg-faint", {t("Još nema zakazanih prompta.")} }
            }
            if editing().is_some_and(|e| e.id.is_empty()) {
                Editor { initial: editing().unwrap(), on_done: move |_| editing.set(None) }
            } else if editing().is_none() {
                button {
                    class: BUTTON,
                    onclick: move |_| {
                        let cwd = {
                            let st = STORE.peek();
                            st.focused_session().and_then(|id| st.sessions.get(&id).map(|s| s.meta.cwd.clone())).unwrap_or_default()
                        };
                        editing.set(Some(Schedule { cwd, mode: SETTINGS.peek().default_mode.clone(), ..Default::default() }));
                    },
                    {t("Novi zakazani prompt")}
                }
            }
        }
    }
}
