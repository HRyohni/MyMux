//! Claude wants to sign in to a website with a login the user saved (browser_login): the account,
//! the username and the site are shown, never the password.

use super::common::Icon;
use super::icons;
use super::permission::{PRIMARY, SECONDARY};
use crate::runtime::{agent, STORE};
use dioxus::prelude::*;
use mymux_core::t;
use mymux_core::types::{LoginAnswer, LoginRequest};

/// Answers a login request; the card and the inbox both go through here.
pub fn answer_login(session_id: &str, request_id: &str, a: LoginAnswer) {
    STORE.write().resolve_login(session_id, request_id);
    agent().answer_login(request_id, a);
}

fn answer(req: &LoginRequest, a: LoginAnswer) {
    answer_login(&req.session_id, &req.request_id, a);
}

#[component]
pub fn LoginCard(req: LoginRequest) -> Element {
    let (r1, r2, r3) = (req.clone(), req.clone(), req.clone());
    let row = "grid gap-x-3 text-[12.5px]";
    rsx! {
        div { class: "ml-10 rounded-xl border border-warn/40 bg-warn/5 p-3.5 fade-in",
            div { class: "flex items-center gap-2 text-warn text-[13px] font-medium",
                Icon { svg: icons::SHIELD_ALERT, size: 16 }
                {t("Claude se želi prijaviti spremljenim računom")}
            }
            div { class: "mt-2.5 bg-bg rounded-lg p-2.5 border border-border {row}", style: "grid-template-columns: max-content 1fr; row-gap: 4px",
                span { class: "text-fg-muted", {t("Račun")} }
                span { class: "font-medium break-all", "{req.account.name}" }
                span { class: "text-fg-muted", {t("Korisničko ime")} }
                span { class: "font-mono break-all", "{req.account.username}" }
                span { class: "text-fg-muted", {t("Stranica")} }
                span { class: "font-mono break-all", title: "{req.url}", "{req.account.origin}" }
            }
            div { class: "mt-2 text-[12px] text-fg-muted",
                {t("Claude neće vidjeti lozinku, ali nakon prijave može raditi u tom računu sve što možeš i ti.")}
            }
            div { class: "mt-3 flex flex-wrap gap-2",
                button { class: PRIMARY, onclick: move |_| answer(&r1, LoginAnswer::Once), {t("Dopusti jednom")} }
                button {
                    class: SECONDARY,
                    title: t("Claude se ovim računom može prijavljivati bez pitanja dok je ovaj razgovor otvoren"),
                    onclick: move |_| answer(&r2, LoginAnswer::Session),
                    {t("Dopusti za ovaj razgovor")}
                }
                button { class: "{SECONDARY} text-fg-muted hover:text-danger hover:border-danger/50", onclick: move |_| answer(&r3, LoginAnswer::Deny), {t("Odbij")} }
            }
        }
    }
}
