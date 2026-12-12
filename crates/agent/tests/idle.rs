//! Idle sessions put their CLI to sleep (own process: it sets MYMUX_IDLE_MINUTES).

mod common;

use common::Harness;

#[tokio::test(flavor = "multi_thread")]
async fn idle_session_sleeps_and_wakes() {
    std::env::set_var("MYMUX_IDLE_MINUTES", "0.001");
    let mut h = Harness::new();
    let s = h.open(false);
    h.mgr.send(&s.id, "hi", vec![], false).unwrap();
    h.said(&s.id, "echo:hi").await;
    let m = h.meta(&s.id, |m| m.asleep).await;
    assert!(!m.ended && !m.running);
    h.mgr.send(&s.id, "back", vec![], false).unwrap();
    let args = h.system(&s.id, "fake_args").await;
    assert!(args["args"].as_array().unwrap().iter().any(|a| a == "--resume=fake-session"));
    h.said(&s.id, "echo:back").await;
}
