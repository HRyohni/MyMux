use super::*;
use std::fs::File;
use std::time::SystemTime;

const S1: &str = "11111111-1111-4111-8111-111111111111";
const S2: &str = "22222222-2222-4222-8222-222222222222";
const S3: &str = "33333333-3333-4333-8333-333333333333";

struct Fixture {
    _claude: tempfile::TempDir,
    _work: tempfile::TempDir,
    p: Projects,
    cwd: String,
    dir: PathBuf,
}

fn fixture() -> Fixture {
    let claude = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = util::real_path(work.path().to_str().unwrap());
    let p = Projects::at(claude.path());
    let dir = p.root.join(full_name(&cwd));
    std::fs::create_dir_all(&dir).unwrap();
    Fixture { _claude: claude, _work: work, p, cwd, dir }
}

fn line(v: Value) -> String {
    v.to_string() + "\n"
}

fn user(uuid: &str, parent: Option<&str>, text: &str, cwd: &str) -> String {
    line(json!({ "parentUuid": parent, "isSidechain": false, "type": "user", "message": { "role": "user", "content": text },
        "uuid": uuid, "timestamp": "2026-12-01T10:00:00.000Z", "cwd": cwd, "sessionId": S1, "gitBranch": "main" }))
}

fn assistant(uuid: &str, parent: &str, msg_id: &str, content: Value) -> String {
    line(json!({ "parentUuid": parent, "isSidechain": false, "type": "assistant",
        "message": { "id": msg_id, "role": "assistant", "content": content, "stop_reason": "end_turn" },
        "uuid": uuid, "timestamp": "2026-12-01T10:00:01.000Z", "sessionId": S1 }))
}

fn tool_result(uuid: &str, parent: &str, tool: &str) -> String {
    line(json!({ "parentUuid": parent, "isSidechain": false, "type": "user",
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool, "content": "ok" }] },
        "uuid": uuid, "timestamp": "2026-12-01T10:00:02.000Z", "sessionId": S1 }))
}

fn text(s: &str) -> Value {
    json!([{ "type": "text", "text": s }])
}

fn write(f: &Fixture, id: &str, body: &str, age_secs: u64) -> PathBuf {
    let p = f.dir.join(format!("{id}.jsonl"));
    std::fs::write(&p, body).unwrap();
    File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age_secs)).unwrap();
    p
}

fn conversation(cwd: &str) -> String {
    [
        line(json!({ "type": "queue-operation", "operation": "enqueue", "sessionId": S1 })),
        user("u1", None, "Prvo pitanje\nu dva reda", cwd),
        assistant("a1", "u1", "m1", text("Odgovor")),
        // An abandoned branch, older in the file than the live one.
        user("u2old", Some("a1"), "Stara grana", cwd),
        assistant("a2old", "u2old", "m2old", text("Stari odgovor")),
        user("u2", Some("a1"), "Drugo pitanje", cwd),
        line(json!({ "parentUuid": "u2", "type": "progress", "uuid": "p1", "sessionId": S1 })),
        line(json!({ "parentUuid": "p1", "type": "user", "isMeta": true, "message": { "role": "user", "content": "meta" }, "uuid": "meta1", "sessionId": S1 })),
        // Two parallel tool calls of one message; the first result branches off the chain.
        assistant("a3", "meta1", "m3", json!([{ "type": "tool_use", "id": "T1", "name": "Read", "input": {} }])),
        assistant("a3b", "a3", "m3", json!([{ "type": "tool_use", "id": "T2", "name": "Read", "input": {} }])),
        tool_result("r1", "a3", "T1"),
        tool_result("r2", "a3b", "T2"),
        assistant("a4", "r2", "m4", text("Gotovo, pronašao sam iglu u plastu")),
        line(json!({ "parentUuid": "a4", "isSidechain": true, "type": "user", "message": { "role": "user", "content": "side" }, "uuid": "side1", "sessionId": S1 })),
        line(json!({ "type": "summary", "summary": "AI sažetak", "leafUuid": "a4" })),
    ]
    .concat()
}

