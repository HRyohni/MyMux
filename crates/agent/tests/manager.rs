//! AgentManager against the fake CLI (src/bin/mymux-fake-claude.rs).

mod common;

use common::Harness;
use mymux_core::types::*;
use mymux_core::AgentEvent;

#[tokio::test(flavor = "multi_thread")]
async fn prompt_round_trip() {
    let mut h = Harness::new();
    let s = h.open(false);
    assert!(!s.asleep);
    assert_eq!(s.title, "Novi razgovor");

    let args = h.system(&s.id, "fake_args").await;
    let argv: Vec<&str> = args["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    for flag in ["--permission-prompt-tool=stdio", "--replay-user-messages", "--include-partial-messages", "--setting-sources=user,project,local", "--permission-mode=default"] {
        assert!(argv.contains(&flag), "{flag} missing from {argv:?}");
    }
    assert_eq!(args["init"]["sdkMcpServers"][0], "mymux");
    assert_eq!(args["init"]["promptSuggestions"], true);
    assert!(args["init"]["appendSystemPrompt"].as_str().unwrap().contains("mcp__mymux__session_list"));
    assert_eq!(args["entrypoint"], "sdk-ts");
    assert_eq!(args["checkpointing"], "true");

    let tools = h.system(&s.id, "fake_tools").await;
    assert_eq!(tools["server"]["name"], "mymux");
    let names: Vec<&str> = tools["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
    assert!(names.contains(&"browser_snapshot") && names.contains(&"browser_login") && names.contains(&"session_send"));

    let cmds = h.mgr.get_commands(&s.id).await.unwrap();
    assert_eq!(cmds[0].name, "help");
    let models = h.mgr.get_models(&s.id).await.unwrap();
    assert_eq!(models[0].label, "Haiku");
    assert_eq!(models[0].efforts, Some(vec![EffortLevel::Low, EffortLevel::High]));

    h.mgr.send(&s.id, "hello\n  world", vec![], false).unwrap();
    let uuid = h
        .until(|e| match e {
            AgentEvent::Message { msg, .. } if msg["type"] == "user" => msg["uuid"].as_str().map(String::from),
            _ => None,
        })
        .await;
    assert_eq!(h.said(&s.id, "echo:").await, "echo:hello\n  world");
    let m = h.meta(&s.id, |m| !m.running && m.cost_usd.is_some()).await;
    assert_eq!(m.title, "hello world");
    assert_eq!(m.sdk_session_id.as_deref(), Some("fake-session"));
    assert_eq!(m.model.as_deref(), Some("fake-model"));
    let m = h.meta(&s.id, |m| m.context.is_some()).await;
    assert_eq!(m.context.unwrap().tokens, 1000);
    // The CLI's replay of our own prompt is not shown twice.
    let replays = h.seen.iter().filter(|e| matches!(e, AgentEvent::Message { msg, .. } if msg["isReplay"] == true && msg["uuid"] == uuid.as_str())).count();
    assert_eq!(replays, 0);

    let usage = h.mgr.get_usage(&s.id).await.unwrap();
    assert_eq!(usage.email.as_deref(), Some("fake@example.com"));
    assert_eq!(usage.limits.len(), 1);
    assert_eq!(usage.limits[0].percent, 42);
    assert_eq!(usage.lines_added, 3);
    let mcp = h.mgr.get_mcp_status(&s.id).await.unwrap();
    assert_eq!(mcp[0].tools, vec!["browser_snapshot".to_string()]);
    assert_eq!(h.mgr.set_remote_control(&s.id, true).await.unwrap().as_deref(), Some("https://claude.ai/code/fake"));
    assert_eq!(h.mgr.meta_of(&s.id).unwrap().remote_url.as_deref(), Some("https://claude.ai/code/fake"));

    h.mgr.set_permission_mode(&s.id, "acceptEdits").await.unwrap();
    assert_eq!(h.mgr.meta_of(&s.id).unwrap().permission_mode, "acceptEdits");
    h.mgr.set_effort(&s.id, Some(EffortLevel::High)).await.unwrap();
    let c = h.system(&s.id, "fake_control").await;
    assert_eq!(c["request"]["subtype"], "set_permission_mode");
    let c = h.system(&s.id, "fake_control").await;
    assert_eq!(c["request"], serde_json::json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": "high" } }));
    h.mgr.close_session(&s.id);
    assert!(h.mgr.meta_of(&s.id).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn permissions_are_asked_and_answered() {
    let mut h = Harness::new();
    let s = h.open(false);
    h.mgr.send(&s.id, "perm", vec![], false).unwrap();
    let req = h.until(|e| if let AgentEvent::Permission(p) = e { Some(p.clone()) } else { None }).await;
    assert_eq!(req.tool_name, "Bash");
    assert_eq!(req.input["command"], "ls");
    assert_eq!(req.suggestions.as_ref().unwrap().len(), 1);
    h.mgr.answer_permission(&req.request_id, PermissionAnswer::Allow { updated_permissions: None, updated_input: None });
    h.until(|e| matches!(e, AgentEvent::PermissionResolved { request_id, .. } if *request_id == req.request_id).then_some(())).await;
    assert_eq!(h.said(&s.id, "perm:").await, "perm:allow::tu1");

    h.mgr.send(&s.id, "perm again", vec![], false).unwrap();
    let req = h.until(|e| if let AgentEvent::Permission(p) = e { Some(p.clone()) } else { None }).await;
    h.mgr.answer_permission(&req.request_id, PermissionAnswer::Deny { message: Some("  ".into()) });
    assert_eq!(h.said(&s.id, "perm:").await, "perm:deny:Korisnik je odbio:tu1");

    // The app's own tools are allowed without asking.
    h.mgr.send(&s.id, "auto", vec![], true).unwrap();
    assert_eq!(h.said(&s.id, "auto:").await, "auto:allow");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_permission_is_denied() {
    let mut h = Harness::new();
    let s = h.open(false);
    h.mgr.send(&s.id, "cancel", vec![], false).unwrap();
    let req = h.until(|e| if let AgentEvent::Permission(p) = e { Some(p.clone()) } else { None }).await;
    h.until(|e| matches!(e, AgentEvent::PermissionResolved { request_id, .. } if *request_id == req.request_id).then_some(())).await;
    assert_eq!(h.said(&s.id, "cancelled:").await, "cancelled:deny:Zahtjev prekinut");
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_messages_follow_the_turn() {
    let mut h = Harness::new();
    let s = h.open(false);
    h.mgr.send(&s.id, "slow one", vec![], false).unwrap();
    h.mgr.send(&s.id, "second", vec![], false).unwrap();
    h.mgr.send(&s.id, "third", vec![], false).unwrap();
    let m = h.mgr.meta_of(&s.id).unwrap();
    assert_eq!(m.queued.len(), 2);
    h.mgr.cancel_queued(&s.id, &m.queued[1].id).unwrap();
    assert_eq!(h.said(&s.id, "echo:").await, "echo:slow one");
    assert_eq!(h.said(&s.id, "echo:").await, "echo:second");
    let m = h.meta(&s.id, |m| !m.running && m.queued.is_empty()).await;
    assert_eq!(m.title, "slow one");

    // Stop leaves the queue alone.
    h.mgr.send(&s.id, "slow two", vec![], false).unwrap();
    h.mgr.send(&s.id, "waiting", vec![], false).unwrap();
    h.mgr.interrupt(&s.id).await.unwrap();
    h.said(&s.id, "echo:slow two").await;
    h.meta(&s.id, |m| !m.running).await;
    assert_eq!(h.mgr.meta_of(&s.id).unwrap().queued.len(), 1);
    let id = h.mgr.meta_of(&s.id).unwrap().queued[0].id.clone();
    h.mgr.send_queued_now(&s.id, &id).unwrap();
    assert_eq!(h.said(&s.id, "echo:").await, "echo:waiting");
}

#[tokio::test(flavor = "multi_thread")]
async fn session_and_browser_tools() {
    let mut h = Harness::new();
    let a = h.open(false);
    let b = h.open(true);
    h.mgr.rename_session(&b.id, "  Druga  ").await.unwrap();
    h.mgr.send(&a.id, "mcp:session_list", vec![], false).unwrap();
    let out = h.said(&a.id, "tool:").await;
    assert!(out.contains(&b.id) && out.contains("\"Druga\"") && out.contains("slobodan"), "{out}");
    assert!(!out.contains(&a.id));

    h.mgr.send(&a.id, "mcp:browser_snapshot", vec![], false).unwrap();
    let out = h.said(&a.id, "tool:").await;
    assert!(out.contains("URL: https://example.com/"), "{out}");
    assert!(out.contains("## Interaktivni elementi\n[e1] link"), "{out}");
    assert!(out.contains("## Struktura stranice\n- heading"), "{out}");
    assert!(h.seen.iter().any(|e| matches!(e, AgentEvent::BrowserActivity { session_id } if *session_id == a.id)));
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_prompts_and_crashes() {
    let mut h = Harness::new();
    let s = h.open(false);
    h.mgr.send(&s.id, "remote-echo", vec![], false).unwrap();
    let phone = h
        .until(|e| match e {
            AgentEvent::Message { msg, .. } if msg["isReplay"] == true => Some(msg["message"]["content"].clone()),
            _ => None,
        })
        .await;
    assert_eq!(phone, "from phone");
    h.said(&s.id, "echo:").await;
    assert_eq!(h.mgr.meta_of(&s.id).unwrap().title, "remote-echo");

    h.mgr.send(&s.id, "crash", vec![], false).unwrap();
    let err = h.until(|e| if let AgentEvent::Error { error, .. } = e { Some(error.clone()) } else { None }).await;
    assert!(err.contains("exited with code 3") && err.contains("boom"), "{err}");
    let m = h.meta(&s.id, |m| m.ended).await;
    assert!(!m.running);
    // The next prompt starts a new process that resumes the conversation.
    h.mgr.send(&s.id, "again", vec![], false).unwrap();
    let args = h.system(&s.id, "fake_args").await;
    assert!(args["args"].as_array().unwrap().iter().any(|a| a == "--resume=fake-session"));
    h.said(&s.id, "echo:again").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lazy_sessions_start_on_the_first_prompt() {
    let mut h = Harness::new();
    let s = h.open(true);
    assert!(s.asleep);
    assert!(h.mgr.get_commands(&s.id).await.unwrap_err().to_string().contains("Sesija miruje"));
    assert!(h.mgr.get_models(&s.id).await.is_err());
    h.mgr.set_thinking(&s.id, false).await.unwrap();
    assert!(h.mgr.meta_of(&s.id).unwrap().thinking_off);
    let img = ImageAttachment { media_type: "image/png".into(), data: "AAAA".into() };
    h.mgr.send(&s.id, "", vec![img], false).unwrap();
    let c = h.system(&s.id, "fake_control").await;
    assert_eq!(c["request"]["subtype"], "set_max_thinking_tokens");
    assert_eq!(c["request"]["max_thinking_tokens"], 0);
    h.said(&s.id, "echo:").await;
    assert_eq!(h.mgr.meta_of(&s.id).unwrap().title, "Slika");
    assert!(h.mgr.send("nope", "x", vec![], false).unwrap_err().to_string().contains("Nepoznata sesija nope"));
    h.mgr.close_all();
    assert!(h.mgr.session_ids().is_empty());
}
