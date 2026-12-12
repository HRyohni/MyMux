//! Settings: general, shortcuts, prompt templates, quick asks, saved logins, layouts, MCP servers,
//! permission rules and hooks, account and usage.

use super::common::{Icon, Modal, Spinner};
use super::icons;
use crate::actions::{delete_layout, load_layout, read_layouts, save_layout};
use crate::runtime::{agent, blocking, err_text, format_short_date, js, SETTINGS, STORE};
use crate::state::keys::{combo_of, is_shortcut_combo, KeyLike, ACTIONS};
use crate::state::settings::PromptTemplate;
use crate::state::store::{effort_label, fallback_models, PERMISSION_MODES};
use dioxus::prelude::*;
use mymux_core::i18n::{get_lang, Lang};
use mymux_core::pie::{default_quick_asks, QuickAsk, MAX_QUICK_ASKS};
use mymux_core::types::*;
use mymux_core::{t, tv};

/// Keys pressed while a shortcut is being recorded (from the bridge).
pub static KEY_RECORD: GlobalSignal<Option<(KeyLike, u64)>> = Signal::global(|| None);

/// The tab the settings open on (the palette opens a given one); back to the first when they close.
pub static SETTINGS_TAB: GlobalSignal<&'static str> = Signal::global(|| "general");

/// Tab ids and labels; the palette lists them too.
pub const TABS: &[(&str, &str)] = &[
    ("general", "Općenito"),
    ("keys", "Prečaci"),
    ("prompts", "Predlošci"),
    ("quick", "Brza pitanja"),
    ("logins", "Prijave"),
    ("layouts", "Rasporedi"),
    ("folders", "Zadano po mapama"),
    ("mcp", "MCP serveri"),
    ("rules", "Dopuštenja i hookovi"),
    ("terminal", "Terminal"),
    ("schedules", "Zakazano"),
    ("obsidian", "Obsidian"),
    ("account", "Račun i potrošnja"),
    ("system", "Sustav"),
    ("usage", "Potrošnja po danima"),
];

const SELECT: &str = "bg-bg border border-border rounded-lg px-2.5 py-1.5 text-[13px] outline-none focus:border-border-strong";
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
            div { class: "shrink-0", {children} }
        }
    }
}

#[component]
fn Empty(children: Element) -> Element {
    rsx! { div { class: "py-8 text-center text-[13px] text-fg-faint", {children} } }
}

#[component]
fn General() -> Element {
    let s = SETTINGS.read().clone();
    let models = STORE.read().models.clone();
    let options: Vec<ModelOption> = (if models.is_empty() { fallback_models() } else { models }).into_iter().filter(|m| m.value != "default").collect();
    let changed_lang = Lang::parse(&s.language) != get_lang();
    let zoom_pct = (s.zoom * 100.0).round() as i64;
    rsx! {
        div { class: "divide-y divide-border",
            Row { label: "Jezik / Language", hint: changed_lang.then(|| "Primjenjuje se nakon ponovnog pokretanja. / Applies after a restart.".to_string()),
                div { class: "flex items-center gap-2",
                    if changed_lang {
                        button { class: BUTTON, onclick: move |_| crate::platform::relaunch(), "Pokreni ponovno / Restart" }
                    }
                    select { class: SELECT, value: "{s.language}", onchange: move |e| SETTINGS.write().language = e.value(),
                        for l in [Lang::Hr, Lang::En] {
                            option { key: "{l.code()}", value: l.code(), {l.label()} }
                        }
                    }
                }
            }
            Row { label: t("Tema"),
                select { class: SELECT, value: "{s.theme}", onchange: move |e| SETTINGS.write().theme = e.value(),
                    option { value: "dark", {t("Tamna")} }
                    option { value: "light", {t("Svijetla")} }
                }
            }
            Row { label: t("Veličina prikaza"), hint: t("Povećava ili smanjuje tekst i cijelo sučelje."),
                div { class: "flex items-center gap-2",
                    input {
                        r#type: "range",
                        min: "80",
                        max: "150",
                        step: "5",
                        value: "{zoom_pct}",
                        class: "accent-accent w-36",
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse::<f64>() {
                                SETTINGS.write().zoom = v / 100.0;
                            }
                        },
                    }
                    span { class: "w-10 text-right text-[12.5px] tabular-nums text-fg-muted", "{zoom_pct}%" }
                }
            }
            Row { label: t("Vodič kroz aplikaciju"), hint: t("Kratki obilazak koji se pokaže pri prvom pokretanju."),
                button {
                    class: "px-3 h-7 rounded-md border border-border text-[12.5px] text-fg-muted hover:text-fg hover:border-border-strong",
                    onclick: move |_| STORE.write().guide_open = true,
                    {t("Pokaži vodič")}
                }
            }
            Row { label: t("Zvuk kad Claude završi"),
                input { r#type: "checkbox", class: "accent-accent w-4 h-4", checked: s.sound, onchange: move |e| SETTINGS.write().sound = e.checked() }
            }
            Row { label: t("Zadani model"), hint: t("Za nove razgovore. Model otvorenog razgovora mijenjaš ispod polja za poruku."),
                select { class: SELECT, value: "{s.default_model}", onchange: move |e| SETTINGS.write().default_model = e.value(),
                    option { value: "", {t("Kao u Claude Code postavkama")} }
                    for m in options.iter() {
                        option { key: "{m.value}", value: "{m.value}", "{m.label}" }
                    }
                    if !s.default_model.is_empty() && !options.iter().any(|m| m.value == s.default_model) {
                        option { value: "{s.default_model}", "{s.default_model}" }
                    }
                }
            }
            Row { label: t("Zadani effort"), hint: t("Koliko Claude razmišlja prije odgovora."),
                select { class: SELECT, value: "{s.default_effort}", onchange: move |e| SETTINGS.write().default_effort = e.value(),
                    option { value: "", {t("Kao u Claude Code postavkama")} }
                    for ef in EffortLevel::ALL {
                        option { key: "{ef.as_str()}", value: ef.as_str(), {t(effort_label(ef))} }
                    }
                }
            }
            Row { label: t("Zadani način odobravanja"), hint: t("Predodabran na ekranu novog razgovora."),
                select { class: SELECT, value: "{s.default_mode}", onchange: move |e| SETTINGS.write().default_mode = e.value(),
                    for m in PERMISSION_MODES {
                        option { key: "{m.value}", value: m.value, {t(m.label)} }
                    }
                }
            }
        }
    }
}

