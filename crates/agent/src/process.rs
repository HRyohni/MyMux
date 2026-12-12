//! One Claude Code CLI process speaking the stream-json control protocol (ProcessTransport + the
//! request plumbing of Query in the TypeScript SDK).

use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

/// The SDK version whose CLI contract this crate follows; the CLI reads it from the environment.
pub const SDK_VERSION: &str = "0.3.296";

/// How long a closed process gets to exit on its own after stdin is closed.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
const STDERR_TAIL: usize = 2048;

/// Everything the CLI needs at launch (flags) or in its `initialize` request.
#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub cwd: String,
    pub resume: Option<String>,
    pub permission_mode: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// `--mcp-config` servers (stdio/http/sse); in-process servers go in `sdk_mcp_servers`.
    pub mcp_servers: Map<String, Value>,
    /// Names of the in-process MCP servers answered over `mcp_message`.
    pub sdk_mcp_servers: Vec<String>,
    pub append_system_prompt: Option<String>,
    pub prompt_suggestions: bool,
    pub per_task_stop_affordance: bool,
    pub file_checkpointing: bool,
}

/// Command line flags, in the order the SDK builds them.
pub fn build_args(o: &CliOptions) -> Vec<String> {
    let mut a: Vec<String> = ["--output-format", "stream-json", "--verbose", "--input-format", "stream-json"]
        .map(String::from)
        .to_vec();
    if let Some(e) = &o.effort {
        a.push(format!("--effort={e}"));
    }
    if let Some(m) = &o.model {
        a.push(format!("--model={m}"));
    }
    a.push("--permission-prompt-tool=stdio".into());
    if let Some(r) = &o.resume {
        a.push(format!("--resume={r}"));
    }
    if !o.mcp_servers.is_empty() {
        a.push("--mcp-config".into());
        a.push(json!({ "mcpServers": o.mcp_servers }).to_string());
    }
    a.push("--setting-sources=user,project,local".into());
    a.push(format!("--permission-mode={}", o.permission_mode));
    a.push("--allow-dangerously-skip-permissions".into());
    a.push("--include-hook-events".into());
    a.push("--include-partial-messages".into());
    a.push("--replay-user-messages".into());
    a
}

/// The first control request; prompt suggestions, the stop affordance and the system prompt are not flags.
pub fn initialize_request(o: &CliOptions) -> Value {
    let mut r = json!({ "subtype": "initialize" });
    if !o.sdk_mcp_servers.is_empty() {
        r["sdkMcpServers"] = json!(o.sdk_mcp_servers);
    }
    if let Some(p) = &o.append_system_prompt {
        r["appendSystemPrompt"] = json!(p);
    }
    if o.prompt_suggestions {
        r["promptSuggestions"] = json!(true);
    }
    if o.per_task_stop_affordance {
        r["perTaskStopAffordance"] = json!(true);
    }
    r
}

/// Environment changes the SDK makes before spawning: (name, Some(value)) sets, None removes.
pub fn env_changes(o: &CliOptions) -> Vec<(&'static str, Option<String>)> {
    let mut v = vec![
        ("NODE_OPTIONS", None),
        ("DEBUG", None),
        ("CLAUDE_CODE_QUESTION_EXTENDED", None),
        ("CLAUDE_CODE_QUESTION_OPTIONAL_DESCRIPTIONS", None),
        ("CLAUDE_CODE_AGENT_PROGRESS_SUMMARIES", None),
    ];
    if std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_none() {
        v.push(("CLAUDE_CODE_ENTRYPOINT", Some("sdk-ts".into())));
    }
    if std::env::var_os("CLAUDE_AGENT_SDK_VERSION").is_none() {
        v.push(("CLAUDE_AGENT_SDK_VERSION", Some(SDK_VERSION.into())));
    }
    if o.file_checkpointing {
        v.push(("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", Some("true".into())));
    }
    if std::env::var_os("CLAUDE_CODE_SDK_READS_SESSION_STATE").is_none() {
        v.push(("CLAUDE_CODE_SDK_READS_SESSION_STATE", Some("1".into())));
    }
    v
}

/// The program to run and the arguments that go before the CLI's own: `MYMUX_CLAUDE_PATH`, else
/// `claude(.exe)` on PATH or in ~/.local/bin, else `claude.cmd` through `cmd /c`.
pub fn resolve_cli() -> Result<(PathBuf, Vec<String>)> {
    if let Some(p) = std::env::var_os("MYMUX_CLAUDE_PATH").filter(|p| !p.is_empty()) {
        return Ok(wrap_cmd(PathBuf::from(p)));
    }
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let home_bin = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(".local").join("bin"));
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    for name in names {
        for d in dirs.iter().chain(home_bin.iter()) {
            let p = d.join(name);
            if p.is_file() {
                return Ok(wrap_cmd(p));
            }
        }
    }
    Err(anyhow!(mymux_core::t("Claude Code nije pronađen. Instaliraj ga (claude) ili postavi MYMUX_CLAUDE_PATH.")))
}

