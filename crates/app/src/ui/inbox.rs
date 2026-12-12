//! "Čeka tebe" (Ctrl+I): one list of everything waiting for the user across all conversations,
//! answered from the keyboard the same way as on the cards.

use super::common::{basename, Icon, Modal};
use super::elicitation::answer_elicitation;
use super::icons;
use super::login_card::answer_login;
use super::permission::answer_permission;
use crate::runtime::{js, STORE};
use crate::state::inbox::{answer, collect, kind_label, pick, summary, InboxAnswer, InboxItem, InboxKey, InboxKind};
use dioxus::prelude::*;
use mymux_core::t;

/// Lucide "inbox" and "send" (ISC license); icons.rs is generated from the old renderer's imports.
pub const INBOX_ICON: &str = r#"<polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#;
pub const SEND_ICON: &str = r#"<path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/>"#;

/// Applies an inbox answer through the same calls the cards make.
pub fn apply(a: InboxAnswer) {
    match a {
        InboxAnswer::Permission { session_id, request_id, answer } => answer_permission(&session_id, &request_id, answer),
        InboxAnswer::Elicitation { session_id, request_id, answer } => answer_elicitation(&session_id, &request_id, answer),
        InboxAnswer::Login { session_id, request_id, answer } => answer_login(&session_id, &request_id, answer),
        InboxAnswer::Decision { team, worker, choice } => super::team_panel::answer_decision(&team, &worker, choice),
        InboxAnswer::Read(sid) => STORE.write().mark_read(&sid),
    }
}

fn icon_of(kind: &InboxKind) -> (&'static str, &'static str) {
    match kind {
        InboxKind::Permission(_) | InboxKind::Login(_) => (icons::SHIELD_ALERT, "text-warn"),
        InboxKind::Question(_) => (icons::MESSAGE_CIRCLE_QUESTION, "text-accent"),
        InboxKind::Plan(_) => (icons::CLIPBOARD_LIST, "text-accent"),
        InboxKind::Elicitation(_) => (icons::PLUG, "text-accent"),
        InboxKind::Decision { .. } => (super::team_panel::TEAM_ICON, "text-danger"),
        InboxKind::Finished { is_error: false } => (icons::CIRCLE_CHECK, "text-ok"),
        InboxKind::Finished { is_error: true } => (icons::ALERT_CIRCLE, "text-danger"),
    }
}

/// The keys an item answers to, with their labels.
fn key_hints(item: &InboxItem) -> Vec<(&'static str, InboxKey, String)> {
    let mut out = vec![];
    for (k, key) in [("Y", InboxKey::Allow), ("A", InboxKey::Always), ("N", InboxKey::Deny)] {
        if answer(item, key).is_none() {
            continue;
        }
        let label = match (&item.kind, key) {
            (InboxKind::Plan(_), InboxKey::Allow) => t("Odobri"),
            (InboxKind::Plan(_), InboxKey::Always) => t("Odobri i prihvaćaj izmjene"),
            (InboxKind::Plan(_), _) => t("Nastavi planirati"),
            (InboxKind::Question(_), _) => t("Preskoči"),
            (InboxKind::Elicitation(_), InboxKey::Allow) => t("Gotovo, nastavi"),
            (InboxKind::Login(_), InboxKey::Allow) => t("Dopusti jednom"),
            (InboxKind::Login(_), InboxKey::Always) => t("Dopusti za ovaj razgovor"),
            (InboxKind::Finished { .. }, _) => t("Makni"),
            (_, InboxKey::Allow) => t("Dopusti"),
            (_, InboxKey::Always) => t("Dopusti i zapamti"),
            (_, InboxKey::Deny) => t("Odbij"),
        };
        out.push((k, key, label));
    }
    out
}