#[component]
fn Keys() -> Element {
    let keys = SETTINGS.read().keys.clone();
    let mut recording = use_signal(|| None::<&'static str>);
    let mut seen = use_signal(|| KEY_RECORD.peek().as_ref().map_or(0, |k| k.1));

    use_effect(move || {
        js(format!("__mymux.recording = {}", recording().is_some()));
    });
    use_drop(|| js("__mymux.recording = false"));
    use_effect(move || {
        let Some((ev, seq)) = KEY_RECORD() else { return };
        if seq <= *seen.peek() {
            return;
        }
        seen.set(seq);
        let Some(action) = *recording.peek() else { return };
        if ev.key == "Escape" {
            return recording.set(None);
        }
        let combo = combo_of(&ev);
        // A shortcut needs Ctrl or Alt, otherwise it would fire while typing.
        if combo.is_empty() || !is_shortcut_combo(&combo) {
            return;
        }
        SETTINGS.write().keys.insert(action.to_string(), combo);
        recording.set(None);
    });

    let taken = |key: &str| ACTIONS.iter().any(|a| a.key != key && keys.get(a.key) == keys.get(key));
    rsx! {
        div {
            div { class: "divide-y divide-border",
                for a in ACTIONS {
                    Row { key: "{a.key}", label: t(a.label), hint: taken(a.key).then(|| t("Isti prečac ima i druga akcija; radi samo prva na popisu.")),
                        button {
                            class: if recording() == Some(a.key) {
                                "min-w-36 px-3 py-1.5 rounded-lg border font-mono text-[12.5px] border-accent text-accent"
                            } else if taken(a.key) {
                                "min-w-36 px-3 py-1.5 rounded-lg border font-mono text-[12.5px] border-warn/60 text-warn"
                            } else {
                                "min-w-36 px-3 py-1.5 rounded-lg border font-mono text-[12.5px] border-border bg-bg hover:bg-bg-elev2"
                            },
                            onclick: move |_| recording.set(if recording() == Some(a.key) { None } else { Some(a.key) }),
                            {if recording() == Some(a.key) { t("pritisni tipke…") } else { keys.get(a.key).cloned().unwrap_or_else(|| a.combo.to_string()) }}
                        }
                    }
                }
            }
            div { class: "flex items-center gap-3 pt-3 text-[11.5px] text-fg-faint",
                span { class: "flex-1", {t("Klikni prečac pa pritisni novu kombinaciju s Ctrl ili Alt. Esc odustaje. Ctrl+1 do Ctrl+9 uvijek biraju grupu.")} }
                button { class: BUTTON, onclick: move |_| SETTINGS.write().keys = crate::state::keys::default_keys(), {t("Vrati zadane")} }
            }
        }
    }
}

fn mcp_status(s: &str) -> (String, &'static str) {
    match s {
        "connected" => (t("spojen"), "text-ok"),
        "failed" => (t("greška"), "text-danger"),
        "needs-auth" => (t("treba prijavu"), "text-warn"),
        "pending" => (t("spaja se"), "text-fg-muted"),
        _ => (t("isključen"), "text-fg-faint"),
    }
}

#[component]
fn Mcp(session_id: Option<String>) -> Element {
    let mut servers = use_signal(|| None::<Vec<McpServerInfo>>);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(String::new);
    let mut open = use_signal(|| None::<String>);
    let mut reload = use_signal(|| 0u32);

    use_effect(use_reactive!(|(session_id)| {
        let _ = reload();
        let Some(sid) = session_id else { return };
        error.set(String::new());
        spawn(async move {
            match agent().get_mcp_status(&sid).await {
                Ok(s) => servers.set(Some(s)),
                Err(e) => error.set(err_text(&e)),
            }
        });
    }));

    let Some(sid) = session_id.clone() else {
        return rsx! {
            div {
                Empty { {t("Status MCP servera čita se iz žive sesije. Otvori razgovor i fokusiraj njegov panel.")} }
                McpAdd { session_id: None, on_changed: move |_| {} }
            }
        };
    };

    let mut act = move |name: String, fut: std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>>>>| {
        busy.set(name);
        spawn(async move {
            if let Err(e) = fut.await {
                error.set(err_text(&e));
            }
            busy.set(String::new());
            reload += 1;
        });
    };
    rsx! {
        div {
            div { class: "flex items-center gap-2 pb-2 text-[11.5px] text-fg-faint",
                span { class: "flex-1", {t("Serveri fokusiranog razgovora. Konfiguracija je ista kao u Claude Code CLI-ju.")} }
                button { class: BUTTON, onclick: move |_| reload += 1,
                    Icon { svg: icons::REFRESH_CW, size: 12, class: "inline -mt-0.5 mr-1" }
                    {t("Osvježi")}
                }
            }
            if !error.read().is_empty() {
                div { class: "mb-2 text-[12px] text-danger", "{error}" }
            }
            if servers.read().is_none() && error.read().is_empty() {
                Empty {
                    Spinner { class: "inline mr-2" }
                    {t("Učitavam…")}
                }
            }
            if servers.read().as_ref().is_some_and(|s| s.is_empty()) {
                Empty { {t("Nema konfiguriranih MCP servera.")} }
            }
            div { class: "divide-y divide-border",
                for m in servers.read().clone().unwrap_or_default() {
                    {
                        let (label, tone) = mcp_status(&m.status);
                        let name = m.name.clone();
                        let is_busy = *busy.read() == m.name;
                        let (s1, s2) = (sid.clone(), sid.clone());
                        let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
                        let disabled = m.status == "disabled";
                        rsx! {
                            div { key: "{m.name}", class: "py-2.5",
                                div { class: "flex items-center gap-3",
                                    button {
                                        class: "flex-1 min-w-0 text-left",
                                        onclick: move |_| open.set(if open().as_ref() == Some(&n1) { None } else { Some(n1.clone()) }),
                                        div { class: "text-[13px] font-mono truncate",
                                            "{m.name}"
                                            if let Some(v) = m.version.clone() {
                                                span { class: "text-fg-faint", " v{v}" }
                                            }
                                        }
                                        div { class: "text-[11.5px] text-fg-faint truncate",
                                            span { class: tone, "{label}" }
                                            {m.scope.as_ref().map(|s| format!(" · {s}")).unwrap_or_default()}
                                            " · "
                                            {tv("{n} alata", &[("n", &m.tools.len())])}
                                            {m.url.as_ref().map(|u| format!(" · {u}")).unwrap_or_default()}
                                        }
                                    }
                                    if m.name != "mymux" {
                                        button {
                                            class: BUTTON,
                                            disabled: is_busy,
                                            onclick: move |_| {
                                                let (s, n) = (s1.clone(), n2.clone());
                                                act(n.clone(), Box::pin(async move { agent().reconnect_mcp(&s, &n).await }));
                                            },
                                            {t("Spoji ponovno")}
                                        }
                                        button {
                                            class: BUTTON,
                                            disabled: is_busy,
                                            onclick: move |_| {
                                                let (s, n) = (s2.clone(), n3.clone());
                                                act(n.clone(), Box::pin(async move { agent().toggle_mcp(&s, &n, disabled).await }));
                                            },
                                            {if disabled { t("Uključi") } else { t("Isključi") }}
                                        }
                                    }
                                }
                                if let Some(e) = m.error.clone() {
                                    div { class: "mt-1.5 text-[12px] text-danger font-mono whitespace-pre-wrap break-words", "{e}" }
                                }
                                if m.status == "needs-auth" {
                                    div { class: "mt-1.5 text-[12px] text-warn",
                                        {t("Server traži prijavu. Autoriziraj ga u terminalu naredbom")}
                                        " "
                                        span { class: "font-mono", "claude mcp" }
                                        " "
                                        {t("(ili /mcp u CLI-ju), pa klikni „Spoji ponovno”.")}
                                    }
                                }
                                if open().as_ref() == Some(&name) && !m.tools.is_empty() {
                                    div { class: "mt-2 font-mono text-[11.5px] text-fg-muted bg-bg border border-border rounded-lg p-2.5 max-h-40 overflow-auto leading-relaxed", {m.tools.join("  ·  ")} }
                                }
                            }
                        }
                    }
                }
            }
            McpAdd { session_id: Some(sid.clone()), on_changed: move |_| reload += 1 }
        }
    }
}

/// App-added MCP servers: stored in the app, given to every new session and applied to the focused one right away.
#[component]
fn McpAdd(session_id: Option<String>, on_changed: EventHandler<()>) -> Element {
    let servers = SETTINGS.read().mcp_servers.clone();
    let mut name = use_signal(String::new);
    let mut target = use_signal(String::new);
    let mut error = use_signal(String::new);
    let apply = {
        let sid = session_id.clone();
        move |next: McpServers| {
            SETTINGS.write().mcp_servers = next.clone();
            error.set(String::new());
            if let Some(sid) = sid.clone() {
                spawn(async move {
                    match agent().set_mcp_servers(&sid, next).await {
                        Ok(()) => on_changed.call(()),
                        Err(e) => error.set(err_text(&e)),
                    }
                });
            }
        }
    };
    let add = {
        let (mut apply, servers) = (apply.clone(), servers.clone());
        move || {
            let n = name.peek().trim().to_string();
            let tgt = target.peek().trim().to_string();
            if n.is_empty() || n == "mymux" || !n.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
                return error.set(t("Ime smije imati slova, brojke, crticu i podvlaku."));
            }
            if tgt.is_empty() {
                return;
            }
            let spec = if tgt.starts_with("http://") || tgt.starts_with("https://") {
                McpServerSpec::Http { url: tgt }
            } else {
                let mut parts = tgt.split_whitespace().map(str::to_string);
                McpServerSpec::Stdio { command: parts.next().unwrap_or_default(), args: parts.collect() }
            };
            let mut next = servers.clone();
            next.insert(n, spec);
            apply(next);
            name.set(String::new());
            target.set(String::new());
        }
    };
    let (mut add1, mut add2) = (add.clone(), add);
    rsx! {
        div { class: "mt-4 pt-3 border-t border-border",
            div { class: "text-[13px] font-medium", {t("Serveri dodani u aplikaciji")} }
            div { class: "text-[11.5px] text-fg-faint mt-0.5", {t("Vrijede samo u mymuxu: dobiva ih svaki novi razgovor, a fokusirani odmah. URL daje HTTP server, sve ostalo je naredba koja se pokreće (stdio).")} }
            for (n, spec) in servers.clone() {
                div { key: "{n}", class: "flex items-center gap-2 mt-2 text-[12.5px]",
                    span { class: "font-mono shrink-0", "{n}" }
                    span { class: "font-mono text-fg-muted truncate flex-1",
                        {match &spec {
                            McpServerSpec::Stdio { command, args } => std::iter::once(command.clone()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" "),
                            McpServerSpec::Http { url } | McpServerSpec::Sse { url } => url.clone(),
                        }}
                    }
                    button {
                        class: "text-fg-faint hover:text-danger",
                        title: t("Ukloni"),
                        onclick: {
                            let (mut apply, servers, n) = (apply.clone(), servers.clone(), n.clone());
                            move |_| {
                                let mut next = servers.clone();
                                next.remove(&n);
                                apply(next);
                            }
                        },
                        Icon { svg: icons::X, size: 13 }
                    }
                }
            }
            div { class: "flex gap-2 mt-2.5",
                input { class: "{SELECT} w-32 font-mono text-[12.5px]", value: name(), placeholder: t("ime"), spellcheck: false, oninput: move |e| name.set(e.value()) }
                input {
                    class: "{SELECT} flex-1 min-w-0 font-mono text-[12.5px]",
                    value: target(),
                    placeholder: t("https://… ili naredba, npr. npx -y @modelcontextprotocol/server-memory"),
                    spellcheck: false,
                    oninput: move |e| target.set(e.value()),
                    onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter { add1() },
                }
                button { class: BUTTON, disabled: name.read().trim().is_empty() || target.read().trim().is_empty(), onclick: move |_| add2(), {t("Dodaj")} }
            }
            if !error.read().is_empty() {
                div { class: "mt-2 text-[12px] text-danger", "{error}" }
            }
        }
    }
}