fn wrap_cmd(p: PathBuf) -> (PathBuf, Vec<String>) {
    let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    if cfg!(windows) && matches!(ext.as_deref(), Some("cmd" | "bat")) {
        return (PathBuf::from("cmd"), vec!["/d".into(), "/s".into(), "/c".into(), p.to_string_lossy().into_owned()]);
    }
    (p, vec![])
}

/// What the CLI sends that is not a reply to one of our requests.
#[derive(Debug)]
pub enum Incoming {
    Message(Value),
    /// `request` holds `subtype` and the request's fields.
    ControlRequest { request_id: String, request: Value },
    ControlCancel { request_id: String },
    /// The process is gone; the error is None for a clean exit or one we asked for.
    Exited(Option<String>),
}

/// Splits one stdout line into a control response or something for the reader. None for noise.
pub fn classify(line: &str) -> Option<Line> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    Some(match v.get("type").and_then(Value::as_str) {
        Some("control_response") => {
            let r = v.get("response").cloned().unwrap_or(Value::Null);
            let id = r.get("request_id").and_then(Value::as_str).unwrap_or_default().to_string();
            let res = if r.get("subtype").and_then(Value::as_str) == Some("success") {
                Ok(r.get("response").cloned().unwrap_or(Value::Null))
            } else {
                Err(r.get("error").and_then(Value::as_str).unwrap_or("control request failed").to_string())
            };
            Line::Response(id, res)
        }
        Some("control_request") => Line::Incoming(Incoming::ControlRequest {
            request_id: v.get("request_id").and_then(Value::as_str).unwrap_or_default().to_string(),
            request: v.get("request").cloned().unwrap_or(Value::Null),
        }),
        Some("control_cancel_request") => Line::Incoming(Incoming::ControlCancel {
            request_id: v.get("request_id").and_then(Value::as_str).unwrap_or_default().to_string(),
        }),
        Some("keep_alive") | Some("transcript_mirror") => return None,
        _ => Line::Incoming(Incoming::Message(v)),
    })
}

#[derive(Debug)]
pub enum Line {
    Response(String, std::result::Result<Value, String>),
    Incoming(Incoming),
}

pub fn control_request(request_id: &str, request: &Value) -> String {
    json!({ "type": "control_request", "request_id": request_id, "request": request }).to_string()
}

pub fn control_response(request_id: &str, result: std::result::Result<Value, String>) -> String {
    match result {
        Ok(r) => json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": r } }),
        Err(e) => json!({ "type": "control_response", "response": { "subtype": "error", "request_id": request_id, "error": e } }),
    }
    .to_string()
}

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<std::result::Result<Value, String>>>>>;

pub type Spawned = (CliProcess, mpsc::UnboundedReceiver<Incoming>, Reply);

/// A running CLI. Dropping it closes stdin and kills the process shortly after.
pub struct CliProcess {
    stdin: Mutex<Option<mpsc::UnboundedSender<String>>>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    kill: Mutex<Option<oneshot::Sender<()>>>,
    next_id: AtomicU64,
    pid: Option<u32>,
}

impl CliProcess {
    /// Starts the CLI in `opts.cwd` and writes `initialize` before anything else. Returns the
    /// process, what it sends (ending with `Incoming::Exited`) and the reply to `initialize`.
    pub fn spawn(opts: &CliOptions) -> Result<Spawned> {
        let (program, prefix) = resolve_cli()?;
        Self::spawn_with(&program, &prefix, opts)
    }

    pub fn spawn_with(program: &Path, prefix: &[String], opts: &CliOptions) -> Result<Spawned> {
        let mut cmd = Command::new(program);
        cmd.args(prefix).args(build_args(opts));
        if !opts.cwd.is_empty() {
            cmd.current_dir(&opts.cwd);
        }
        for (k, v) in env_changes(opts) {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        tracing::debug!("spawning {} {:?}", program.display(), build_args(opts));
        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow!("{}: {e}", mymux_core::tv("Claude Code se nije pokrenuo ({path})", &[("path", &program.display())])))?;
        let pid = child.id();
        let tag = pid.map(|p| p.to_string()).unwrap_or_default();

        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<String>();
        let mut stdin = child.stdin.take().expect("piped stdin");
        tokio::spawn(async move {
            while let Some(line) = in_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                let _ = stdin.flush().await;
            }
        });

