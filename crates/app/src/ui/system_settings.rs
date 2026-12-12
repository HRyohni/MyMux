//! Settings tab "System": the quick-ask hotkey and updates.

use super::settings_modal::KEY_RECORD;
use crate::runtime::{js, SETTINGS};
use crate::state::keys::{combo_of, is_shortcut_combo};
use crate::updater::{self, Status};
use dioxus::prelude::*;
use mymux_core::{t, tv};

/// The updater's state, mirrored for the UI.
pub static UPDATE: GlobalSignal<Status> = Signal::global(updater::status);
/// Why the hotkey could not be registered (taken by another app), if it could not.
pub static HOTKEY_ERROR: GlobalSignal<Option<String>> = Signal::global(|| None);
/// A new hotkey is being recorded: the current one is let go meanwhile, or pressing it would fire it.
pub static RECORDING: GlobalSignal<bool> = Signal::global(|| false);
/// The last bug report: being written, written (zip path) or failed.
static BUG_REPORT: GlobalSignal<Option<Result<String, String>>> = Signal::global(|| None);

/// Packs the logs into a zip, shows it in Explorer and opens a prefilled GitHub issue.
pub fn report_bug(description: String) {
    let info = crate::bug_report::system_info(Some(&SETTINGS.peek()));
    *BUG_REPORT.write() = Some(Ok(String::new()));
    spawn(async move {
        let res = tokio::task::spawn_blocking(move || crate::bug_report::send(&description, &info)).await;
        *BUG_REPORT.write() = Some(match res {
            Ok(Ok(p)) => Ok(p.display().to_string()),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(e) => Err(e.to_string()),
        });
    });
}

const BUTTON: &str = "px-3 py-1.5 rounded-lg border border-border bg-bg text-[12.5px] hover:bg-bg-elev2 disabled:opacity-40";

#[component]
fn Row(label: String, hint: Option<String>, children: Element) -> Element {
    rsx! {
        div { class: "flex items-center gap-4 py-2.5",
            div { class: "flex-1 min-w-0",
                div { class: "text-[13px]", "{label}" }
                if let Some(h) = hint {
                    div { class: "text-[11.5px] text-fg-faint mt-0.5", "{h}" }
                }
            }
            div { class: "shrink-0 flex items-center gap-2", {children} }
        }
    }
}

fn status_text(s: &Status) -> String {
    match s {
        Status::Idle => String::new(),
        Status::Unsupported(why) => why.clone(),
        Status::Checking => t("Provjeravam…"),
        Status::UpToDate => t("Imaš najnoviju verziju."),
        Status::Available(v, _) => tv("Verzija {version} je dostupna.", &[("version", v)]),
        Status::Downloading(v, pct) => tv("Preuzimam {version}… {pct}%", &[("version", v), ("pct", pct)]),
        Status::Ready(v) => tv("Verzija {version} je spremna i instalira se pri zatvaranju.", &[("version", v)]),
        Status::Failed(e) => tv("Ažuriranje nije uspjelo: {error}", &[("error", e)]),
    }
}

