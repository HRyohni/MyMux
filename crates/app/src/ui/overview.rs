//! Every open conversation at a glance: what it is doing and what it is waiting for.

use super::common::{basename, Modal};
use crate::runtime::STORE;
use crate::state::layout::group_of_session;
use crate::state::reducer::changed_file_count;
use dioxus::prelude::*;
use mymux_core::{t, tv};

#[component]
pub fn OverviewModal(on_close: EventHandler<()>) -> Element {
    let st = STORE.read();
    let rows: Vec<_> = st.order.iter().filter_map(|id| st.sessions.get(id)).collect();
    let total: f64 = rows.iter().map(|s| s.meta.cost_usd.unwrap_or(0.0)).sum();
    // Sessions that need the user come first, then the ones working, then the rest.
    let rank = |s: &&crate::state::store::SessionState| if s.waiting() { 0 } else if s.meta.running { 1 } else if s.meta.ended { 3 } else { 2 };
    let mut sorted = rows.clone();
    sorted.sort_by_key(rank);
    let grid = "grid grid-cols-[minmax(0,3fr)_minmax(0,2fr)_5rem_4.5rem_4rem] gap-x-3";
    rsx! {
        Modal { title: tv("Pregled razgovora ({n})", &[("n", &rows.len())]), on_close, width: "max-w-4xl",
            if rows.is_empty() {
                div { class: "p-8 text-center text-[13px] text-fg-faint", {t("Nema otvorenih razgovora.")} }
            } else {
                div { class: "p-2",
                    div { class: "{grid} px-3 py-1 text-[10.5px] uppercase tracking-wider text-fg-faint",
                        span { {t("Razgovor")} }
                        span { {t("Stanje")} }
                        span { class: "text-right", {t("Kontekst")} }
                        span { class: "text-right", {t("Trošak")} }
                        span { class: "text-right", {t("Izmjene")} }
                    }
                    for s in sorted {
                        {
                            let (text, tone) = if s.waiting() {
                                let what = match s.pending.first().map(|p| p.tool_name.as_str()) {
                                    Some("AskUserQuestion") => t("ima pitanje"),
                                    Some("ExitPlanMode") => t("plan čeka pregled"),
                                    _ => t("čeka odobrenje"),
                                };
                                (what, "text-warn")
                            } else if s.meta.compacting {
                                (t("sažima kontekst"), "text-accent")
                            } else if s.meta.running {
                                (t("radi"), "text-accent")
                            } else if s.meta.ended {
                                (t("završeno"), "text-fg-faint")
                            } else {
                                (t("slobodan"), "text-ok")
                            };
                            let extra = [
                                (!s.meta.queued.is_empty()).then(|| tv("{n} u redu", &[("n", &s.meta.queued.len())])),
                                (!s.meta.tasks.is_empty()).then(|| tv("{n} u pozadini", &[("n", &s.meta.tasks.len())])),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · ");
                            let group = group_of_session(&st.groups, &s.meta.id).map(|g| format!(" · {}", t(&g.name))).unwrap_or_else(|| format!(" · {}", t("nije u panelu")));
                            let changed = changed_file_count(&s.items);
                            let id = s.meta.id.clone();
                            rsx! {
                                button {
                                    key: "{s.meta.id}",
                                    class: "w-full {grid} items-center px-3 py-2 rounded-lg text-left text-[13px] hover:bg-bg-elev2",
                                    onclick: move |_| {
                                        STORE.write().show_session(&id);
                                        on_close.call(());
                                    },
                                    span { class: "min-w-0",
                                        span { class: "block truncate", {t(&s.meta.title)} }
                                        span { class: "block truncate text-[11px] text-fg-faint", title: "{s.meta.cwd}", "{basename(&s.meta.cwd)}{group}" }
                                    }
                                    span { class: "min-w-0",
                                        span { class: "block truncate {tone}", "{text}" }
                                        if !extra.is_empty() {
                                            span { class: "block truncate text-[11px] text-fg-faint", "{extra}" }
                                        }
                                    }
                                    span { class: "text-right tabular-nums text-fg-muted", {s.meta.context.as_ref().map(|c| format!("{}%", c.percentage)).unwrap_or_else(|| "–".into())} }
                                    span { class: "text-right tabular-nums text-fg-muted", {s.meta.cost_usd.filter(|c| *c > 0.0).map(|c| format!("${c:.2}")).unwrap_or_else(|| "–".into())} }
                                    span { class: "text-right tabular-nums text-fg-muted", {if changed > 0 { changed.to_string() } else { "–".into() }} }
                                }
                            }
                        }
                    }
                    div { class: "px-3 pt-2 mt-1 border-t border-border text-[11.5px] text-fg-faint text-right",
                        {tv("Ukupni trošak otvorenih razgovora: ${cost}", &[("cost", &format!("{total:.2}"))])}
                    }
                }
            }
        }
    }
}