        let tail = Arc::new(Mutex::new(String::new()));
        let stderr = child.stderr.take().expect("piped stderr");
        let (tail2, tag2) = (tail.clone(), tag.clone());
        let stderr_done = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                tracing::warn!("[claude {tag2}] {}", l.trim_end());
                let mut t = tail2.lock().unwrap();
                t.push_str(&l);
                t.push('\n');
                if t.len() > 2 * STDERR_TAIL {
                    let cut = t.len() - STDERR_TAIL;
                    let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                    t.drain(..cut);
                }
            }
        });

        let stdout = child.stdout.take().expect("piped stdout");
        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let (exit_tx, exit_rx) = oneshot::channel::<Option<std::process::ExitStatus>>();
        tokio::spawn(async move {
            let status = tokio::select! {
                s = child.wait() => s.ok(),
                _ = kill_rx => { let _ = child.kill().await; None }
            };
            let _ = exit_tx.send(status);
        });

        let pending: Pending = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let (pending2, closed2) = (pending.clone(), closed.clone());
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if l.trim().is_empty() {
                    continue;
                }
                match classify(&l) {
                    Some(Line::Response(id, res)) => {
                        if let Some(tx) = pending2.lock().unwrap().remove(&id) {
                            let _ = tx.send(res);
                        }
                    }
                    Some(Line::Incoming(m)) => {
                        let _ = out_tx.send(m);
                    }
                    None => tracing::debug!("[claude {tag}] non-protocol stdout: {}", l.chars().take(200).collect::<String>()),
                }
            }
            let status = exit_rx.await.ok().flatten();
            let _ = stderr_done.await;
            let gone = mymux_core::t("Claude Code proces je završio");
            for (_, tx) in pending2.lock().unwrap().drain() {
                let _ = tx.send(Err(gone.clone()));
            }
            let err = if closed2.load(Ordering::SeqCst) {
                None
            } else {
                let tail = tail.lock().unwrap().trim().to_string();
                let tail = if tail.is_empty() { String::new() } else { format!(". stderr: {}", last_chars(&tail, STDERR_TAIL)) };
                match status.map(|s| s.code()) {
                    Some(Some(0)) | None => None,
                    Some(Some(c)) => Some(format!("Claude Code process exited with code {c}{tail}")),
                    Some(None) => Some(format!("Claude Code process terminated by signal{tail}")),
                }
            };
            let _ = out_tx.send(Incoming::Exited(err));
        });

        let proc = Self { stdin: Mutex::new(Some(in_tx)), pending, closed, kill: Mutex::new(Some(kill_tx)), next_id: AtomicU64::new(1), pid };
        let init = proc.start_request(initialize_request(opts));
        Ok((proc, out_rx, init))
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn write(&self, line: String) -> Result<()> {
        let tx = self.stdin.lock().unwrap();
        match tx.as_ref() {
            Some(tx) if tx.send(line).is_ok() => Ok(()),
            _ => Err(anyhow!(mymux_core::t("Claude Code proces je završio"))),
        }
    }

    /// Writes a control request right away (so it keeps its place among writes) and returns the reply channel.
    pub fn start_request(&self, request: Value) -> Reply {
        let id = format!("r{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        if let Err(e) = self.write(control_request(&id, &request)) {
            if let Some(tx) = self.pending.lock().unwrap().remove(&id) {
                let _ = tx.send(Err(e.to_string()));
            }
        }
        rx
    }

    /// Sends a control request and waits for its `response` payload.
    pub async fn request(&self, request: Value) -> Result<Value> {
        wait_reply(self.start_request(request)).await
    }

    /// Answers a control request from the CLI.
    pub fn respond(&self, request_id: &str, result: std::result::Result<Value, String>) {
        let _ = self.write(control_response(request_id, result));
    }

    /// Writes a user message (or any other stdin message) as one JSON line.
    pub fn send(&self, msg: &Value) -> Result<()> {
        self.write(msg.to_string())
    }

    /// True once `close` was called.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Closes stdin so the CLI exits by itself; kills it if it is still running after a grace period.
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stdin.lock().unwrap().take();
        if let Some(kill) = self.kill.lock().unwrap().take() {
            match tokio::runtime::Handle::try_current() {
                Ok(h) => {
                    h.spawn(async move {
                        tokio::time::sleep(CLOSE_GRACE).await;
                        let _ = kill.send(());
                    });
                }
                Err(_) => {
                    let _ = kill.send(());
                }
            }
        }
    }
}

impl Drop for CliProcess {
    fn drop(&mut self) {
        self.close();
    }
}

/// The reply to a control request: the `response` payload or the CLI's error text.
pub type Reply = oneshot::Receiver<std::result::Result<Value, String>>;