#[component]
pub fn SystemSettings() -> Element {
    let s = SETTINGS.read().clone();
    let status = UPDATE.read().clone();
    let mut recording = use_signal(|| false);
    let mut seen = use_signal(|| KEY_RECORD.peek().as_ref().map_or(0, |k| k.1));
    use_effect(move || {
        let r = recording();
        js(format!("__mymux.recording = {r}"));
        if *RECORDING.peek() != r {
            *RECORDING.write() = r;
        }
    });
    use_drop(|| {
        js("__mymux.recording = false");
        *RECORDING.write() = false;
    });
    use_effect(move || {
        let Some((ev, seq)) = KEY_RECORD() else { return };
        if seq <= *seen.peek() {
            return;
        }
        seen.set(seq);
        if !*recording.peek() {
            return;
        }
        if ev.key == "Escape" {
            return recording.set(false);
        }
        let combo = combo_of(&ev);
        if combo.is_empty() || !is_shortcut_combo(&combo) || crate::quick_ask::parse_hotkey(&combo).is_none() {
            return;
        }
        SETTINGS.write().quick_ask_hotkey = combo;
        recording.set(false);
    });

    let unsupported = matches!(status, Status::Unsupported(_));
    let busy = matches!(status, Status::Checking | Status::Downloading(..));
    let hotkey_error = HOTKEY_ERROR.read().clone();
    let mut bug_text = use_signal(String::new);
    let bug = BUG_REPORT.read().clone();
    let bug_busy = matches!(&bug, Some(Ok(p)) if p.is_empty());
    let bug_hint = match &bug {
        Some(Ok(p)) if !p.is_empty() => tv("Spremljeno: {path}. Na GitHubu povuci zip u otvoreni issue i klikni Submit.", &[("path", p)]),
        Some(Err(e)) => tv("Prijava nije spremljena: {error}", &[("error", e)]),
        _ => t("Spremi logove aplikacije u zip i otvori prijavu na GitHubu. Razgovori i lozinke se ne šalju."),
    };
    rsx! {
        div { class: "divide-y divide-border",
            Row {
                label: t("Brzo pitanje iz bilo koje aplikacije"),
                hint: hotkey_error.or_else(|| Some(t("Prečac kopira označeni tekst iz aplikacije ispred i otvara mali prozor za pitanje."))),
                input {
                    r#type: "checkbox",
                    class: "accent-accent w-4 h-4",
                    checked: s.quick_ask_enabled,
                    onchange: move |e| SETTINGS.write().quick_ask_enabled = e.checked(),
                }
                button {
                    class: if recording() { "min-w-36 px-3 py-1.5 rounded-lg border font-mono text-[12.5px] border-accent text-accent" } else { "min-w-36 px-3 py-1.5 rounded-lg border font-mono text-[12.5px] border-border bg-bg hover:bg-bg-elev2 disabled:opacity-40" },
                    disabled: !s.quick_ask_enabled,
                    onclick: move |_| recording.set(!recording()),
                    {if recording() { t("pritisni tipke…") } else { s.quick_ask_hotkey.clone() }}
                }
            }
            Row { label: t("Najviše radnika voditelja"), hint: t("Koliko radnika voditelj može imati istovremeno. Trošak se samo prikazuje, bez ograničenja."),
                input {
                    r#type: "number",
                    min: "1",
                    max: "20",
                    class: "w-20 px-2 py-1 rounded-lg border border-border bg-bg text-[12.5px]",
                    value: "{s.max_workers}",
                    onchange: move |e| {
                        if let Ok(n) = e.value().parse::<u32>() {
                            SETTINGS.write().max_workers = n.clamp(1, 20);
                        }
                    },
                }
            }
            Row { label: t("Automatsko ažuriranje"), hint: t("Nova verzija se preuzme u pozadini i instalira kad zatvoriš aplikaciju."),
                input {
                    r#type: "checkbox",
                    class: "accent-accent w-4 h-4",
                    checked: s.auto_update,
                    onchange: move |e| SETTINGS.write().auto_update = e.checked(),
                }
            }
            Row { label: t("Prijavi grešku"), hint: Some(bug_hint),
                input {
                    r#type: "text",
                    class: "w-64 px-2 py-1 rounded-lg border border-border bg-bg text-[12.5px]",
                    placeholder: t("Što se dogodilo?"),
                    value: "{bug_text}",
                    oninput: move |e| bug_text.set(e.value()),
                }
                button { class: BUTTON, disabled: bug_busy,
                    onclick: move |_| report_bug(bug_text.peek().clone()),
                    {if bug_busy { t("Spremam…") } else { t("Prijavi grešku") }}
                }
            }
            Row { label: tv("Verzija {version}", &[("version", &env!("CARGO_PKG_VERSION"))]), hint: Some(status_text(&status)).filter(|h| !h.is_empty()),
                if let Status::Ready(_) = status {
                    button { class: BUTTON, onclick: move |_| crate::runtime::post(crate::runtime::UiMsg::RestartForUpdate), {t("Pokreni ponovno sada")} }
                } else if let Status::Available(..) = status {
                    button { class: BUTTON, disabled: busy, onclick: move |_| updater::check(true), {t("Preuzmi i instaliraj")} }
                } else {
                    button { class: BUTTON, disabled: unsupported || busy, onclick: move |_| updater::check(true), {t("Provjeri sada")} }
                }
            }
        }
    }
}

/// The updater reported something: shown in the settings, and as a toast when a version is ready or (auto-update off) available.
pub fn on_update(s: Status) {
    use crate::notify::{show, ToastAction};
    let shown = UPDATE.peek().clone();
    if s == shown {
        return;
    }
    match &s {
        Status::Ready(v) => show(
            &tv("Verzija {version} je spremna. Instalira se pri zatvaranju.", &[("version", v)]),
            ToastAction::Open(None),
            vec![(t("Pokreni ponovno sada"), ToastAction::Restart)],
        ),
        Status::Available(v, page) if !matches!(shown, Status::Available(..)) => {
            show(&tv("Verzija {version} je dostupna na GitHubu. Klik otvara stranicu izdanja.", &[("version", v)]), ToastAction::Page(page.clone()), vec![])
        }
        _ => {}
    }
    *UPDATE.write() = s;
}

/// "Restart now": swaps in the staged version and starts it.
pub fn restart_for_update() {
    if let Some(a) = crate::runtime::agent_opt() {
        a.close_all();
    }
    if updater::apply_staged(true) {
        std::process::exit(0);
    }
    *UPDATE.write() = Status::Failed(t("Nova verzija nije postavljena (datoteke su zauzete?)."));
}
