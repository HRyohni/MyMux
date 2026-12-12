//! Usage of the last 30 days from the transcripts (mymux_store::usage): estimated cost and tokens
//! per day, project and model as plain SVG/CSS bars, and the rate limits of the live sessions.

use super::common::{basename, Modal, Spinner};
use crate::runtime::{agent, blocking, err_text, format_int, format_short_date, STORE};
use dioxus::prelude::*;
use mymux_core::types::UsageInfo;
use mymux_core::{t, tv};
use mymux_store::usage::{Bucket, Report};

const DAYS: u32 = 30;

/// The dashboard as its own wide dialog (header menu, palette, Ctrl+Shift+U).
pub static USAGE_OPEN: GlobalSignal<bool> = Signal::global(|| false);

fn usd(v: f64) -> String {
    if v >= 100.0 {
        format!("${}", format_int(v.round() as u64))
    } else {
        format!("${v:.2}")
    }
}

fn tokens(n: u64) -> String {
    match n {
        n if n >= 1_000_000_000 => format!("{:.2}B", n as f64 / 1e9),
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}k", n / 1000),
        n => format_int(n),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Metric {
    Cost,
    Tokens,
}

fn value(b: &Bucket, m: Metric) -> f64 {
    match m {
        Metric::Cost => b.cost,
        Metric::Tokens => b.tokens.total() as f64,
    }
}

fn label(v: f64, m: Metric) -> String {
    match m {
        Metric::Cost => usd(v),
        Metric::Tokens => tokens(v as u64),
    }
}

#[component]
fn DayChart(report: Report, metric: Metric) -> Element {
    let max = report.days.iter().map(|(_, b)| value(b, metric)).fold(0.0, f64::max).max(1e-9);
    let n = report.days.len().max(1) as f64;
    let (w, h, pad) = (600.0, 150.0, 18.0);
    let bw = w / n;
    rsx! {
        svg { class: "w-full h-44 overflow-visible", view_box: "0 0 {w} {h + pad}", preserve_aspect_ratio: "none",
            line { x1: "0", x2: "{w}", y1: "{h}", y2: "{h}", class: "stroke-border", stroke_width: "1" }
            for (i, (day, b)) in report.days.iter().enumerate() {
                {
                    let v = value(b, metric);
                    let bh = if v > 0.0 { (v / max * (h - 6.0)).max(1.5) } else { 0.0 };
                    let top: Vec<String> = report.day_projects.get(day).map(|p| p.iter().take(4).map(|(cwd, c)| format!("{}: {}", basename(cwd), usd(*c))).collect()).unwrap_or_default();
                    let tip = format!("{}\n{} · {} {}\n{}", day.format("%-d.%-m.%Y."), usd(b.cost), tokens(b.tokens.total()), t("tokena"), top.join("\n"));
                    rsx! {
                        g { key: "{day}",
                            rect { x: "{i as f64 * bw}", y: "0", width: "{bw}", height: "{h}", fill: "transparent", title { "{tip}" } }
                            rect { x: "{i as f64 * bw + bw * 0.15}", y: "{h - bh}", width: "{bw * 0.7}", height: "{bh}", rx: "1.5", class: "fill-accent", title { "{tip}" } }
                            if i % 5 == 0 || i + 1 == report.days.len() {
                                text { x: "{i as f64 * bw + bw / 2.0}", y: "{h + 13.0}", text_anchor: "middle", class: "fill-fg-faint", font_size: "9", "{day.format(\"%-d.%-m.\")}" }
                            }
                        }
                    }
                }
            }
            text { x: "2", y: "9", class: "fill-fg-faint", font_size: "9", {label(max, metric)} }
        }
    }
}

#[component]
fn BarList(rows: Vec<(String, String, Bucket)>, metric: Metric) -> Element {
    let max = rows.iter().map(|r| value(&r.2, metric)).fold(0.0, f64::max).max(1e-9);
    rsx! {
        div { class: "space-y-1",
            for (name, title, b) in rows.into_iter() {
                div { key: "{title}", class: "flex items-center gap-3 text-[12px]", title: "{title}",
                    span { class: "w-40 shrink-0 truncate", "{name}" }
                    div { class: "flex-1 h-3 rounded bg-bg-elev2 overflow-hidden",
                        div { class: "h-full bg-accent/80 rounded", style: "width: {(value(&b, metric) / max * 100.0).max(0.5)}%" }
                    }
                    span { class: "w-16 shrink-0 text-right tabular-nums", {usd(b.cost)} }
                    span { class: "w-16 shrink-0 text-right tabular-nums text-fg-faint", {tokens(b.tokens.total())} }
                }
            }
        }
    }
}

/// Rate limits: what the live sessions last reported, and the account's limits from one of them.
#[component]
fn Limits() -> Element {
    let live: Vec<(String, String, Option<mymux_core::types::RateLimitInfo>)> = STORE
        .read()
        .sessions
        .values()
        .filter(|s| !s.meta.ended && !s.meta.asleep)
        .map(|s| (s.meta.id.clone(), s.meta.title.clone(), s.meta.rate_limit.clone()))
        .collect();
    let first = live.first().map(|l| l.0.clone());
    let mut info = use_signal(|| None::<Result<UsageInfo, String>>);
    use_effect(use_reactive!(|(first)| {
        let Some(sid) = first else { return };
        spawn(async move {
            info.set(Some(agent().get_usage(&sid).await.map_err(|e| err_text(&e))));
        });
    }));
    let reported: Vec<_> = live.iter().filter_map(|(_, title, r)| r.clone().map(|r| (title.clone(), r))).collect();
    rsx! {
        div { class: "space-y-2 text-[12px]",
            if live.is_empty() {
                div { class: "text-fg-faint", {t("Trenutni limiti čitaju se iz žive sesije; nijedna sada ne radi.")} }
            }
            match info() {
                Some(Ok(u)) => rsx! {
                    for l in u.limits.iter().cloned() {
                        div { key: "{l.label}", class: "flex items-center gap-3",
                            span { class: "w-40 shrink-0 truncate", {tv("Limit: {name}", &[("name", &l.label)])} }
                            div { class: "flex-1 h-3 rounded bg-bg-elev2 overflow-hidden",
                                div {
                                    class: if l.percent >= 90 { "h-full bg-danger" } else if l.percent >= 70 { "h-full bg-warn" } else { "h-full bg-accent" },
                                    style: "width: {l.percent.min(100)}%",
                                }
                            }
                            span { class: "w-10 text-right tabular-nums", "{l.percent}%" }
                            span { class: "w-36 shrink-0 text-right text-fg-faint truncate",
                                {l.resets_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| tv("Obnavlja se {when}", &[("when", &format_short_date(d.timestamp_millis()))])).unwrap_or_default()}
                            }
                        }
                    }
                    if u.limits.is_empty() {
                        div { class: "text-fg-faint", {t("Limiti potrošnje nisu dostupni za ovaj način prijave.")} }
                    }
                },
                Some(Err(e)) => rsx! { div { class: "text-danger", "{e}" } },
                None if !live.is_empty() => rsx! { div { class: "text-fg-faint", Spinner { class: "inline mr-2" } {t("Učitavam…")} } },
                None => rsx! {},
            }
            for (title, r) in reported {
                div { class: "flex items-center gap-2 text-fg-muted",
                    span { class: if r.status == "allowed" { "w-2 h-2 rounded-full bg-ok" } else if r.status == "rejected" { "w-2 h-2 rounded-full bg-danger" } else { "w-2 h-2 rounded-full bg-warn" } }
                    span { class: "truncate", "{t(&title)}" }
                    span { class: "text-fg-faint",
                        {format!("{}{}{}", r.status, r.utilization.map(|u| format!(" · {:.0}%", u * 100.0)).unwrap_or_default(), r.resets_at.map(|s| format!(" · {}", tv("Obnavlja se {when}", &[("when", &format_short_date(s * 1000))]))).unwrap_or_default())}
                    }
                }
            }
        }
    }
}