fn ids(m: &[HistoryMessage]) -> Vec<&str> {
    m.iter().map(|m| m.uuid.as_deref().unwrap_or_default()).collect()
}

#[test]
fn names_project_folders_like_the_cli() {
    assert!(is_uuid(S1) && !is_uuid("nope") && !is_uuid(&S1.replace('-', "x")));
    assert_eq!(sanitize(r"C:\Users\Kulen\projects\aimux"), "C--Users-Kulen-projects-aimux");
    assert_eq!(sanitize("a😀b"), "a--b");
    assert_eq!(hash36(r"C:\Users\Kulen\projects\aimux"), "tds6fk");
    let long = format!("C:\\{}č😀", "dugo ime mape ".repeat(16));
    let name = full_name(&long);
    assert!(name.ends_with("-d-2rk6xn") && name.len() == 207, "{name}");
    assert!(valid_dir_name("moj_projekt-1") && !valid_dir_name("nul") && !valid_dir_name("a/b"));
}

#[test]
fn reads_titles_and_prompts_from_the_ends() {
    assert_eq!(last_field(r#"{"customTitle":"a"} {"customTitle": "b\"c"}"#, "customTitle").as_deref(), Some("b\"c"));
    assert_eq!(first_field(r#"{"cwd":"C:\\x"} {"cwd":"y"}"#, "cwd").as_deref(), Some("C:\\x"));
    let mut fb = String::new();
    let cmd = json!({ "type": "user", "message": { "content": "<command-name>/model</command-name>" } });
    assert_eq!(prompt_title(&cmd, &mut fb), None);
    assert_eq!(fb, "/model");
    let bash = json!({ "type": "user", "message": { "content": "<bash-input> ls </bash-input>" } });
    assert_eq!(prompt_title(&bash, &mut fb).as_deref(), Some("! ls"));
    let long = json!({ "type": "user", "message": { "content": "x".repeat(250) } });
    assert_eq!(prompt_title(&long, &mut fb).unwrap().chars().count(), 201);
    let reminder = json!({ "type": "user", "message": { "content": "<system-reminder>x</system-reminder>" } });
    assert_eq!(prompt_title(&reminder, &mut fb), None);
}

#[test]
fn lists_sessions_newest_first_with_titles_tags_and_branches() {
    let f = fixture();
    let cwd = f.cwd.clone();
    write(&f, S1, &conversation(&cwd), 100);
    let s2 = [user("x1", None, "Samo prompt", &cwd), line(json!({ "type": "tag", "tag": "archived", "sessionId": S2 }))].concat();
    write(&f, S2, &s2, 10);
    // A subagent transcript in the project folder is not a conversation.
    let side = line(json!({ "parentUuid": null, "isSidechain": true, "type": "user", "message": { "content": "x" }, "uuid": "y", "sessionId": S3 }));
    write(&f, S3, &side, 5);
    std::fs::write(f.dir.join("not-a-session.jsonl"), "{}").unwrap();

    for limit in [0, 80] {
        let list = f.p.list(Some(&cwd), limit);
        assert_eq!(list.iter().map(|s| s.session_id.as_str()).collect::<Vec<_>>(), [S2, S1], "limit {limit}");
        let (a, b) = (&list[1], &list[0]);
        assert_eq!(a.summary, "AI sažetak");
        assert_eq!(a.first_prompt.as_deref(), Some("Prvo pitanje u dva reda"));
        assert_eq!((a.git_branch.as_deref(), a.cwd.as_deref(), a.custom_title.as_deref()), (Some("main"), Some(cwd.as_str()), None));
        assert_eq!(a.created_at, Some(1796119200000));
        assert_eq!((b.summary.as_str(), b.tag.as_deref()), ("Samo prompt", Some("archived")));
    }
    assert_eq!(f.p.list(Some(&cwd), 1).len(), 1);
    assert_eq!(f.p.list(None, 10).len(), 2);
    let other = tempfile::tempdir().unwrap();
    assert!(f.p.list(Some(other.path().to_str().unwrap()), 10).is_empty());
}

#[test]
fn rebuilds_the_latest_branch_with_parallel_tool_calls() {
    let f = fixture();
    write(&f, S1, &conversation(&f.cwd), 0);
    let m = f.p.messages(S1, Some(&f.cwd)).unwrap();
    assert_eq!(ids(&m), ["u1", "a1", "u2", "a3", "a3b", "r1", "r2", "a4"]);
    assert_eq!(m[0].message["content"], "Prvo pitanje\nu dva reda");
    assert_eq!((m[1].kind.as_str(), m[1].parent_tool_use_id.as_deref()), ("assistant", None));
    assert!(f.p.messages(S2, Some(&f.cwd)).unwrap().is_empty());
    assert!(f.p.messages("bad", None).unwrap().is_empty());
    assert_eq!(ids(&f.p.messages(S1, None).unwrap()).len(), 8);
}

#[test]
fn follows_compaction_and_queued_prompts() {
    let f = fixture();
    let c = &f.cwd;
    let body = [
        user("u1", None, "Staro", c),
        assistant("a1", "u1", "m1", text("Staro")),
        line(json!({ "parentUuid": null, "logicalParentUuid": "a1", "type": "system", "subtype": "compact_boundary", "uuid": "cb", "sessionId": S1 })),
        line(json!({ "parentUuid": "cb", "type": "user", "isCompactSummary": true, "message": { "role": "user", "content": "Sažetak" }, "uuid": "cs", "sessionId": S1 })),
        assistant("a2", "cs", "m2", text("Radim")),
        line(json!({ "parentUuid": "a2", "type": "attachment", "attachment": { "type": "queued_command", "prompt": "I još ovo" }, "uuid": "q1", "sessionId": S1 })),
        assistant("a3", "q1", "m3", text("Može")),
    ]
    .concat();
    write(&f, S1, &body, 0);
    let m = f.p.messages(S1, Some(c)).unwrap();
    assert_eq!(ids(&m), ["cs", "a2", "q1", "a3"]);
    assert_eq!((m[2].kind.as_str(), m[2].message["content"].as_str()), ("user", Some("I još ovo")));
}

#[test]
fn renames_tags_forks_and_deletes() {
    let f = fixture();
    let cwd = f.cwd.clone();
    let file = write(&f, S1, &conversation(&cwd), 0);
    std::fs::create_dir_all(f.dir.join(S1).join("subagents")).unwrap();

    f.p.rename(S1, "  Novi naslov ", Some(&cwd)).unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().ends_with(&format!("{{\"type\":\"custom-title\",\"customTitle\":\"Novi naslov\",\"sessionId\":\"{S1}\"}}\n")));
    assert!(f.p.rename(S1, " ", None).is_err());
    assert!(f.p.rename(S2, "x", Some(&cwd)).unwrap_err().to_string().contains("not found"));
    let info = f.p.info(S1, Some(&cwd)).unwrap();
    assert_eq!((info.summary.as_str(), info.custom_title.as_deref()), ("Novi naslov", Some("Novi naslov")));

    f.p.tag(S1, Some("archived"), None).unwrap();
    assert_eq!(f.p.info(S1, None).unwrap().tag.as_deref(), Some("archived"));
    f.p.tag(S1, None, Some(&cwd)).unwrap();
    assert_eq!(f.p.info(S1, None).unwrap().tag, None);
    assert!(f.p.tag(S1, Some("  "), None).is_err());

    let whole = f.p.fork(S1, Some(&cwd), None, None).unwrap();
    assert!(is_uuid(&whole) && whole != S1);
    let original = f.p.messages(S1, Some(&cwd)).unwrap();
    let copy = f.p.messages(&whole, Some(&cwd)).unwrap();
    assert_eq!(copy.len(), original.len());
    assert_eq!(copy.iter().map(|m| &m.message).collect::<Vec<_>>(), original.iter().map(|m| &m.message).collect::<Vec<_>>());
    assert!(copy.iter().all(|m| m.uuid.as_deref().is_some_and(is_uuid)));
    assert_eq!(f.p.info(&whole, Some(&cwd)).unwrap().custom_title.as_deref(), Some("Novi naslov (fork)"));
    let forked = std::fs::read_to_string(f.dir.join(format!("{whole}.jsonl"))).unwrap();
    let first: Value = serde_json::from_str(forked.lines().next().unwrap()).unwrap();
    assert_eq!((first["sessionId"].as_str(), first["forkedFrom"]["messageUuid"].as_str(), first["parentUuid"].is_null()), (Some(whole.as_str()), Some("u1"), true));
    assert!(!forked.contains("\"side1\"") && !forked.contains("\"type\":\"progress\""));

    let part = f.p.fork(S1, Some(&cwd), Some("a1"), Some("Grana")).unwrap();
    let pm = f.p.messages(&part, None).unwrap();
    assert_eq!(pm.iter().map(|m| m.message["content"].clone()).collect::<Vec<_>>(), [json!("Prvo pitanje\nu dva reda"), text("Odgovor")]);
    assert_eq!(f.p.info(&part, None).unwrap().summary, "Grana");
    assert!(f.p.fork(S1, None, Some("nema"), None).is_err());

    f.p.delete(S1, Some(&cwd)).unwrap();
    assert!(!file.exists() && !f.dir.join(S1).exists());
    assert!(f.p.delete(S1, Some(&cwd)).is_err());
    assert!(f.p.delete("x", None).is_err());
}

#[test]
fn searches_and_reads_subagents() {
    let f = fixture();
    write(&f, S1, &conversation(&f.cwd), 0);
    let hits = f.p.search("IGLU", Some(&f.cwd));
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].session_id.as_str(), hits[0].title.as_str()), (S1, "AI sažetak"));
    assert!(hits[0].snippet.contains("pronašao sam iglu"), "{}", hits[0].snippet);
    assert!(f.p.search("x", None).is_empty());

    let sub = f.dir.join(S1).join("subagents").join("nested");
    std::fs::create_dir_all(&sub).unwrap();
    let body = [
        line(json!({ "parentUuid": null, "isSidechain": true, "type": "user", "message": { "role": "user", "content": "Zadatak" }, "uuid": "s1", "agentId": "abc" })),
        line(json!({ "parentUuid": "s1", "isSidechain": true, "type": "assistant", "message": { "role": "assistant", "content": text("Gotovo") }, "uuid": "s2", "agentId": "abc" })),
    ]
    .concat();
    std::fs::write(sub.join("agent-abc.jsonl"), body).unwrap();
    let all = f.p.subagents(S1, Some(&f.cwd), &["abc".into(), "missing".into()]);
    assert_eq!(all.keys().collect::<Vec<_>>(), ["abc"]);
    assert_eq!(ids(&all["abc"]), ["s1", "s2"]);
}

