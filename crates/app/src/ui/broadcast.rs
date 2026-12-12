//! Sends one message to every conversation of a group, or to the ones ticked, after a confirmation
//! that lists them. Each gets it through the normal send path, queued while it is busy.

use super::common::{basename, Icon, Modal};
use super::icons;
use crate::actions::broadcast;
use crate::runtime::STORE;
use dioxus::prelude::*;
use mymux_core::{t, tv};
use std::collections::BTreeSet;

#[component]
pub fn BroadcastModal(group_id: String, on_close: EventHandler<()>) -> Element {
    let (group_name, targets) = {
        let st = STORE.read();
        let name = st.groups.iter().find(|g| g.id == group_id).map(|g| t(&g.name)).unwrap_or_default();
        let rows: Vec<(String, String, String, bool, bool)> = st
            .group_sessions(&group_id)
            .into_iter()
            .filter_map(|id| st.sessions.get(&id))
            .map(|s| {
                let title = if s.meta.title == "Novi razgovor" { t("Novi razgovor") } else { s.meta.title.clone() };
                (s.meta.id.clone(), title, s.meta.cwd.clone(), s.meta.running, s.meta.ended)
            })
            .collect();
        (name, rows)
    };
    let mut chosen = use_signal({
        let all: BTreeSet<String> = targets.iter().filter(|r| !r.4).map(|r| r.0.clone()).collect();
        move || all
    });
    let mut text = use_signal(String::new);
    let mut confirming = use_signal(|| false);
    let picked: Vec<_> = targets.iter().filter(|r| !r.4 && chosen.read().contains(&r.0)).cloned().collect();
    let ready = !picked.is_empty() && !text.read().trim().is_empty();
    let send = {
        let ids: Vec<String> = picked.iter().map(|r| r.0.clone()).collect();
        move |_| {
            broadcast(&ids, &text.peek());
            on_close.call(());
        }
    };
    let primary = "px-3 py-1.5 rounded-lg bg-accent text-black text-[13px] font-medium hover:brightness-110 disabled:opacity-40 disabled:hover:brightness-100";
    let secondary = "px-3 py-1.5 rounded-lg border border-border bg-bg text-[13px] hover:bg-bg-elev2";
    rsx! {
        Modal { title: tv("Poruka svim razgovorima: {group}", &[("group", &group_name)]), on_close, width: "max-w-xl",
            if confirming() {
                div { class: "p-4 space-y-3",
                    div { class: "text-[13px]", {tv("Poslati ovu poruku u {n} razgovora?", &[("n", &picked.len())])} }
                    pre { class: "font-mono text-[12px] whitespace-pre-wrap bg-bg rounded-lg p-2.5 border border-border max-h-40 overflow-auto", "{text}" }
                    ul { class: "space-y-1 text-[12.5px]",
                        for r in picked.iter() {
                            li { key: "{r.0}", class: "flex items-center gap-2",
                                Icon { svg: icons::MESSAGE_SQUARE, size: 13, class: "text-fg-faint" }
                                span { class: "truncate", "{r.1}" }
                                span { class: "text-[11px] text-fg-faint", "{basename(&r.2)}" }
                                if r.3 {
                                    span { class: "text-[11px] text-accent", {t("radi, poruka ide u red")} }
                                }
                            }
                        }
                    }
                    div { class: "flex justify-end gap-2 pt-1",
                        button { class: secondary, onclick: move |_| confirming.set(false), {t("Natrag")} }
                        button {
                            class: primary,
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                            onclick: send,
                            {tv("Pošalji u {n} razgovora", &[("n", &picked.len())])}
                        }
                    }
                }
            } else {
                div { class: "p-4 space-y-3",
                    if targets.is_empty() {
                        div { class: "py-6 text-center text-[13px] text-fg-faint", {t("U ovoj grupi nema razgovora.")} }
                    } else {
                        div { class: "space-y-0.5 max-h-60 overflow-y-auto",
                            for r in targets.iter().cloned() {
                                {
                                    let id = r.0.clone();
                                    let on = chosen.read().contains(&id);
                                    rsx! {
                                        label {
                                            key: "{r.0}",
                                            class: if r.4 { "flex items-center gap-2.5 px-2 py-1.5 rounded-md text-[13px] opacity-50" } else { "flex items-center gap-2.5 px-2 py-1.5 rounded-md text-[13px] hover:bg-bg-elev2 cursor-pointer" },
                                            input {
                                                r#type: "checkbox",
                                                class: "accent-accent",
                                                disabled: r.4,
                                                checked: on && !r.4,
                                                onchange: move |e| {
                                                    let mut c = chosen.write();
                                                    if e.checked() {
                                                        c.insert(id.clone());
                                                    } else {
                                                        c.remove(&id);
                                                    }
                                                },
                                            }
                                            span { class: "flex-1 truncate", "{r.1}" }
                                            span { class: "text-[11px] text-fg-faint", title: "{r.2}", "{basename(&r.2)}" }
                                            if r.4 {
                                                span { class: "text-[11px] text-fg-faint", {t("završeno")} }
                                            } else if r.3 {
                                                span { class: "text-[11px] text-accent", {t("radi")} }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    textarea {
                        class: "w-full min-h-24 bg-bg border border-border rounded-lg px-2.5 py-2 text-[13px] outline-none focus:border-border-strong placeholder:text-fg-faint",
                        value: "{text}",
                        placeholder: t("Poruka za odabrane razgovore…"),
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| text.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter && e.modifiers().ctrl() && ready {
                                e.prevent_default();
                                confirming.set(true);
                            }
                        },
                    }
                    div { class: "flex items-center gap-2",
                        span { class: "flex-1 text-[11.5px] text-fg-faint", {tv("{n} odabrano · Ctrl+Enter dalje", &[("n", &picked.len())])} }
                        button { class: secondary, onclick: move |_| on_close.call(()), {t("Odustani")} }
                        button { class: primary, disabled: !ready, onclick: move |_| confirming.set(true), {t("Dalje")} }
                    }
                }
            }
        }
    }
}