#[component]
pub fn InboxModal(on_close: EventHandler<()>) -> Element {
    let items = collect(&STORE.read());
    let mut selected = use_signal(|| 0usize);
    let n = items.len();
    let sel = selected().min(n.saturating_sub(1));
    let open = move |sid: &str| {
        let sid = sid.to_string();
        let mut st = STORE.write();
        st.show_session(&sid);
        st.mark_read(&sid);
        drop(st);
        on_close.call(());
    };
    let onkey = {
        let items = items.clone();
        move |e: KeyboardEvent| {
            let key = e.key();
            if e.modifiers().ctrl() || e.modifiers().alt() {
                return;
            }
            let pick = |k: InboxKey| items.get(sel).and_then(|i| answer(i, k));
            match key {
                Key::ArrowDown if n > 0 => {
                    e.prevent_default();
                    selected.set((sel + 1) % n);
                    js(format!("mymuxUi.scrollIntoView('inbox-{}')", (sel + 1) % n));
                }
                Key::ArrowUp if n > 0 => {
                    e.prevent_default();
                    selected.set((sel + n - 1) % n);
                    js(format!("mymuxUi.scrollIntoView('inbox-{}')", (sel + n - 1) % n));
                }
                Key::Enter => {
                    e.prevent_default();
                    if let Some(i) = items.get(sel) {
                        open(&i.session_id);
                    }
                }
                Key::Character(c) => {
                    if let Some(a) = c.parse::<usize>().ok().and_then(|n| items.get(sel).and_then(|i| crate::state::inbox::pick(i, n))) {
                        e.prevent_default();
                        return apply(a);
                    }
                    let k = match c.to_lowercase().as_str() {
                        "y" => InboxKey::Allow,
                        "n" => InboxKey::Deny,
                        "a" => InboxKey::Always,
                        _ => return,
                    };
                    e.prevent_default();
                    if let Some(a) = pick(k) {
                        apply(a);
                    }
                }
                _ => {}
            }
        }
    };
    rsx! {
        Modal { title: format!("{} ({n})", t("Čeka tebe")), on_close, width: "max-w-2xl",
            div {
                tabindex: "0",
                class: "outline-none",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onkeydown: onkey,
                if items.is_empty() {
                    div { class: "p-10 text-center text-[13px] text-fg-faint",
                        Icon { svg: icons::CIRCLE_CHECK, size: 22, class: "mx-auto mb-2 text-ok" }
                        {t("Ništa ne čeka. Kad Claude zatraži odobrenje, postavi pitanje ili završi dok gledaš drugdje, pojavit će se ovdje.")}
                    }
                } else {
                    div { class: "p-2 space-y-0.5",
                        for (i, item) in items.iter().enumerate() {
                            {
                                let (svg, tone) = icon_of(&item.kind);
                                let line = summary(item);
                                let place = match &item.group {
                                    Some(g) => format!("{} · {}", basename(&item.cwd), t(g)),
                                    None => basename(&item.cwd),
                                };
                                let title = if item.title == "Novi razgovor" { t("Novi razgovor") } else { item.title.clone() };
                                let sid = item.session_id.clone();
                                let hints = key_hints(item);
                                let active = i == sel;
                                rsx! {
                                    div {
                                        key: "{item.key()}",
                                        id: "inbox-{i}",
                                        class: if active { "flex items-start gap-3 px-3 py-2.5 rounded-lg cursor-pointer bg-bg-elev2 ring-1 ring-accent/40" } else { "flex items-start gap-3 px-3 py-2.5 rounded-lg cursor-pointer hover:bg-bg-elev2/60" },
                                        onmouseenter: move |_| selected.set(i),
                                        ondoubleclick: move |_| open(&sid),
                                        Icon { svg, size: 16, class: "mt-0.5 {tone}" }
                                        div { class: "min-w-0 flex-1",
                                            div { class: "flex items-baseline gap-2 min-w-0",
                                                span { class: "truncate text-[13px] font-medium", "{title}" }
                                                span { class: "shrink-0 text-[11px] {tone}", {kind_label(item)} }
                                            }
                                            if !line.is_empty() {
                                                div { class: "mt-0.5 truncate font-mono text-[12px] text-fg-muted", title: "{line}", "{line}" }
                                            }
                                            div { class: "mt-0.5 truncate text-[11px] text-fg-faint", title: "{item.cwd}", "{place}" }
                                        }
                                        div { class: "shrink-0 flex items-center gap-1 self-center",
                                            if let InboxKind::Decision { decision, .. } = &item.kind {
                                                for (n, o) in decision.options.iter().enumerate() {
                                                    {
                                                        let it = item.clone();
                                                        rsx! {
                                                            button {
                                                                key: "o{n}",
                                                                class: "h-6 max-w-32 px-1.5 rounded-md border border-border text-[11px] text-fg-muted hover:text-fg hover:bg-bg-elev flex items-center gap-1",
                                                                title: "{o} ({n + 1})",
                                                                onclick: move |e| {
                                                                    e.stop_propagation();
                                                                    if let Some(a) = pick(&it, n + 1) {
                                                                        apply(a);
                                                                    }
                                                                },
                                                                kbd { class: "font-mono text-[10px] text-fg-faint", "{n + 1}" }
                                                                span { class: "truncate", "{o}" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            for (k, key, label) in hints {
                                                {
                                                    let it = item.clone();
                                                    rsx! {
                                                        button {
                                                            key: "{k}",
                                                            class: "h-6 px-1.5 rounded-md border border-border text-[11px] text-fg-muted hover:text-fg hover:bg-bg-elev flex items-center gap-1",
                                                            title: "{label} ({k})",
                                                            onclick: move |e| {
                                                                e.stop_propagation();
                                                                if let Some(a) = answer(&it, key) {
                                                                    apply(a);
                                                                }
                                                            },
                                                            kbd { class: "font-mono text-[10px] text-fg-faint", "{k}" }
                                                            "{label}"
                                                        }
                                                    }
                                                }
                                            }
                                            button {
                                                class: "h-6 px-1.5 rounded-md border border-border text-[11px] text-fg-muted hover:text-fg hover:bg-bg-elev flex items-center gap-1",
                                                title: t("Otvori razgovor (Enter)"),
                                                onclick: {
                                                    let sid = item.session_id.clone();
                                                    move |e: MouseEvent| {
                                                        e.stop_propagation();
                                                        open(&sid);
                                                    }
                                                },
                                                kbd { class: "font-mono text-[10px] text-fg-faint", "↵" }
                                                {t("Otvori")}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "px-4 py-2 border-t border-border text-[11px] text-fg-faint",
                    {t("↑↓ odabir · Y dopusti · A dopusti i zapamti · N odbij · 1–4 odluka radnika · Enter otvori razgovor · Esc zatvori")}
                }
            }
        }
    }
}
