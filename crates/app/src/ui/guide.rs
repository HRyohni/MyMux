//! The walkthrough shown on the first start, and again from the settings.

use super::common::{use_overlay, Icon};
use super::icons;
use crate::runtime::{SETTINGS, STORE};
use crate::state::keys::{combo_for, ActionId};
use dioxus::prelude::*;
use mymux_core::{t, tv};

/// Keys pressed while the guide is open (from the bridge), with a sequence number.
pub static GUIDE_KEY: GlobalSignal<Option<(String, u64)>> = Signal::global(|| None);

#[component]
fn Kbd(children: Element) -> Element {
    rsx! { kbd { class: "px-1.5 py-px rounded border border-border-strong bg-bg text-[11.5px] font-mono text-fg", {children} } }
}

struct Step {
    icon: &'static str,
    title: String,
    intro: String,
    points: Vec<Element>,
}

fn steps() -> Vec<Step> {
    let keys = SETTINGS.read().keys.clone();
    let k = |id| combo_for(&keys, id).to_string();
    vec![
        Step {
            icon: icons::SPARKLES,
            title: t("Dobrodošao u mymux"),
            intro: t("mymux je mjesto za rad s Claude Codeom: razgovori i browser u jednom prozoru."),
            points: vec![
                rsx! { {t("Lijevo su razgovori i grupe, u sredini paneli s razgovorima, a desno browser.")} },
                rsx! { {t("Ovaj vodič traje minutu. Kasnije ga opet otvoriš u Postavke → Općenito.")} },
            ],
        },
        Step {
            icon: icons::MESSAGES_SQUARE,
            title: t("Razgovori i paneli"),
            intro: t("Svaki panel je jedan Claude Code razgovor u nekom repozitoriju."),
            points: vec![
                rsx! { {t("Novi razgovor:")} " " Kbd { {k(ActionId::NewChat)} } ". " {t("Odabereš mapu projekta i pišeš.")} },
                rsx! { {t("Podijeli ekran:")} " " Kbd { {k(ActionId::SplitRight)} } " " {t("desno,")} " " Kbd { {k(ActionId::SplitDown)} } " " {t("dolje.")} },
                rsx! { {t("Grupe su kao kartice za cijeli raspored:")} " " Kbd { {k(ActionId::NewGroup)} } " " {t("nova,")} " " Kbd { "Ctrl+1…9" } " " {t("skok.")} },
                rsx! { {t("Pregled svih razgovora odjednom:")} " " Kbd { {k(ActionId::Overview)} } "." },
            ],
        },
        Step {
            icon: icons::GLOBE,
            title: t("Browser"),
            intro: t("Claude vidi i koristi isti browser koji ti gledaš."),
            points: vec![
                rsx! { {t("Prikaži ili sakrij:")} " " Kbd { {k(ActionId::ToggleBrowser)} } ". " {t("Može imati više kartica, svaka ima broj.")} },
                rsx! { {t("U razgovoru napiši")} " " Kbd { "@tab2" } " " {t("ili povuci karticu u poruku, pa Claude zna na koju misliš.")} },
                rsx! { {t("Označi tekst na stranici ili u PDF-u i klikni \"Pitaj mymux\" za brzo pitanje o tome.")} },
            ],
        },
        Step {
            icon: icons::KEYBOARD,
            title: t("To je to"),
            intro: t("Svi prečaci se mogu promijeniti."),
            points: vec![
                rsx! { {t("Postavke:")} " " Kbd { {k(ActionId::Settings)} } {t(", a pod \"Prečaci\" je popis svih i promjena.")} },
                rsx! { {t("Teme, veličina prikaza, MCP serveri i predlošci poruka su također u Postavkama.")} },
            ],
        },
    ]
}

fn close() {
    SETTINGS.write().onboarded = true;
    STORE.write().guide_open = false;
}

#[component]
pub fn Guide() -> Element {
    use_overlay();
    let mut i = use_signal(|| 0usize);
    let list = steps();
    let n = list.len();
    let last = i() == n - 1;

    let mut seen = use_signal(|| GUIDE_KEY.peek().as_ref().map_or(0, |k| k.1));
    use_effect(move || {
        let Some((key, seq)) = GUIDE_KEY() else { return };
        if seq <= *seen.peek() {
            return;
        }
        seen.set(seq);
        let cur = *i.peek();
        match key.as_str() {
            "Escape" => close(),
            "ArrowRight" | "Enter" if cur == n - 1 => close(),
            "ArrowRight" | "Enter" => i.set(cur + 1),
            "ArrowLeft" => i.set(cur.saturating_sub(1)),
            _ => {}
        }
    });

    let step = &list[i()];
    let titles: Vec<String> = list.iter().map(|s| s.title.clone()).collect();
    rsx! {
        div { class: "no-drag fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6",
            div { class: "w-full max-w-lg rounded-2xl border border-border-strong bg-bg-elev shadow-2xl fade-in overflow-hidden",
                div { class: "flex items-center gap-3 px-6 pt-6",
                    div { class: "w-11 h-11 rounded-xl bg-accent-soft text-accent flex items-center justify-center", Icon { svg: step.icon, size: 22 } }
                    div { class: "flex-1 min-w-0",
                        div { class: "text-[11px] uppercase tracking-wider text-fg-faint", {tv("Korak {n} od {total}", &[("n", &(i() + 1)), ("total", &n)])} }
                        div { class: "text-[17px] font-semibold", "{step.title}" }
                    }
                    button {
                        class: "self-start w-7 h-7 rounded-md flex items-center justify-center text-fg-muted hover:text-fg hover:bg-bg-elev2",
                        title: t("Preskoči vodič (Esc)"),
                        onclick: move |_| close(),
                        Icon { svg: icons::X, size: 15 }
                    }
                }
                div { class: "px-6 pt-4 pb-2 min-h-56",
                    p { class: "text-[13.5px] text-fg-muted mb-3", "{step.intro}" }
                    ul { class: "space-y-2",
                        for (k, p) in step.points.iter().enumerate() {
                            li { key: "{k}", class: "flex gap-2 text-[13px] leading-relaxed",
                                span { class: "mt-2 w-1.5 h-1.5 shrink-0 rounded-full bg-accent" }
                                span { {p.clone()} }
                            }
                        }
                    }
                }
                div { class: "flex items-center gap-2 px-6 py-4 border-t border-border",
                    div { class: "flex gap-1.5 flex-1",
                        for (k, title) in titles.into_iter().enumerate() {
                            button {
                                key: "{k}",
                                title,
                                class: if k == i() { "h-1.5 rounded-full transition-all w-5 bg-accent" } else { "h-1.5 rounded-full transition-all w-1.5 bg-border-strong hover:bg-fg-faint" },
                                onclick: move |_| i.set(k),
                            }
                        }
                    }
                    if i() > 0 {
                        button { class: "flex items-center gap-1 px-3 h-8 rounded-lg text-[13px] text-fg-muted hover:text-fg hover:bg-bg-elev2", onclick: move |_| i -= 1,
                            Icon { svg: icons::ARROW_LEFT, size: 14 }
                            " "
                            {t("Natrag")}
                        }
                    }
                    button {
                        class: "flex items-center gap-1 px-4 h-8 rounded-lg bg-accent text-black text-[13px] font-medium",
                        onclick: move |_| if last { close() } else { i += 1 },
                        if last {
                            {t("Kreni")}
                        } else {
                            {t("Dalje")}
                            " "
                            Icon { svg: icons::ARROW_RIGHT, size: 14 }
                        }
                    }
                }
            }
        }
    }
}
