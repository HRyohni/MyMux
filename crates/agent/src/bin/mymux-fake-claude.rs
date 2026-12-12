//! A stand-in for the Claude Code CLI used by the agent's tests: speaks the stream-json control
//! protocol and reacts to keywords in the prompt (perm, cancel, slow, crash, mcp:<tool> [args:<json>], remote-echo).

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const SESSION: &str = "fake-session";

fn out(v: &Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

struct Io {
    rx: Receiver<Value>,
    backlog: VecDeque<Value>,
    n: u64,
    mode: String,
}

impl Io {
    fn next(&mut self) -> Option<Value> {
        self.backlog.pop_front().or_else(|| self.rx.recv().ok())
    }

    /// Sends a control request and serves everything else until its response arrives.
    fn request(&mut self, req: Value) -> Value {
        self.n += 1;
        let id = format!("cli{}", self.n);
        out(&json!({ "type": "control_request", "request_id": id, "request": req }));
        self.wait(&id)
    }

    fn wait(&mut self, id: &str) -> Value {
        loop {
            let Ok(m) = self.rx.recv() else { std::process::exit(0) };
            if m["type"] == "control_response" && m["response"]["request_id"] == id {
                return m["response"].clone();
            }
            if m["type"] == "control_request" {
                self.control(&m);
            } else {
                self.backlog.push_back(m);
            }
        }
    }

    fn mcp(&mut self, message: Value) -> Value {
        let r = self.request(json!({ "subtype": "mcp_message", "server_name": "mymux", "message": message }));
        r["response"]["mcp_response"].clone()
    }

    fn control(&mut self, m: &Value) {
        let id = m["request_id"].clone();
        let req = &m["request"];
        let reply = |r: Value| out(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": id, "response": r } }));
        match req["subtype"].as_str().unwrap_or_default() {
            "initialize" => {
                reply(json!({
                    "commands": [{ "name": "help", "description": "Help", "argumentHint": "" }],
                    "models": [{ "value": "haiku", "resolvedModel": "claude-haiku", "displayName": "Haiku", "description": "Fast", "supportsEffort": true, "supportedEffortLevels": ["low", "high"] }],
                    "account": { "email": "fake@example.com", "subscriptionType": "max" },
                }));
                out(&json!({ "type": "system", "subtype": "fake_args", "args": std::env::args().skip(1).collect::<Vec<_>>(), "init": req,
                    "entrypoint": std::env::var("CLAUDE_CODE_ENTRYPOINT").ok(), "checkpointing": std::env::var("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING").ok() }));
                let init = self.mcp(json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "fake", "version": "1" } } }));
                self.request(json!({ "subtype": "mcp_message", "server_name": "mymux", "message": { "jsonrpc": "2.0", "method": "notifications/initialized" } }));
                let list = self.mcp(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
                let names: Vec<Value> = list["result"]["tools"].as_array().cloned().unwrap_or_default().iter().map(|t| t["name"].clone()).collect();
                out(&json!({ "type": "system", "subtype": "fake_tools", "server": init["result"]["serverInfo"], "names": names }));
            }
            "get_context_usage" => reply(json!({ "totalTokens": 1000, "maxTokens": 200000, "rawMaxTokens": 200000 })),
            "mcp_status" => reply(json!({ "mcpServers": [{ "name": "mymux", "status": "connected", "serverInfo": { "name": "mymux", "version": "0.1.0" }, "tools": [{ "name": "browser_snapshot" }] }] })),
            "get_usage" => reply(json!({ "session": { "total_lines_added": 3, "total_lines_removed": 1 }, "subscription_type": "max",
                "rate_limits": { "five_hour": { "utilization": 41.6, "resets_at": "2026-01-01T00:00:00Z" }, "seven_day": null } })),
            "remote_control" => reply(json!({ "session_url": if req["enabled"] == true { json!("https://claude.ai/code/fake") } else { Value::Null } })),
            "set_permission_mode" => {
                self.mode = req["mode"].as_str().unwrap_or("default").to_string();
                reply(json!({}));
                out(&json!({ "type": "system", "subtype": "fake_control", "request": req }));
            }
            _ => {
                reply(json!({}));
                out(&json!({ "type": "system", "subtype": "fake_control", "request": req }));
            }
        }
    }

    fn say(&self, text: &str) {
        out(&json!({ "type": "assistant", "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] }, "parent_tool_use_id": null, "session_id": SESSION }));
    }

    fn turn(&mut self, m: &Value) {
        let content = &m["message"]["content"];
        let text = match content {
            Value::String(s) => s.clone(),
            Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        out(&json!({ "type": "system", "subtype": "init", "session_id": SESSION, "model": "fake-model", "permissionMode": self.mode, "tools": [] }));
        out(&json!({ "type": "user", "isReplay": true, "uuid": m["uuid"], "message": m["message"], "parent_tool_use_id": null, "session_id": SESSION }));
        if text.contains("remote-echo") {
            out(&json!({ "type": "user", "isReplay": true, "uuid": "phone-1", "message": { "role": "user", "content": "from phone" }, "parent_tool_use_id": null, "session_id": SESSION }));
        }
        if text.contains("crash") {
            eprintln!("boom");
            std::process::exit(3);
        }
        if text.contains("perm") {
            let r = self.request(json!({ "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" }, "tool_use_id": "tu1", "permission_suggestions": [{ "type": "addRules" }] }));
            self.say(&format!("perm:{}:{}:{}", r["response"]["behavior"].as_str().unwrap_or_default(), r["response"]["message"].as_str().unwrap_or_default(), r["response"]["toolUseID"].as_str().unwrap_or_default()));
        }
        if text.contains("auto") {
            let r = self.request(json!({ "subtype": "can_use_tool", "tool_name": "mcp__mymux__browser_snapshot", "input": {}, "tool_use_id": "tu2" }));
            self.say(&format!("auto:{}", r["response"]["behavior"].as_str().unwrap_or_default()));
        }
        if text.contains("cancel") {
            self.n += 1;
            let id = format!("cli{}", self.n);
            out(&json!({ "type": "control_request", "request_id": id, "request": { "subtype": "can_use_tool", "tool_name": "Write", "input": {}, "tool_use_id": "tu3" } }));
            std::thread::sleep(Duration::from_millis(300));
            out(&json!({ "type": "control_cancel_request", "request_id": id }));
            let r = self.wait(&id);
            self.say(&format!("cancelled:{}:{}", r["response"]["behavior"].as_str().unwrap_or_default(), r["response"]["message"].as_str().unwrap_or_default()));
        }
        // Each `mcp:<tool>` is called in turn; an `args:{...}` after it (JSON without spaces) gives its arguments.
        let mut calls: Vec<(&str, Value)> = vec![];
        for w in text.split_whitespace() {
            if let Some(tool) = w.strip_prefix("mcp:") {
                calls.push((tool, json!({})));
            } else if let (Some(a), Some(last)) = (w.strip_prefix("args:"), calls.last_mut()) {
                last.1 = serde_json::from_str(a).unwrap_or_else(|_| json!({}));
            }
        }
        for (tool, args) in calls {
            let r = self.mcp(json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": tool, "arguments": args } }));
            self.say(&format!("tool:{}", r["result"]["content"][0]["text"].as_str().unwrap_or_default()));
        }
        if text.contains("slow") {
            std::thread::sleep(Duration::from_millis(500));
        }
        self.say(&format!("echo:{text}"));
        out(&json!({ "type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": "ok", "total_cost_usd": 0.5, "session_id": SESSION }));
    }
}

fn main() {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let mode = std::env::args().find_map(|a| a.strip_prefix("--permission-mode=").map(String::from)).unwrap_or_else(|| "default".into());
    let mut io = Io { rx, backlog: VecDeque::new(), n: 0, mode };
    while let Some(m) = io.next() {
        match m["type"].as_str() {
            Some("control_request") => io.control(&m),
            Some("user") => io.turn(&m),
            _ => {}
        }
    }
}
