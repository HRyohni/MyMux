//! Unified line diff of two texts.

use crate::state::diff::{collapse_context, diff_lines, DiffKind, DiffRow};
use dioxus::prelude::*;
use mymux_core::{t, tv};

/// `numbered` shows line numbers, which only mean something when the texts are whole files;
/// an Edit call carries just the replaced snippet.
#[component]
pub fn DiffView(old_text: String, new_text: String, #[props(default)] numbered: bool) -> Element {
    let rows = use_memo(use_reactive!(|(old_text, new_text)| collapse_context(diff_lines(&old_text, &new_text), 3)));
    let rows = rows.read();
    if rows.is_empty() {
        return rsx! { div { class: "text-[12px] text-fg-faint px-2.5 py-2", {t("(nema razlike)")} } };
    }
    rsx! {
        div { class: "font-mono text-[12px] leading-[1.5] rounded-lg overflow-auto border border-border bg-bg max-h-96",
            table { class: "border-collapse min-w-full",
                tbody {
                    for (i, r) in rows.iter().enumerate() {
                        match r {
                            DiffRow::Gap(hidden) => rsx! {
                                tr { key: "{i}", class: "text-fg-faint bg-bg-elev",
                                    td { colspan: if numbered { "3" } else { "2" }, class: "px-2.5 py-0.5 select-none",
                                        "⋯ "
                                        {tv("{n} nepromijenjenih redaka", &[("n", hidden)])}
                                    }
                                }
                            },
                            DiffRow::Line(l) => {
                                let tone = match l.kind {
                                    DiffKind::Add => "bg-ok/10",
                                    DiffKind::Del => "bg-danger/10",
                                    DiffKind::Same => "",
                                };
                                let (sign, sign_class) = match l.kind {
                                    DiffKind::Add => ("+", "text-ok"),
                                    DiffKind::Del => ("−", "text-danger"),
                                    DiffKind::Same => (" ", "text-fg-faint"),
                                };
                                let no = if l.kind == DiffKind::Add { l.new_no } else { l.old_no };
                                rsx! {
                                    tr { key: "{i}", class: tone,
                                        if numbered {
                                            td { class: "px-2 text-right text-fg-faint select-none w-px whitespace-nowrap", {no.map(|n| n.to_string()).unwrap_or_default()} }
                                        }
                                        td { class: "px-1.5 select-none w-px {sign_class}", "{sign}" }
                                        td { class: "pr-3 whitespace-pre", {if l.text.is_empty() { " ".to_string() } else { l.text.clone() }} }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