fn source_label(s: &str) -> String {
    match s {
        "user" => t("Korisničke postavke"),
        "project" => t("Projekt"),
        "local" => t("Projekt (lokalno)"),
        "managed" => t("Upravljane (organizacija)"),
        "flag" => t("Zastavica --settings"),
        other => other.to_string(),
    }
}

const LISTS: &[(&str, &str, &str)] = &[("allow", "Dopušteno", "text-ok"), ("ask", "Pita", "text-warn"), ("deny", "Zabranjeno", "text-danger")];

fn list_of<'a>(s: &'a SettingsSourceInfo, id: &str) -> &'a Vec<String> {
    match id {
        "allow" => &s.allow,
        "ask" => &s.ask,
        _ => &s.deny,
    }
}

#[component]
fn Rules(cwd: Option<String>) -> Element {
    let mut sources = use_signal(|| None::<Vec<SettingsSourceInfo>>);
    let mut error = use_signal(String::new);
    let mut target = use_signal(String::new);
    let mut list = use_signal(|| "allow".to_string());
    let mut rule = use_signal(String::new);
    let mut reload = use_signal(|| 0u32);

    use_effect(use_reactive!(|(cwd)| {
        let _ = reload();
        let Some(cwd) = cwd else { return };
        spawn(async move {
            let src = blocking(move || mymux_store::settings::settings_info(&cwd)).await;
            let editable: Vec<&SettingsSourceInfo> = src.iter().filter(|x| x.path.is_some() && x.source != "managed" && x.source != "flag").collect();
            if target.peek().is_empty() {
                let pick = editable.iter().find(|x| x.source == "local").or(editable.first()).and_then(|x| x.path.clone()).unwrap_or_default();
                target.set(pick);
            }
            sources.set(Some(src));
        });
    }));

    let Some(cwd) = cwd.clone() else { return rsx! { Empty { {t("Pravila ovise o radnoj mapi. Otvori razgovor i fokusiraj njegov panel.")} } } };
    let Some(src) = sources() else {
        return if error.read().is_empty() {
            rsx! { Empty { Spinner { class: "inline mr-2" } {t("Učitavam…")} } }
        } else {
            rsx! { div { class: "py-4 text-[12.5px] text-danger", "{error}" } }
        };
    };
    let editable: Vec<SettingsSourceInfo> = src.iter().filter(|x| x.path.is_some() && x.source != "managed" && x.source != "flag").cloned().collect();
    let edit = {
        let cwd = cwd.clone();
        move |path: String, l: String, r: String, add: bool| {
            error.set(String::new());
            let cwd = cwd.clone();
            spawn(async move {
                match blocking(move || mymux_store::settings::edit_permission_rule(&cwd, &path, &l, &r, add)).await {
                    Ok(()) => reload += 1,
                    Err(e) => error.set(err_text(&e)),
                }
            });
        }
    };
    let add_rule = {
        let mut edit = edit.clone();
        move || {
            let r = rule.peek().trim().to_string();
            if r.is_empty() || target.peek().is_empty() {
                return;
            }
            edit(target.peek().clone(), list.peek().clone(), r, true);
            rule.set(String::new());
        }
    };
    let (mut a1, mut a2) = (add_rule.clone(), add_rule);
    let used: Vec<SettingsSourceInfo> = src.iter().filter(|x| !x.allow.is_empty() || !x.deny.is_empty() || !x.ask.is_empty() || !x.hooks.is_empty() || x.default_mode.is_some()).cloned().collect();
    rsx! {
        div {
            div { class: "pb-2 text-[11.5px] text-fg-faint",
                {t("Pravila i hookovi koje učitava sesija u mapi")}
                " "
                span { class: "font-mono", "{cwd}" }
                ". "
                {t("Izmjene se zapisuju u odabranu datoteku postavki i vrijede za nove sesije; hookovi se ovdje samo pregledavaju.")}
            }
            if !editable.is_empty() {
                div { class: "flex gap-2 pb-3",
                    select { class: SELECT, value: list(), onchange: move |e| list.set(e.value()),
                        for (id, title, _) in LISTS {
                            option { key: "{id}", value: *id, {t(title)} }
                        }
                    }
                    input {
                        class: "{SELECT} flex-1 min-w-0 font-mono text-[12.5px]",
                        value: rule(),
                        placeholder: t("Pravilo, npr. Bash(npm run test:*) ili Read(./secrets/**)"),
                        spellcheck: false,
                        oninput: move |e| rule.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter { a1() },
                    }
                    select { class: "{SELECT} max-w-44", title: target(), value: target(), onchange: move |e| target.set(e.value()),
                        for x in editable.iter() {
                            option { key: "{x.path.clone().unwrap_or_default()}", value: x.path.clone().unwrap_or_default(), {source_label(&x.source)} }
                        }
                    }
                    button { class: BUTTON, disabled: rule.read().trim().is_empty(), onclick: move |_| a2(), {t("Dodaj")} }
                }
            }
            if !error.read().is_empty() {
                div { class: "pb-2 text-[12px] text-danger", "{error}" }
            }
            if used.is_empty() {
                Empty { {t("Nijedna datoteka postavki ne definira pravila dopuštenja ni hookove.")} }
            }
            div { class: "space-y-3",
                for (i, s) in used.into_iter().enumerate() {
                    {
                        let can_edit = editable.iter().any(|x| x.path == s.path);
                        rsx! {
                            div { key: "{i}", class: "rounded-lg border border-border bg-bg p-3",
                                div { class: "text-[13px] font-medium", {source_label(&s.source)} }
                                if let Some(p) = s.path.clone() {
                                    div { class: "text-[11px] text-fg-faint font-mono break-all", "{p}" }
                                }
                                if let Some(m) = s.default_mode.clone() {
                                    div { class: "mt-2 text-[12px] text-fg-muted",
                                        {t("Zadani način:")}
                                        " "
                                        span { class: "font-mono", "{m}" }
                                    }
                                }
                                for (id, title, tone) in LISTS {
                                    if !list_of(&s, id).is_empty() {
                                        div { key: "{id}", class: "mt-2",
                                            div { class: "text-[11px] uppercase tracking-wider {tone}", {format!("{} ({})", t(title), list_of(&s, id).len())} }
                                            div { class: "mt-1 font-mono text-[12px] text-fg-muted",
                                                for (k, r) in list_of(&s, id).iter().cloned().enumerate() {
                                                    div { key: "{k}", class: "group/rule flex items-start gap-2 py-px",
                                                        span { class: "break-all flex-1", "{r}" }
                                                        if can_edit && s.path.is_some() {
                                                            button {
                                                                class: "shrink-0 text-fg-faint hover:text-danger opacity-0 group-hover/rule:opacity-100",
                                                                title: t("Ukloni pravilo"),
                                                                onclick: {
                                                                    let (mut edit, path) = (edit.clone(), s.path.clone().unwrap_or_default());
                                                                    move |_| edit(path.clone(), id.to_string(), r.clone(), false)
                                                                },
                                                                Icon { svg: icons::X, size: 12 }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if !s.hooks.is_empty() {
                                    div { class: "mt-2",
                                        div { class: "text-[11px] uppercase tracking-wider text-fg-faint", {format!("{} ({})", t("Hookovi"), s.hooks.len())} }
                                        div { class: "mt-1 space-y-1",
                                            for (k, h) in s.hooks.iter().enumerate() {
                                                div { key: "{k}", class: "text-[12px]",
                                                    span { class: "text-fg", "{h.event}" }
                                                    if let Some(m) = h.matcher.clone() {
                                                        span { class: "text-fg-faint", " · {m}" }
                                                    }
                                                    div { class: "font-mono text-fg-muted break-all", "{h.command}" }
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
        }
    }
}

#[component]
fn Prompts() -> Element {
    let prompts = SETTINGS.read().prompts.clone();
    let mut name = use_signal(String::new);
    let mut text = use_signal(String::new);
    let save = |next: Vec<PromptTemplate>| SETTINGS.write().prompts = next;
    rsx! {
        div {
            div { class: "pb-2 text-[11.5px] text-fg-faint", {t("Predlošci poruka koje često šalješ. Umeću se iz izbornika „⋯” pored polja za poruku.")} }
            div { class: "space-y-2",
                for p in prompts.iter().cloned() {
                    div { key: "{p.id}", class: "rounded-lg border border-border bg-bg p-2.5",
                        div { class: "flex items-center gap-2",
                            input {
                                class: "flex-1 min-w-0 bg-transparent outline-none text-[13px] font-medium",
                                value: "{p.name}",
                                oninput: {
                                    let id = p.id.clone();
                                    move |e: FormEvent| {
                                        let mut s = SETTINGS.write();
                                        if let Some(x) = s.prompts.iter_mut().find(|x| x.id == id) {
                                            x.name = e.value();
                                        }
                                    }
                                },
                            }
                            button {
                                class: "text-fg-faint hover:text-danger",
                                title: t("Obriši predložak"),
                                onclick: {
                                    let (id, prompts) = (p.id.clone(), prompts.clone());
                                    move |_| save(prompts.iter().filter(|x| x.id != id).cloned().collect())
                                },
                                Icon { svg: icons::X, size: 13 }
                            }
                        }
                        textarea {
                            class: "mt-1.5 w-full resize-y bg-transparent outline-none text-[12.5px] text-fg-muted leading-relaxed",
                            rows: "{(p.text.lines().count() + 1).min(6)}",
                            value: "{p.text}",
                            oninput: {
                                let id = p.id.clone();
                                move |e: FormEvent| {
                                    let mut s = SETTINGS.write();
                                    if let Some(x) = s.prompts.iter_mut().find(|x| x.id == id) {
                                        x.text = e.value();
                                    }
                                }
                            },
                        }
                    }
                }
            }
            div { class: "mt-3 pt-3 border-t border-border space-y-2",
                input { class: "{SELECT} w-full", value: name(), placeholder: t("Naziv novog predloška"), oninput: move |e| name.set(e.value()) }
                textarea { class: "{SELECT} w-full resize-y", rows: "3", value: text(), placeholder: t("Tekst poruke"), oninput: move |e| text.set(e.value()) }
                button {
                    class: BUTTON,
                    disabled: name.read().trim().is_empty() || text.read().trim().is_empty(),
                    onclick: move |_| {
                        let mut next = SETTINGS.peek().prompts.clone();
                        next.push(PromptTemplate { id: crate::state::reducer::now_ms().to_string(), name: name.peek().trim().to_string(), text: text.peek().clone() });
                        save(next);
                        name.set(String::new());
                        text.set(String::new());
                    },
                    {t("Dodaj predložak")}
                }
            }
        }
    }
}

#[component]
fn QuickAsks() -> Element {
    let asks = SETTINGS.read().quick_asks.clone();
    let mut name = use_signal(String::new);
    let mut text = use_signal(String::new);
    let save = |next: Vec<QuickAsk>| SETTINGS.write().quick_asks = next;
    let n = asks.len();
    rsx! {
        div {
            div { class: "pb-2 text-[11.5px] text-fg-faint",
                {t("Označi tekst ili element pa drži")}
                " "
                span { class: "text-fg-muted", "Ask mymux" }
                {tv(": otvara se okrugli izbornik, a odabrano pitanje odmah se šalje Claudeu zajedno s oznakom. Naziv je ono što piše na izborniku, do {max} pitanja.", &[("max", &MAX_QUICK_ASKS)])}
            }
            div { class: "space-y-2",
                for q in asks.iter().cloned() {
                    div { key: "{q.id}", class: "rounded-lg border border-border bg-bg p-2.5",
                        div { class: "flex items-center gap-2",
                            input {
                                class: "flex-1 min-w-0 bg-transparent outline-none text-[13px] font-medium",
                                value: "{q.name}",
                                oninput: {
                                    let id = q.id.clone();
                                    move |e: FormEvent| {
                                        let mut s = SETTINGS.write();
                                        if let Some(x) = s.quick_asks.iter_mut().find(|x| x.id == id) {
                                            x.name = e.value();
                                        }
                                    }
                                },
                            }
                            button {
                                class: "text-fg-faint hover:text-danger",
                                title: t("Obriši pitanje"),
                                onclick: {
                                    let (id, asks) = (q.id.clone(), asks.clone());
                                    move |_| save(asks.iter().filter(|x| x.id != id).cloned().collect())
                                },
                                Icon { svg: icons::X, size: 13 }
                            }
                        }
                        textarea {
                            class: "mt-1.5 w-full resize-y bg-transparent outline-none text-[12.5px] text-fg-muted leading-relaxed",
                            rows: "{q.text.lines().count().clamp(1, 4)}",
                            value: "{q.text}",
                            oninput: {
                                let id = q.id.clone();
                                move |e: FormEvent| {
                                    let mut s = SETTINGS.write();
                                    if let Some(x) = s.quick_asks.iter_mut().find(|x| x.id == id) {
                                        x.text = e.value();
                                    }
                                }
                            },
                        }
                    }
                }
            }
            div { class: "mt-3 pt-3 border-t border-border space-y-2",
                input { class: "{SELECT} w-full", value: name(), placeholder: t("Naziv, npr. sažmi"), oninput: move |e| name.set(e.value()) }
                textarea { class: "{SELECT} w-full resize-y", rows: "2", value: text(), placeholder: t("Pitanje koje se šalje"), oninput: move |e| text.set(e.value()) }
                div { class: "flex gap-2",
                    button {
                        class: BUTTON,
                        disabled: name.read().trim().is_empty() || text.read().trim().is_empty() || n >= MAX_QUICK_ASKS,
                        onclick: move |_| {
                            let mut next = SETTINGS.peek().quick_asks.clone();
                            next.push(QuickAsk { id: crate::state::reducer::now_ms().to_string(), name: name.peek().trim().to_string(), text: text.peek().trim().to_string() });
                            save(next);
                            name.set(String::new());
                            text.set(String::new());
                        },
                        {t("Dodaj pitanje")}
                    }
                    button { class: BUTTON, onclick: move |_| save(default_quick_asks()), {t("Vrati zadana")} }
                }
            }
        }
    }
}

#[component]
fn Logins() -> Element {
    let mut accounts = use_signal(Vec::<LoginAccount>::new);
    let mut name = use_signal(String::new);
    let mut url = use_signal(String::new);
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut error = use_signal(String::new);
    let mut reload = use_signal(|| 0u32);
    use_effect(move || {
        let _ = reload();
        spawn(async move {
            accounts.set(blocking(mymux_store::credentials::list_logins).await);
        });
    });
    rsx! {
        div {
            div { class: "pb-2 text-[11.5px] text-fg-faint",
                {t("Claude se prijavljuje spremljenim računom, a lozinku ne vidi: šifrirana je tvojim Windows računom i mymux je sam upisuje, samo na toj adresi i nakon tvog odobrenja. Nakon prijave Claude može u tom računu sve što možeš i ti, pa ovdje ne stavljaj banku ni glavni mail. 2FA kôd upisuješ sam.")}
            }
            if accounts.read().is_empty() {
                Empty { {t("Još nema spremljenih računa.")} }
            }
            div { class: "divide-y divide-border",
                for a in accounts.read().clone() {
                    div { key: "{a.name}", class: "flex items-center gap-3 py-2.5",
                        div { class: "flex-1 min-w-0",
                            div { class: "text-[13px] font-mono truncate", "{a.name}" }
                            div { class: "text-[11.5px] text-fg-faint truncate", "{a.username} · {a.origin}" }
                        }
                        button {
                            class: BUTTON,
                            onclick: {
                                let n = a.name.clone();
                                move |_| {
                                    let n = n.clone();
                                    spawn(async move {
                                        let _ = blocking(move || mymux_store::credentials::delete_login(&n)).await;
                                        reload += 1;
                                    });
                                }
                            },
                            {t("Obriši")}
                        }
                    }
                }
            }
            div { class: "mt-3 pt-3 border-t border-border space-y-2",
                div { class: "flex gap-2",
                    input { class: "{SELECT} w-40 font-mono text-[12.5px]", value: name(), placeholder: t("Naziv, npr. github"), spellcheck: false, oninput: move |e| name.set(e.value()) }
                    input { class: "{SELECT} flex-1 min-w-0 font-mono text-[12.5px]", value: url(), placeholder: "https://github.com", spellcheck: false, oninput: move |e| url.set(e.value()) }
                }
                div { class: "flex gap-2",
                    input { class: "{SELECT} flex-1 min-w-0", value: username(), placeholder: t("Korisničko ime ili e-mail"), autocomplete: "off", spellcheck: false, oninput: move |e| username.set(e.value()) }
                    input { class: "{SELECT} flex-1 min-w-0", r#type: "password", value: password(), placeholder: t("Lozinka"), autocomplete: "new-password", oninput: move |e| password.set(e.value()) }
                }
                button {
                    class: BUTTON,
                    disabled: name.read().trim().is_empty() || url.read().trim().is_empty() || username.read().trim().is_empty() || password.read().is_empty(),
                    onclick: move |_| {
                        error.set(String::new());
                        let (n, u, us, p) = (name.peek().trim().to_string(), url.peek().trim().to_string(), username.peek().trim().to_string(), password.peek().clone());
                        spawn(async move {
                            match blocking(move || mymux_store::credentials::save_login(&n, &u, &us, &p)).await {
                                Ok(()) => {
                                    name.set(String::new());
                                    url.set(String::new());
                                    username.set(String::new());
                                    password.set(String::new());
                                    reload += 1;
                                }
                                Err(e) => error.set(err_text(&e)),
                            }
                        });
                    },
                    {t("Spremi račun")}
                }
                if !error.read().is_empty() {
                    div { class: "text-[12px] text-danger", "{error}" }
                }
            }
        }
    }
}

#[component]
fn Layouts(on_close: EventHandler<()>) -> Element {
    let mut layouts = use_signal(read_layouts);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut save_current = move || {
        let n = name.peek().trim().to_string();
        if n.is_empty() {
            return;
        }
        save_layout(&n);
        name.set(String::new());
        layouts.set(read_layouts());
    };
    rsx! {
        div {
            div { class: "pb-2 text-[11.5px] text-fg-faint",
                {t("Raspored pamti grupe, splitove i razgovore koji su u njima. Učitavanje zatvara trenutno otvorene razgovore (ostaju u prijašnjim sesijama) i otvara one iz rasporeda.")}
            }
            if layouts.read().is_empty() {
                Empty { {t("Još nema spremljenih rasporeda.")} }
            }
            div { class: "divide-y divide-border",
                for (n, w) in layouts.read().clone() {
                    div { key: "{n}", class: "flex items-center gap-3 py-2.5",
                        div { class: "flex-1 min-w-0",
                            div { class: "text-[13px] truncate", "{n}" }
                            div { class: "text-[11.5px] text-fg-faint",
                                {if w.groups.len() == 1 { t("1 grupa") } else { tv("{n} grupe", &[("n", &w.groups.len())]) }}
                                " · "
                                {tv("{n} razgovora", &[("n", &w.sessions.len())])}
                            }
                        }
                        button {
                            class: BUTTON,
                            disabled: busy(),
                            onclick: {
                                let n = n.clone();
                                move |_| {
                                    busy.set(true);
                                    let n = n.clone();
                                    spawn(async move {
                                        load_layout(&n).await;
                                        on_close.call(());
                                    });
                                }
                            },
                            {t("Učitaj")}
                        }
                        button {
                            class: BUTTON,
                            disabled: busy(),
                            title: t("Prepiši trenutnim rasporedom"),
                            onclick: {
                                let n = n.clone();
                                move |_| {
                                    save_layout(&n);
                                    layouts.set(read_layouts());
                                }
                            },
                            {t("Prepiši")}
                        }
                        button {
                            class: BUTTON,
                            disabled: busy(),
                            onclick: {
                                let n = n.clone();
                                move |_| {
                                    delete_layout(&n);
                                    layouts.set(read_layouts());
                                }
                            },
                            {t("Obriši")}
                        }
                    }
                }
            }
            div { class: "flex gap-2 mt-3 pt-3 border-t border-border",
                input {
                    class: "{SELECT} flex-1 min-w-0",
                    value: name(),
                    placeholder: t("Naziv, npr. backend"),
                    oninput: move |e| name.set(e.value()),
                    onkeydown: move |e: KeyboardEvent| if e.key() == Key::Enter { save_current() },
                }
                button { class: BUTTON, disabled: name.read().trim().is_empty(), onclick: move |_| save_current(), {t("Spremi trenutni raspored")} }
            }
        }
    }
}

fn parse_iso(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

#[component]
fn Account(session_id: Option<String>) -> Element {
    let mut info = use_signal(|| None::<UsageInfo>);
    let mut error = use_signal(String::new);
    use_effect(use_reactive!(|(session_id)| {
        let Some(sid) = session_id else { return };
        info.set(None);
        error.set(String::new());
        spawn(async move {
            match agent().get_usage(&sid).await {
                Ok(i) => info.set(Some(i)),
                Err(e) => error.set(err_text(&e)),
            }
        });
    }));
    if session_id.is_none() {
        return rsx! { Empty { {t("Podaci o računu čitaju se iz žive sesije. Otvori razgovor i fokusiraj njegov panel.")} } };
    }
    if !error.read().is_empty() {
        return rsx! { div { class: "py-4 text-[12.5px] text-danger", "{error}" } };
    }
    let Some(info) = info() else { return rsx! { Empty { Spinner { class: "inline mr-2" } {t("Učitavam…")} } } };
    rsx! {
        div { class: "divide-y divide-border",
            Row { label: t("Račun"), hint: info.organization.clone(),
                span { class: "text-[13px] text-fg-muted", {info.email.clone().unwrap_or_else(|| t("nepoznato"))} }
            }
            Row { label: t("Pretplata"),
                span { class: "text-[13px] text-fg-muted", {info.subscription.clone().unwrap_or_else(|| t("nepoznato"))} }
            }
            if info.limits.is_empty() {
                div { class: "py-3 text-[12.5px] text-fg-faint", {t("Limiti potrošnje nisu dostupni za ovaj način prijave.")} }
            }
            for l in info.limits.iter().cloned() {
                Row {
                    key: "{l.label}",
                    label: tv("Limit: {name}", &[("name", &l.label)]),
                    hint: l.resets_at.as_deref().and_then(parse_iso).map(|ms| tv("Obnavlja se {when}", &[("when", &format_short_date(ms))])),
                    div { class: "flex items-center gap-2",
                        span { class: "w-32 h-1.5 rounded-full bg-bg-elev2 overflow-hidden",
                            span {
                                class: if l.percent >= 90 { "block h-full bg-danger" } else if l.percent >= 70 { "block h-full bg-warn" } else { "block h-full bg-accent" },
                                style: "width: {l.percent.min(100)}%",
                            }
                        }
                        span { class: "w-10 text-right text-[12.5px] tabular-nums text-fg-muted", "{l.percent}%" }
                    }
                }
            }
            if let Some(x) = info.extra.clone() {
                Row { label: t("Dodatna potrošnja"),
                    span { class: "text-[13px] text-fg-muted",
                        {format!("{} / {} {}", x.used.unwrap_or(0.0), x.limit.map(|l| l.to_string()).unwrap_or_else(|| "∞".into()), x.currency.unwrap_or_default())}
                    }
                }
            }
            Row { label: t("Ova sesija"), hint: t("Redaka koje je Claude dodao i uklonio"),
                span { class: "font-mono text-[12.5px]",
                    span { class: "text-ok", "+{info.lines_added}" }
                    " "
                    span { class: "text-danger", "−{info.lines_removed}" }
                }
            }
        }
    }
}

#[component]
pub fn SettingsModal(on_close: EventHandler<()>) -> Element {
    let mut tab = use_signal(|| *SETTINGS_TAB.peek());
    use_effect(move || tab.set(*SETTINGS_TAB.read()));
    use_drop(|| *SETTINGS_TAB.write() = "general");
    // MCP status and rules belong to a session, so they describe the one in the focused pane.
    let focused = {
        let st = STORE.read();
        st.focused_session().and_then(|id| st.sessions.get(&id).map(|s| s.meta.clone()))
    };
    let live = focused.as_ref().filter(|m| !m.ended).map(|m| m.id.clone());
    let cwd = focused.as_ref().map(|m| m.cwd.clone());
    rsx! {
        Modal { title: t("Postavke"), on_close, width: "max-w-3xl",
            div { class: "flex min-h-[26rem]",
                nav { class: "w-48 shrink-0 border-r border-border p-2 space-y-0.5",
                    for (id, label) in TABS {
                        button {
                            key: "{id}",
                            class: if tab() == *id { "w-full text-left px-3 py-1.5 rounded-lg text-[13px] bg-bg-elev2 text-fg" } else { "w-full text-left px-3 py-1.5 rounded-lg text-[13px] text-fg-muted hover:text-fg hover:bg-bg-elev2/60" },
                            onclick: move |_| tab.set(id),
                            {t(label)}
                        }
                    }
                }
                div { class: "flex-1 min-w-0 px-5 py-3",
                    match tab() {
                        "general" => rsx! { General {} },
                        "keys" => rsx! { Keys {} },
                        "mcp" => rsx! { Mcp { session_id: live.clone() } },
                        "prompts" => rsx! { Prompts {} },
                        "quick" => rsx! { QuickAsks {} },
                        "logins" => rsx! { Logins {} },
                        "layouts" => rsx! { Layouts { on_close } },
                        "folders" => rsx! { super::folder_defaults::FolderDefaultsTab {} },
                        "rules" => rsx! { Rules { cwd: cwd.clone() } },
                        "system" => rsx! { super::system_settings::SystemSettings {} },
                        "terminal" => rsx! { super::terminal_panel::TerminalSettings {} },
                        "schedules" => rsx! { super::schedules::SchedulesSettings {} },
                        "obsidian" => rsx! { super::kanban_panel::ObsidianSettings {} },
                        "usage" => rsx! { super::usage_view::UsageDashboard {} },
                        _ => rsx! { Account { session_id: live.clone() } },
                    }
                }
            }
        }
    }
}
