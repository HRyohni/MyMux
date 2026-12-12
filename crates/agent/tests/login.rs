//! browser_login asks through a card in the chat (AgentEvent::Login / answer_login), and
//! browser_console reads the panel's debug log. Own test binary: it points MYMUX_USER_DATA at a
//! temp folder for the saved login.

mod common;

use common::Harness;
use mymux_core::types::*;
use mymux_core::AgentEvent;

async fn ask_login(h: &mut Harness, session: &str) -> LoginRequest {
    h.mgr.send(session, r#"mcp:browser_login args:{"account":"acc"}"#, vec![], false).unwrap();
    h.until(|e| if let AgentEvent::Login(r) = e { Some(r.clone()) } else { None }).await
}

async fn resolved(h: &mut Harness, id: &str) {
    h.until(|e| matches!(e, AgentEvent::LoginResolved { request_id, .. } if request_id == id).then_some(())).await
}

#[tokio::test(flavor = "multi_thread")]
async fn login_card_and_console() {
    let dir = std::env::temp_dir().join(format!("mymux-login-test-{}", uuid::Uuid::new_v4()));
    std::env::set_var("MYMUX_USER_DATA", &dir);
    mymux_store::credentials::save_login("acc", "https://example.com/login", "bob", "s3cret").unwrap();

    let mut h = Harness::new();
    let s = h.open(false);

    // Turned down: nothing is typed.
    let req = ask_login(&mut h, &s.id).await;
    assert_eq!((req.session_id.as_str(), req.url.as_str()), (s.id.as_str(), "https://example.com/"));
    assert_eq!(req.account, LoginAccount { name: "acc".into(), origin: "https://example.com".into(), username: "bob".into() });
    assert!(!format!("{req:?}").contains("s3cret"));
    h.mgr.answer_login(&req.request_id, LoginAnswer::Deny);
    resolved(&mut h, &req.request_id).await;
    assert_eq!(h.said(&s.id, "tool:").await, "tool:Korisnik nije dopustio prijavu.");

    // Allowed once: the next sign-in asks again.
    let req = ask_login(&mut h, &s.id).await;
    h.mgr.answer_login(&req.request_id, LoginAnswer::Once);
    assert_eq!(h.said(&s.id, "tool:").await, "tool:Na stranici nema polja za prijavu.");

    // Stop turns down a card that is still waiting.
    let req = ask_login(&mut h, &s.id).await;
    h.mgr.interrupt(&s.id).await.unwrap();
    resolved(&mut h, &req.request_id).await;
    assert_eq!(h.said(&s.id, "tool:").await, "tool:Korisnik nije dopustio prijavu.");
    // Stop leaves queued messages alone, so the next prompt waits for the turn to end.
    h.meta(&s.id, |m| !m.running).await;
    // A late answer to a card that is gone does nothing.
    h.mgr.answer_login(&req.request_id, LoginAnswer::Once);

    // Allowed for the conversation: no more cards for this account.
    let req = ask_login(&mut h, &s.id).await;
    h.mgr.answer_login(&req.request_id, LoginAnswer::Session);
    assert_eq!(h.said(&s.id, "tool:").await, "tool:Na stranici nema polja za prijavu.");
    h.mgr.send(&s.id, r#"mcp:browser_login args:{"account":"acc"}"#, vec![], false).unwrap();
    assert_eq!(h.said(&s.id, "tool:").await, "tool:Na stranici nema polja za prijavu.");
    // It outlives a restart of the CLI process.
    h.meta(&s.id, |m| !m.running).await;
    h.mgr.send(&s.id, "crash", vec![], false).unwrap();
    h.meta(&s.id, |m| m.ended).await;
    h.mgr.send(&s.id, r#"mcp:browser_login args:{"account":"acc"}"#, vec![], false).unwrap();
    assert_eq!(h.said(&s.id, "tool:").await, "tool:Na stranici nema polja za prijavu.");
    assert_eq!(h.seen.iter().filter(|e| matches!(e, AgentEvent::Login(_))).count(), 4);

    // The debug log of the panel, formatted for Claude.
    h.mgr.send(&s.id, r#"mcp:browser_console args:{"clear":true}"#, vec![], false).unwrap();
    let out = h.said(&s.id, "tool:").await;
    assert!(out.contains("Stranica: Example (https://example.com/)"), "{out}");
    assert!(out.contains("[10:00:00] error boom  (https://example.com/app.js:3)"), "{out}");
    assert!(out.contains("[10:00:01] GET 404 Not Found https://example.com/api"), "{out}");

    // The approval belongs to that conversation; a card left open when its conversation closes is resolved.
    let b = h.open(false);
    let req = ask_login(&mut h, &b.id).await;
    h.mgr.close_session(&b.id);
    resolved(&mut h, &req.request_id).await;
    h.mgr.close_session(&s.id);
    let _ = std::fs::remove_dir_all(&dir);
}