#[component]
pub fn UsageDashboard() -> Element {
    let mut gen = use_signal(|| 0u32);
    let mut metric = use_signal(|| Metric::Cost);
    let report = use_resource(move || async move {
        let _ = gen();
        blocking(|| mymux_store::usage::report(DAYS)).await
    });
    let toggle = |on: bool| if on { "px-2 h-6 rounded-md bg-bg-elev2 text-fg" } else { "px-2 h-6 rounded-md text-fg-muted hover:text-fg" };
    let Some(r) = report.read().clone() else {
        return rsx! { div { class: "py-8 text-center text-[13px] text-fg-faint", Spinner { class: "inline mr-2" } {t("Čitam transkripte…")} } };
    };
    let m = metric();
    let projects: Vec<(String, String, Bucket)> = r.projects.iter().take(12).map(|(cwd, b)| (basename(cwd), cwd.clone(), b.clone())).collect();
    let models: Vec<(String, Bucket)> = r.models.clone();
    rsx! {
        div { class: "space-y-5 py-2",
            div { class: "flex items-end gap-6",
                div {
                    div { class: "text-[11.5px] text-fg-faint", {tv("Zadnjih {n} dana, procjena", &[("n", &DAYS)])} }
                    div { class: "text-2xl font-semibold tabular-nums", {usd(r.total.cost)} }
                }
                div {
                    div { class: "text-[11.5px] text-fg-faint", {t("Tokeni")} }
                    div { class: "text-lg tabular-nums", {tokens(r.total.tokens.total())} }
                }
                div {
                    div { class: "text-[11.5px] text-fg-faint", {t("Broj odgovora")} }
                    div { class: "text-lg tabular-nums", {format_int(r.total.responses)} }
                }
                if let Some(c) = r.reported_cost {
                    div {
                        div { class: "text-[11.5px] text-fg-faint", {t("Prijavljeno (result)")} }
                        div { class: "text-lg tabular-nums", {usd(c)} }
                    }
                }
                div { class: "ml-auto flex items-center gap-1 text-[12px]",
                    button { class: toggle(m == Metric::Cost), onclick: move |_| metric.set(Metric::Cost), {t("Trošak")} }
                    button { class: toggle(m == Metric::Tokens), onclick: move |_| metric.set(Metric::Tokens), {t("Tokeni")} }
                    button { class: "px-2 h-6 rounded-md text-fg-muted hover:text-fg", title: t("Ponovno pročitaj transkripte"), onclick: move |_| gen += 1, {t("Osvježi")} }
                }
            }
            div { class: "text-[11.5px] text-fg-faint",
                {t("Trošak je procjena iz broja tokena po cjeniku Claude API-ja (USD), ne račun; uz pretplatu pokazuje koliko bi isto koštalo preko API-ja.")}
                if !r.unpriced.is_empty() {
                    " "
                    {tv("Bez cijene: {models}.", &[("models", &r.unpriced.join(", "))])}
                }
            }
            section {
                h3 { class: "text-[12.5px] font-medium mb-2", {t("Po danu")} }
                DayChart { report: r.clone(), metric: m }
            }
            section {
                h3 { class: "text-[12.5px] font-medium mb-2", {t("Po projektu")} }
                if projects.is_empty() {
                    div { class: "text-[12px] text-fg-faint", {t("Nema podataka.")} }
                }
                BarList { rows: projects, metric: m }
            }
            section {
                h3 { class: "text-[12.5px] font-medium mb-2", {t("Po modelu")} }
                table { class: "w-full text-[12px] tabular-nums",
                    thead { class: "text-fg-faint text-[11px]",
                        tr {
                            th { class: "text-left font-normal py-1", {t("Model")} }
                            th { class: "text-right font-normal", {t("Ulaz")} }
                            th { class: "text-right font-normal", {t("Izlaz")} }
                            th { class: "text-right font-normal", {t("Upis u cache")} }
                            th { class: "text-right font-normal", {t("Čitanje iz cachea")} }
                            th { class: "text-right font-normal", {t("Trošak")} }
                        }
                    }
                    tbody {
                        for (model, b) in models {
                            tr { key: "{model}", class: "border-t border-border",
                                td { class: "py-1 font-mono text-[11.5px]", "{model}" }
                                td { class: "text-right", {tokens(b.tokens.input)} }
                                td { class: "text-right", {tokens(b.tokens.output)} }
                                td { class: "text-right", {tokens(b.tokens.cache_write_5m + b.tokens.cache_write_1h)} }
                                td { class: "text-right", {tokens(b.tokens.cache_read)} }
                                td { class: "text-right", {usd(b.cost)} }
                            }
                        }
                    }
                }
            }
            section {
                h3 { class: "text-[12.5px] font-medium mb-2", {t("Limiti sada")} }
                Limits {}
            }
            div { class: "text-[11px] text-fg-faint", {tv("{n} transkripata iz ~/.claude/projects", &[("n", &r.files)])} }
        }
    }
}

#[component]
pub fn UsageModal() -> Element {
    rsx! {
        Modal { title: t("Potrošnja"), on_close: move |_| *USAGE_OPEN.write() = false, width: "max-w-4xl",
            div { class: "px-5 py-2", UsageDashboard {} }
        }
    }
}