/// Waits for a reply started with `start_request`.
pub async fn wait_reply(rx: Reply) -> Result<Value> {
    match rx.await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(anyhow!(e)),
        Err(_) => Err(anyhow!(mymux_core::t("Claude Code proces je završio"))),
    }
}

fn last_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = s.char_indices().nth(count - n).map(|(i, _)| i).unwrap_or(0);
    &s[skip..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> CliOptions {
        CliOptions {
            cwd: "C:/x".into(),
            permission_mode: "default".into(),
            sdk_mcp_servers: vec!["mymux".into()],
            prompt_suggestions: true,
            per_task_stop_affordance: true,
            file_checkpointing: true,
            append_system_prompt: Some("hi".into()),
            ..Default::default()
        }
    }

    #[test]
    fn args_follow_the_sdk() {
        let mut o = opts();
        o.model = Some("haiku".into());
        o.effort = Some("high".into());
        o.resume = Some("abc".into());
        o.mcp_servers.insert("x".into(), json!({ "type": "http", "url": "http://h" }));
        let a = build_args(&o);
        assert_eq!(&a[..5], &["--output-format", "stream-json", "--verbose", "--input-format", "stream-json"]);
        assert_eq!(
            &a[5..],
            &[
                "--effort=high",
                "--model=haiku",
                "--permission-prompt-tool=stdio",
                "--resume=abc",
                "--mcp-config",
                r#"{"mcpServers":{"x":{"type":"http","url":"http://h"}}}"#,
                "--setting-sources=user,project,local",
                "--permission-mode=default",
                "--allow-dangerously-skip-permissions",
                "--include-hook-events",
                "--include-partial-messages",
                "--replay-user-messages",
            ]
        );
        assert!(!build_args(&opts()).iter().any(|x| x == "--mcp-config"));
    }

    #[test]
    fn initialize_carries_sdk_servers_and_options() {
        assert_eq!(
            initialize_request(&opts()),
            json!({ "subtype": "initialize", "sdkMcpServers": ["mymux"], "appendSystemPrompt": "hi", "promptSuggestions": true, "perTaskStopAffordance": true })
        );
        let env = env_changes(&opts());
        assert!(env.contains(&("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", Some("true".into()))));
        assert!(env.contains(&("NODE_OPTIONS", None)));
    }

    #[test]
    fn classifies_lines() {
        match classify(r#"{"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{"a":1}}}"#) {
            Some(Line::Response(id, Ok(v))) => assert_eq!((id.as_str(), v), ("r1", json!({ "a": 1 }))),
            other => panic!("{other:?}"),
        }
        match classify(r#"{"type":"control_response","response":{"subtype":"error","request_id":"r2","error":"nope"}}"#) {
            Some(Line::Response(id, Err(e))) => assert_eq!((id.as_str(), e.as_str()), ("r2", "nope")),
            other => panic!("{other:?}"),
        }
        match classify(r#"{"type":"control_request","request_id":"c1","request":{"subtype":"can_use_tool","tool_name":"Bash"}}"#) {
            Some(Line::Incoming(Incoming::ControlRequest { request_id, request })) => {
                assert_eq!(request_id, "c1");
                assert_eq!(request["tool_name"], "Bash");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(classify(r#"{"type":"control_cancel_request","request_id":"c1"}"#), Some(Line::Incoming(Incoming::ControlCancel { .. }))));
        assert!(classify(r#"{"type":"keep_alive"}"#).is_none());
        assert!(classify("not json").is_none());
        assert!(matches!(classify(r#"{"type":"assistant"}"#), Some(Line::Incoming(Incoming::Message(_)))));
    }

    #[test]
    fn encodes_control_messages() {
        let v: Value = serde_json::from_str(&control_request("r1", &json!({ "subtype": "interrupt" }))).unwrap();
        assert_eq!(v, json!({ "type": "control_request", "request_id": "r1", "request": { "subtype": "interrupt" } }));
        let v: Value = serde_json::from_str(&control_response("c1", Ok(json!({ "behavior": "allow" })))).unwrap();
        assert_eq!(v, json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "c1", "response": { "behavior": "allow" } } }));
        let v: Value = serde_json::from_str(&control_response("c2", Err("bad".into()))).unwrap();
        assert_eq!(v["response"], json!({ "subtype": "error", "request_id": "c2", "error": "bad" }));
    }

    #[test]
    fn cmd_files_go_through_cmd() {
        if cfg!(windows) {
            let (p, pre) = wrap_cmd(PathBuf::from("C:/npm/claude.cmd"));
            assert_eq!(p, PathBuf::from("cmd"));
            assert_eq!(pre.last().unwrap(), "C:/npm/claude.cmd");
        }
        assert!(wrap_cmd(PathBuf::from("claude.exe")).1.is_empty());
    }
}