/// Read-only smoke test against the real ~/.claude/projects: `cargo test -p mymux-store -- --ignored`.
#[test]
#[ignore]
fn reads_the_real_projects_folder() {
    use sha1::{Digest, Sha1};
    let p = Projects { root: util::claude_dir().join("projects"), name_override: None };
    let dir = std::env::var("MYMUX_TEST_DIR").ok();
    if let Ok(id) = std::env::var("MYMUX_TEST_SESSION") {
        for m in p.messages(&id, None).unwrap() {
            println!("ID {}:{}", m.kind, m.uuid.unwrap_or_default());
        }
        return;
    }
    let list = p.list(dir.as_deref(), 40);
    for s in &list {
        let m = p.messages(&s.session_id, s.cwd.as_deref()).unwrap();
        let ids = m.iter().map(|x| format!("{}:{}", x.kind, x.uuid.as_deref().unwrap_or_default())).collect::<Vec<_>>().join(",");
        let h: String = Sha1::digest(ids.as_bytes()).iter().take(5).map(|b| format!("{b:02x}")).collect();
        let row = json!([s.session_id, s.summary, s.custom_title, s.first_prompt, s.git_branch, s.cwd, s.tag, s.created_at, s.last_modified, m.len(), h]);
        println!("ROW {row}");
    }
    assert!(!list.is_empty());
}
