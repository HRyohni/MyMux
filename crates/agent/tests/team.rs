//! "Voditelj": a lead starts workers through its MCP tools, workers report with report_status,
//! decisions wait for the human, done reports reach the lead, and the worker limit holds.

mod common;

use common::Harness;
use mymux_core::team::{Team, TeamChange, TeamRole, WorkState};
use mymux_core::types::*;
use mymux_core::AgentEvent;

fn open_lead(h: &Harness, team: &str) -> SessionMeta {
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    h.mgr.create_session(CreateSessionOptions { cwd, lazy: true, title: Some("Vođa".into()), team: Some(TeamRole::lead(team)), ..Default::default() }).unwrap()
}

/// A worker prompt that makes the fake CLI call report_status with `args` (JSON without spaces).
fn spawn_cmd(name: &str, report: &str, extra: &str) -> String {
    let inner = report.replace('"', "\\\"");
    // The fake splits prompts on whitespace, so spaces inside the JSON are written as escapes.
    let sp = format!("{}u0020", char::from(92));
    format!(r#"mcp:worker_spawn args:{{"name":"{name}","task":"Zadatak{sp}{name}","prompt":"mcp:report_status{sp}args:{inner}"{extra}}}"#)
}

async fn team_until(h: &mut Harness, mut f: impl FnMut(&Team, &TeamChange) -> bool) -> Team {
    h.until(|e| match e {
        AgentEvent::Team { team, change } if f(team, change) => Some((**team).clone()),
        _ => None,
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn lead_spawns_workers_that_report_back() {
    let mut h = Harness::new();
    let lead = open_lead(&h, "T1");
    // Only the lead has the lead tools; the tool list shows up in the fake's init message.
    h.mgr.send(&lead.id, "hello", vec![], false).unwrap();
    let args = h.system(&lead.id, "fake_args").await;
    let tools = h.system(&lead.id, "fake_tools").await;
    let names: Vec<String> = tools["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
    assert!(names.contains(&"worker_spawn".to_string()) && names.contains(&"task_list".to_string()) && !names.contains(&"report_status".to_string()), "{names:?}");
    let prompt = args["init"]["appendSystemPrompt"].as_str().unwrap_or_default();
    assert!(prompt.contains("voditelj tima") && prompt.contains("mymux.exe") && prompt.contains("PID"), "the lead gets the protocol and the safety rule");
    h.meta(&lead.id, |m| !m.running).await;

    // A worker that reports done: the report goes to the lead as a compact message.
    h.mgr.send(&lead.id, &spawn_cmd("Store", r#"{"state":"done","step":"kraj","outcome":"datoteka_zapisana","risks":["nema"]}"#, ""), vec![], false).unwrap();
    let spawned = team_until(&mut h, |_, c| matches!(c, TeamChange::WorkerSpawned { .. })).await;
    let w = spawned.workers[0].clone();
    assert_eq!((w.id.as_str(), w.name.as_str(), w.permission_mode.as_str()), ("w1", "Store", "default"));
    assert_eq!(h.said(&lead.id, "tool:").await, "tool:Radnik w1 (Store) pokrenut sa zadatkom t1.");
    let done = team_until(&mut h, |t, c| matches!(c, TeamChange::StatusReported { .. }) && t.workers[0].status.state == WorkState::Done).await;
    assert_eq!(done.workers[0].status.outcome.as_deref(), Some("datoteka_zapisana"));
    assert_eq!(done.done_count(), (1, 1));
    let back = h.said(&lead.id, "echo:[mymux · radnik").await;
    assert!(back.contains("(w1, zadatak t1) · done") && back.contains("Ishod: datoteka_zapisana") && back.contains("Rizici: nema"), "{back}");

    // A worker's worker tools: report_status only.
    let tools = h
        .seen
        .iter()
        .find_map(|e| match e {
            AgentEvent::Message { session_id, msg } if *session_id == w.session_id && msg["subtype"] == "fake_tools" => Some(msg.clone()),
            _ => None,
        })
        .unwrap();
    assert!(tools["names"].as_array().unwrap().iter().any(|n| n == "report_status"));
    assert!(!tools["names"].as_array().unwrap().iter().any(|n| n == "worker_spawn"));
    h.mgr.close_session(&lead.id);
    h.mgr.close_session(&w.session_id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_blocks_the_worker_until_the_human_picks() {
    let mut h = Harness::new();
    let lead = open_lead(&h, "T2");
    let report = r#"{"state":"needs_decision","step":"biram_format","decision":{"question":"SQL_ili_JSON?","options":["SQL","JSON"]}}"#;
    h.mgr.send(&lead.id, &spawn_cmd("Store", report, ""), vec![], false).unwrap();
    let t = team_until(&mut h, |t, _| t.workers.first().is_some_and(|w| w.status.state == WorkState::NeedsDecision)).await;
    let d = t.workers[0].status.decision.clone().unwrap();
    assert!(d.live);
    assert_eq!(d.options, ["SQL", "JSON"]);
    let wsid = t.workers[0].session_id.clone();
    // Out of range is refused; the call still waits.
    assert!(h.mgr.answer_decision("T2", "w1", 5).is_err());
    h.mgr.answer_decision("T2", "w1", 1).unwrap();
    assert_eq!(h.said(&wsid, "tool:").await, "tool:Korisnik je odabrao: JSON");
    let after = h.mgr.team("T2").unwrap();
    assert_eq!(after.workers[0].status.state, WorkState::Running);
    assert!(after.workers[0].status.decision.is_none());
    assert!(after.feed.iter().any(|f| f.text.contains("JSON")));

    // Stop all: the worker is closed and counts as stopped, the node stays.
    h.mgr.stop_team("T2").await.unwrap();
    team_until(&mut h, |_, c| matches!(c, TeamChange::WorkerStopped { .. })).await;
    assert!(h.mgr.meta_of(&wsid).is_none());
    assert_eq!(h.mgr.team("T2").unwrap().workers[0].status.state, WorkState::Stopped);
    h.mgr.close_session(&lead.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_worker_limit_and_dependencies_hold() {
    let mut h = Harness::new();
    h.mgr.set_max_workers(2);
    let lead = open_lead(&h, "T3");
    let running = r#"{"state":"running","step":"radim"}"#;
    // The second worker waits for the first; the third is over the limit.
    let cmd = format!("{} {} {}", spawn_cmd("A", running, ""), spawn_cmd("B", running, r#","depends_on":["t1"]"#), spawn_cmd("C", running, ""));
    h.mgr.send(&lead.id, &cmd, vec![], false).unwrap();
    assert_eq!(h.said(&lead.id, "tool:").await, "tool:Radnik w1 (A) pokrenut sa zadatkom t1.");
    assert!(h.said(&lead.id, "tool:").await.contains("počinje kad završe"));
    let over = h.said(&lead.id, "tool:").await;
    assert!(over.contains("najviše je 2"), "{over}");
    let t = h.mgr.team("T3").unwrap();
    assert_eq!(t.workers.len(), 2);
    assert_eq!(t.workers[1].status.state, WorkState::Waiting);
    assert_eq!(t.tasks[1].depends_on, ["t1"]);
    // Bad reports are tool errors for the worker.
    let w1 = t.workers[0].session_id.clone();
    h.mgr.send(&w1, r#"mcp:report_status args:{"state":"done","step":"x"}"#, vec![], false).unwrap();
    assert!(h.said(&w1, "tool:done traži outcome").await.contains("outcome"));
    // Done releases the dependent task, which starts with the outcome in its prompt.
    h.mgr.send(&w1, r#"mcp:report_status args:{"state":"done","step":"x","outcome":"prvi_gotov"}"#, vec![], false).unwrap();
    let t = team_until(&mut h, |t, _| t.workers.get(1).is_some_and(|w| w.status.state == WorkState::Running)).await;
    let w2 = t.workers[1].session_id.clone();
    let echo = h.said(&w2, "echo:").await;
    assert!(echo.contains("prvi_gotov"), "{echo}");
    h.mgr.send(&lead.id, "mcp:task_list", vec![], false).unwrap();
    let list = h.said(&lead.id, "tool:1/2 gotovo").await;
    assert!(list.contains("w2 t2 [B]"), "{list}");
    h.mgr.close_all();
}
