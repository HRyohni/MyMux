//! Lazy tree of the working folder; clicking a file opens it in the browser panel.

use super::common::Icon;
use super::icons;
use dioxus::prelude::*;
use mymux_core::t;
use mymux_core::types::DirEntry;
use std::collections::HashSet;

#[component]
fn Dir(cwd: String, rel: String, depth: usize, on_open: EventHandler<String>) -> Element {
    let (c, r) = (cwd.clone(), rel.clone());
    let entries = use_resource(use_reactive!(|(c, r)| async move { mymux_store::files::list_dir(&c, &r).await }));
    let mut open = use_signal(HashSet::<String>::new);
    let pad = format!("padding-left: {}px", 8 + depth * 12);
    let res = entries.read();
    let list: Vec<DirEntry> = match &*res {
        None => return rsx! { div { style: "{pad}", class: "py-0.5 text-[11.5px] text-fg-faint", "…" } },
        Some(Err(_)) => return rsx! { div { style: "{pad}", class: "py-0.5 text-[11.5px] text-danger", {t("ne može se pročitati")} } },
        Some(Ok(e)) if e.is_empty() => return rsx! { div { style: "{pad}", class: "py-0.5 text-[11.5px] text-fg-faint", {t("(prazno)")} } },
        Some(Ok(e)) => e.clone(),
    };
    rsx! {
        for e in list {
            {
                let path = if rel.is_empty() { e.name.clone() } else { format!("{rel}/{}", e.name) };
                let is_open = open.read().contains(&e.name);
                let (name, p, dir) = (e.name.clone(), path.clone(), e.dir);
                rsx! {
                    div { key: "{e.name}",
                        button {
                            style: "{pad}",
                            title: "{path}",
                            class: "w-full flex items-center gap-1 pr-2 py-[3px] text-left text-[12px] text-fg-muted hover:text-fg hover:bg-bg-elev2",
                            onclick: move |_| {
                                if dir {
                                    let mut o = open.write();
                                    if !o.remove(&name) {
                                        o.insert(name.clone());
                                    }
                                } else {
                                    on_open.call(p.clone());
                                }
                            },
                            if e.dir {
                                Icon { svg: icons::CHEVRON_RIGHT, size: 11, class: if is_open { "transition rotate-90" } else { "transition" } }
                                Icon { svg: icons::FOLDER, size: 12 }
                            } else {
                                span { class: "w-[11px] shrink-0" }
                                Icon { svg: icons::FILE, size: 12, class: "text-fg-faint" }
                            }
                            span { class: "truncate", "{e.name}" }
                        }
                        if e.dir && is_open {
                            Dir { cwd: cwd.clone(), rel: path.clone(), depth: depth + 1, on_open }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn FileTree(cwd: String, on_open: EventHandler<String>) -> Element {
    rsx! {
        div { class: "h-full overflow-auto py-1 select-none",
            Dir { cwd, rel: String::new(), depth: 0, on_open }
        }
    }
}
