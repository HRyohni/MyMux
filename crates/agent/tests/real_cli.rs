//! Smoke test against the real Claude Code CLI (costs a few haiku turns):
//! `cargo test -p mymux-agent --test real_cli -- --ignored --nocapture`

mod common;

use common::Harness;
use mymux_core::types::*;
use mymux_core::AgentEvent;

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn real_cli_round_trip() {
    let dir = std::env::temp_dir().join(format!("mymux-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = Harness::real();
    let s = h
        .mgr
        .create_session(CreateSessionOptions { cwd: dir.to_string_lossy().into_owned(), model: Some("haiku".into()), permission_mode: Some("default".into()), ..Default::default() })
        .unwrap();

    // initialize answered: commands and models come from its reply.
    let cmds = h.mgr.get_commands(&s.id).await.unwrap();
    let models = h.mgr.get_models(&s.id).await.unwrap();
    println!("{} commands, models: {:?}", cmds.len(), models.iter().map(|m| &m.value).collect::<Vec<_>>());
    assert!(!cmds.is_empty() && !models.is_empty());

    // The in-process MCP server gets connected over mcp_message shortly after initialize.
    let mut ours = None;
    for _ in 0..50 {
        let mcp = h.mgr.get_mcp_status(&s.id).await.unwrap();
        ours = mcp.into_iter().find(|m| m.name == "mymux" && m.status == "connected");
        if ours.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let ours = ours.expect("mymux server connected");
    println!("mymux: {} {:?} tools={}", ours.status, ours.version, ours.tools.len());
    assert_eq!(ours.status, "connected");
    assert!(ours.tools.iter().any(|t| t == "browser_snapshot"));

    h.mgr.send(&s.id, "Reply with just OK", vec![], false).unwrap();
    let result = h.until(|e| match e {
        AgentEvent::Message { msg, .. } if msg["type"] == "result" => Some(msg.clone()),
        _ => None,
    })
    .await;
    println!("result: {}", result["result"]);
    assert!(result["result"].as_str().unwrap_or_default().contains("OK"));
    let streamed = h.seen.iter().filter(|e| matches!(e, AgentEvent::Message { msg, .. } if msg["type"] == "stream_event")).count();
    assert!(streamed > 0, "no partial messages");
    let m = h.meta(&s.id, |m| m.context.is_some()).await;
    println!("session {:?} model {:?} cost {:?} context {:?}", m.sdk_session_id, m.model, m.cost_usd, m.context);
    assert!(m.sdk_session_id.is_some());

    h.mgr
        .send(&s.id, "Use the Write tool to create the file ok.txt in the current directory containing just: hi. Use no other tool, then reply done.", vec![], false)
        .unwrap();
    let req = h.until(|e| if let AgentEvent::Permission(p) = e { Some(p.clone()) } else { None }).await;
    println!("permission: {} {}", req.tool_name, req.input);
    assert_eq!(req.tool_name, "Write");
    h.mgr.answer_permission(&req.request_id, PermissionAnswer::Allow { updated_permissions: None, updated_input: None });
    let result = h.until(|e| match e {
        AgentEvent::Message { msg, .. } if msg["type"] == "result" => Some(msg.clone()),
        _ => None,
    })
    .await;
    println!("result: {}", result["result"]);
    let written = std::fs::read_to_string(dir.join("ok.txt")).unwrap_or_default();
    h.mgr.close_all();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(written.trim(), "hi");
}
