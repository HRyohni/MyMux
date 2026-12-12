//! "Nova aplikacija": the dialog that picks the project folder and starts the flow, and the
//! stepper (1 Ideja → 2 Arhitektura → 3 UI maketa → 4 Izrada) on top of such a conversation.

use super::common::{Icon, Modal};
use super::icons;
use crate::actions::{new_app, send_step, show_in_panel};
use crate::runtime::{blocking, err_text};
use crate::state::new_app::{done_steps, hide, next_step, project_dir, project_for, STEPS};
use crate::storage;
use dioxus::prelude::*;
use mymux_core::{t, tv};

/// Whether the "Nova aplikacija" dialog is open.
pub static NEW_APP_OPEN: GlobalSignal<bool> = Signal::global(|| false);

const PARENT_KEY: &str = "mymux.newApp.parent";

#[component]
pub fn NewAppModal() -> Element {
    let mut parent = use_signal(|| {
        storage::get(PARENT_KEY)
            .filter(|p| !p.is_empty())
            .or_else(|| dirs::home_dir().map(|h| h.join("projects").to_string_lossy().into_owned()))
            .unwrap_or_default()
    });
    let mut name = use_signal(String::new);
    let mut idea = use_signal(String::new);
    let mut git = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let target = project_dir(&parent.read(), &name.read());
    let exists = target.as_ref().is_some_and(|d| d.exists());
    let close = move |_| *NEW_APP_OPEN.write() = false;
    let start = move |_| {
        let Some(dir) = project_dir(&parent.peek(), &name.peek()) else { return };
        if busy() {
            return;
        }
        busy.set(true);
        storage::set(PARENT_KEY, parent.peek().trim());
        let (g, i) = (git(), idea.peek().clone());
        spawn(async move {
            match new_app(dir, g, i).await {
                Ok(_) => *NEW_APP_OPEN.write() = false,
                Err(e) => error.set(format!("{}: {}", t("Aplikacija nije pokrenuta"), err_text(&e))),
            }
            busy.set(false);
        });
    };
    let input = "w-full bg-bg border border-border rounded-lg px-3 py-2 text-[13px] outline-none focus:border-border-strong";
    let label = "block text-[11px] font-medium text-fg-muted uppercase tracking-wider mb-1";
    rsx! {
        Modal { title: t("Nova aplikacija"), on_close: close, width: "max-w-lg",
            div { class: "p-4 space-y-3.5",
                div { class: "flex items-center gap-1.5 text-[12px] text-fg-muted",
                    for (i, s) in STEPS.iter().enumerate() {
                        if i > 0 { Icon { svg: icons::CHEVRON_RIGHT, size: 12, class: "text-fg-faint" } }
                        span { class: "px-2 py-0.5 rounded-full border border-border bg-bg", "{i + 1} {s.label()}" }
                    }
                }
                div {
                    label { class: label, {t("Mapa projekata")} }
                    div { class: "flex gap-2",
                        input { class: "{input} font-mono", value: "{parent}", spellcheck: false, oninput: move |e| parent.set(e.value()) }
                        button {
                            class: "px-3 rounded-lg border border-border bg-bg hover:bg-bg-elev2 text-fg-muted hover:text-fg flex items-center gap-1.5 text-[13px]",
                            onclick: move |_| {
                                spawn(async move {
                                    if let Some(dir) = crate::platform::pick_folder().await {
                                        parent.set(dir);
                                    }
                                });
                            },
                            Icon { svg: icons::FOLDER_OPEN, size: 14 }
                            {t("Odaberi")}
                        }
                    }
                }
                div {
                    label { class: label, {t("Naziv (nova podmapa; prazno = ova mapa)")} }
                    input {
                        class: "{input} font-mono",
                        value: "{name}",
                        spellcheck: false,
                        placeholder: "moja-aplikacija",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| name.set(e.value()),
                    }
                    div { class: "mt-1 text-[11.5px] text-fg-faint font-mono truncate",
                        match &target {
                            Some(d) => format!("{} {}", d.display(), if exists { t("(postoji)") } else { t("(nova)") }),
                            None => t("Neispravan naziv mape"),
                        }
                    }
                }
                div {
                    label { class: label, {t("Ideja u jednoj rečenici (neobavezno)")} }
                    textarea {
                        class: "{input} min-h-16 resize-none",
                        value: "{idea}",
                        placeholder: t("npr. aplikacija za očitanje brojila na terenu"),
                        oninput: move |e| idea.set(e.value()),
                    }
                }
                label { class: "flex items-center gap-2 text-[13px] cursor-pointer select-none",
                    input { r#type: "checkbox", checked: git(), onchange: move |e| git.set(e.checked()) }
                    {t("Napravi git repozitorij (git init), ako ga nema")}
                }
                if !error.read().is_empty() {
                    div { class: "text-[12.5px] text-danger", "{error}" }
                }
                div { class: "flex justify-end gap-2 pt-1",
                    button { class: "px-3 py-1.5 rounded-lg border border-border bg-bg text-[13px] hover:bg-bg-elev2", onclick: move |_| *NEW_APP_OPEN.write() = false, {t("Odustani")} }
                    button {
                        class: "px-3 py-1.5 rounded-lg bg-accent text-black text-[13px] font-medium hover:brightness-110 disabled:opacity-40 flex items-center gap-1.5",
                        disabled: target.is_none() || busy(),
                        onclick: start,
                        Icon { svg: icons::ROCKET, size: 14 }
                        {t("Kreni: 1 Ideja")}
                    }
                }
            }
        }
    }
}

/// The four steps on top of a conversation in an app folder, each with the button that runs it
/// and, where the step made something to look at, one that opens it in the browser panel.
/// Re-checks the files whenever Claude finishes a turn.
#[component]
pub fn AppStepper(session_id: String, cwd: String, running: bool, ended: bool) -> Element {
    let mut refresh = use_signal(|| 0u32);
    // Re-read when a turn starts or ends (`running`), the folder changes, or on refresh.
    let folder = cwd.clone();
    let state = use_resource(use_reactive!(|(folder, running)| {
        let cwd = folder;
        let _ = (running, refresh());
        async move {
            blocking(move || {
                let p = project_for(&cwd)?;
                Some(done_steps(std::path::Path::new(&cwd), p.build_started))
            })
            .await
        }
    }));
    let Some(Some(done)) = *state.read() else { return rsx! {} };
    let next = next_step(&done);
    rsx! {
        div { class: "shrink-0 flex items-center gap-1 px-3 py-1 border-b border-border bg-bg-elev text-[12px] overflow-x-auto",
            Icon { svg: icons::ROCKET, size: 13, class: "text-accent shrink-0 mr-1" }
            for (i, step) in STEPS.iter().copied().enumerate() {
                if i > 0 { Icon { svg: icons::CHEVRON_RIGHT, size: 12, class: "text-fg-faint shrink-0" } }
                {
                    let is_done = done[i];
                    let is_next = next == Some(step);
                    let chip = if is_done {
                        "shrink-0 flex items-center gap-1 px-2 py-0.5 rounded-full border border-ok/40 text-ok hover:bg-bg-elev2 disabled:opacity-50"
                    } else if is_next {
                        "shrink-0 flex items-center gap-1 px-2 py-0.5 rounded-full border border-accent bg-accent-soft/60 text-fg font-medium hover:brightness-110 disabled:opacity-50"
                    } else {
                        "shrink-0 flex items-center gap-1 px-2 py-0.5 rounded-full border border-border text-fg-muted hover:text-fg hover:bg-bg-elev2 disabled:opacity-50"
                    };
                    let tip = if is_done { tv("{step}: gotovo. Klik ponovno pokreće korak.", &[("step", &step.label())]) } else { tv("Pokreni korak: {step}", &[("step", &step.label())]) };
                    let sid = session_id.clone();
                    let (sid2, cwd2) = (session_id.clone(), cwd.clone());
                    rsx! {
                        button {
                            key: "{i}",
                            class: chip,
                            title: tip,
                            disabled: running || ended,
                            "data-step": "{i + 1}",
                            onclick: move |_| send_step(&sid, step, ""),
                            if is_done { Icon { svg: icons::CHECK, size: 12 } } else { span { class: "tabular-nums", "{i + 1}" } }
                            {step.label()}
                        }
                        if let (Some(file), true) = (step.viewable(), is_done) {
                            button {
                                class: "shrink-0 flex items-center gap-1 px-1.5 py-0.5 rounded-md text-fg-muted hover:text-fg hover:bg-bg-elev2",
                                title: tv("Otvori {file} u browser panelu", &[("file", &file)]),
                                onclick: move |_| show_in_panel(&sid2, &cwd2, file),
                                Icon { svg: icons::EXTERNAL_LINK, size: 12 }
                                {t("Otvori")}
                            }
                        }
                    }
                }
            }
            span { class: "flex-1" }
            button {
                class: "shrink-0 w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev2",
                title: t("Osvježi korake"),
                onclick: move |_| refresh += 1,
                Icon { svg: icons::ROTATE_CCW, size: 12 }
            }
            button {
                class: "shrink-0 w-6 h-6 rounded-md flex items-center justify-center text-fg-faint hover:text-fg hover:bg-bg-elev2",
                title: t("Sakrij korake aplikacije za ovu mapu"),
                onclick: {
                    let cwd = cwd.clone();
                    move |_| {
                        hide(&cwd);
                        refresh += 1;
                    }
                },
                Icon { svg: icons::X, size: 12 }
            }
        }
    }
}
