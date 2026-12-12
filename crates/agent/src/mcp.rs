//! The in-process "mymux" MCP server, reached through `mcp_message` control requests
//! (createSdkMcpServer + the MCP TypeScript server, reduced to tools).

use async_trait::async_trait;
use serde_json::{json, Map, Value};

pub const SERVER_NAME: &str = "mymux";
pub const SERVER_VERSION: &str = "0.1.0";

#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: String,
    /// JSON schema of the arguments, as zod-to-json-schema writes it.
    pub input_schema: Value,
}

/// A tool result (`{content: [...]}`) or an error shown to Claude as `isError` text.
pub type ToolResult = anyhow::Result<Value>;

#[async_trait]
pub trait ToolServer: Send + Sync {
    fn tools(&self) -> Vec<ToolDef>;
    async fn call(&self, name: &str, args: Value) -> ToolResult;
}

pub fn text(s: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": s.into() }] })
}

pub fn image_jpeg(base64: String) -> Value {
    json!({ "content": [{ "type": "image", "data": base64, "mimeType": "image/jpeg" }] })
}

fn error_result(msg: String) -> Value {
    json!({ "content": [{ "type": "text", "text": msg }], "isError": true })
}

/// An object schema: `props` are (name, schema, required).
pub fn object(props: &[(&str, Value, bool)]) -> Value {
    let mut p = Map::new();
    let mut req = vec![];
    for (name, schema, required) in props {
        p.insert(name.to_string(), schema.clone());
        if *required {
            req.push(json!(name));
        }
    }
    let mut s = json!({ "type": "object", "properties": p, "additionalProperties": false, "$schema": "http://json-schema.org/draft-07/schema#" });
    if !req.is_empty() {
        s["required"] = Value::Array(req);
    }
    s
}

/// Checks arguments against the subset of JSON schema the tools use; the message follows zod's wording loosely.
pub fn validate(schema: &Value, args: &Value) -> Result<(), String> {
    let Some(obj) = args.as_object() else { return Err("Expected object".into()) };
    let empty = Map::new();
    let props = schema.get("properties").and_then(Value::as_object).unwrap_or(&empty);
    let mut issues = vec![];
    for r in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if obj.get(r).is_none_or(Value::is_null) {
            issues.push(format!("{r}: Required"));
        }
    }
    for (k, v) in obj {
        let Some(s) = props.get(k) else { continue };
        if v.is_null() && !schema["required"].as_array().is_some_and(|r| r.iter().any(|x| x == k)) {
            continue;
        }
        if let Err(e) = check(s, v) {
            issues.push(format!("{k}: {e}"));
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues.join("; "))
    }
}

fn check(s: &Value, v: &Value) -> Result<(), String> {
    let ty = s.get("type").and_then(Value::as_str).unwrap_or("");
    let ok = match ty {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        _ => true,
    };
    if !ok {
        return Err(format!("Expected {ty}, received {}", kind(v)));
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            let opts: Vec<String> = e.iter().map(|x| format!("'{}'", x.as_str().unwrap_or_default())).collect();
            return Err(format!("Invalid enum value. Expected {}", opts.join(" | ")));
        }
    }
    if let Some(n) = v.as_f64() {
        if let Some(m) = s.get("minimum").and_then(Value::as_f64).filter(|m| n < *m) {
            return Err(format!("Number must be greater than or equal to {m}"));
        }
        if let Some(m) = s.get("maximum").and_then(Value::as_f64).filter(|m| n > *m) {
            return Err(format!("Number must be less than or equal to {m}"));
        }
        if let Some(m) = s.get("exclusiveMinimum").and_then(Value::as_f64).filter(|m| n <= *m) {
            return Err(format!("Number must be greater than {m}"));
        }
    }
    if let (Some(t), Some(m)) = (v.as_str(), s.get("minLength").and_then(Value::as_u64)) {
        if (t.chars().count() as u64) < m {
            return Err(format!("String must contain at least {m} character(s)"));
        }
    }
    if let (Some(t), Some(m)) = (v.as_str(), s.get("maxLength").and_then(Value::as_u64)) {
        if (t.chars().count() as u64) > m {
            return Err(format!("String must contain at most {m} character(s)"));
        }
    }
    if let Some(a) = v.as_array() {
        if let Some(m) = s.get("minItems").and_then(Value::as_u64).filter(|m| (a.len() as u64) < *m) {
            return Err(format!("Array must contain at least {m} element(s)"));
        }
        if let Some(m) = s.get("maxItems").and_then(Value::as_u64).filter(|m| (a.len() as u64) > *m) {
            return Err(format!("Array must contain at most {m} element(s)"));
        }
        if let Some(item) = s.get("items") {
            for (i, x) in a.iter().enumerate() {
                check(item, x).map_err(|e| format!("[{i}]: {e}"))?;
            }
        }
    }
    if ty == "object" && s.get("properties").is_some() {
        validate(s, v)?;
        if s["additionalProperties"] == false {
            let props = s["properties"].as_object();
            if let Some(k) = v.as_object().into_iter().flatten().map(|(k, _)| k).find(|k| !props.is_some_and(|p| p.contains_key(*k))) {
                return Err(format!("Unrecognized key '{k}'"));
            }
        }
    }
    Ok(())
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// True for JSON-RPC requests (they carry an id and expect an answer).
pub fn is_request(msg: &Value) -> bool {
    msg.get("method").is_some() && msg.get("id").is_some_and(|i| !i.is_null())
}

/// Answers one JSON-RPC message from the CLI; the result goes back as `{mcp_response}`.
pub async fn handle(server: &dyn ToolServer, msg: &Value) -> Value {
    if !is_request(msg) {
        // Notifications (initialized, cancelled) need no answer; the SDK acknowledges them like this.
        return json!({ "mcp_response": { "jsonrpc": "2.0", "result": {}, "id": 0 } });
    }
    let id = msg["id"].clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match msg["method"].as_str().unwrap_or_default() {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": { "tools": { "listChanged": true } },
            "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION },
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": server.tools().into_iter().map(|t| json!({
                "name": t.name, "description": t.description, "inputSchema": t.input_schema,
            })).collect::<Vec<_>>()
        })),
        "tools/call" => Ok(call(server, &params).await),
        _ => Err((-32601, "Method not found".to_string())),
    };
    let resp = match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    };
    json!({ "mcp_response": resp })
}

async fn call(server: &dyn ToolServer, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let Some(def) = server.tools().into_iter().find(|t| t.name == name) else {
        return error_result(format!("MCP error -32602: Tool {name} not found"));
    };
    let args = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(a) => a.clone(),
    };
    if let Err(e) = validate(&def.input_schema, &args) {
        return error_result(format!("MCP error -32602: Input validation error: Invalid arguments for tool {name}: {e}"));
    }
    match server.call(name, args).await {
        Ok(v) => v,
        Err(e) => error_result(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;

    #[async_trait]
    impl ToolServer for Echo {
        fn tools(&self) -> Vec<ToolDef> {
            vec![ToolDef {
                name: "echo",
                description: "Echo".into(),
                input_schema: object(&[
                    ("text", json!({ "type": "string", "minLength": 1 }), true),
                    ("n", json!({ "type": "integer", "minimum": 1, "maximum": 5 }), false),
                    ("dir", json!({ "type": "string", "enum": ["up", "down"] }), false),
                ]),
            }]
        }
        async fn call(&self, _: &str, args: Value) -> ToolResult {
            if args["text"] == "fail" {
                anyhow::bail!("boom")
            }
            Ok(text(args["text"].as_str().unwrap()))
        }
    }

    #[tokio::test]
    async fn speaks_mcp() {
        let r = handle(&Echo, &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).await;
        assert_eq!(r["mcp_response"]["result"]["serverInfo"]["name"], "mymux");
        assert_eq!(r["mcp_response"]["id"], 1);
        let r = handle(&Echo, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
        assert_eq!(r, json!({ "mcp_response": { "jsonrpc": "2.0", "result": {}, "id": 0 } }));
        let r = handle(&Echo, &json!({ "jsonrpc": "2.0", "id": "x", "method": "tools/list" })).await;
        let t = &r["mcp_response"]["result"]["tools"][0];
        assert_eq!(t["name"], "echo");
        assert_eq!(t["inputSchema"]["required"], json!(["text"]));
        let r = handle(&Echo, &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "echo", "arguments": { "text": "hi" } } })).await;
        assert_eq!(r["mcp_response"]["result"], text("hi"));
        let r = handle(&Echo, &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "echo", "arguments": { "text": "fail" } } })).await;
        assert_eq!(r["mcp_response"]["result"]["isError"], true);
        assert_eq!(r["mcp_response"]["result"]["content"][0]["text"], "boom");
        let r = handle(&Echo, &json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" })).await;
        assert_eq!(r["mcp_response"]["error"]["code"], -32601);
    }

    #[test]
    fn validates_arguments() {
        let s = Echo.tools()[0].input_schema.clone();
        assert!(validate(&s, &json!({ "text": "a" })).is_ok());
        assert!(validate(&s, &json!({})).unwrap_err().contains("text: Required"));
        assert!(validate(&s, &json!({ "text": "" })).is_err());
        assert!(validate(&s, &json!({ "text": "a", "n": 9 })).is_err());
        assert!(validate(&s, &json!({ "text": "a", "n": 1.5 })).is_err());
        assert!(validate(&s, &json!({ "text": "a", "dir": "left" })).is_err());
        assert!(validate(&s, &json!({ "text": 3 })).unwrap_err().contains("Expected string, received number"));
    }

    #[test]
    fn validates_lists_and_nested_objects() {
        let s = object(&[
            ("tags", json!({ "type": "array", "items": { "type": "string", "maxLength": 3 }, "maxItems": 2 }), false),
            ("d", json!({ "type": "object", "properties": { "q": { "type": "string" } }, "required": ["q"], "additionalProperties": false }), false),
        ]);
        assert!(validate(&s, &json!({ "tags": ["a", "b"], "d": { "q": "x" } })).is_ok());
        assert!(validate(&s, &json!({ "tags": ["a", "b", "c"] })).unwrap_err().contains("at most 2"));
        assert!(validate(&s, &json!({ "tags": ["long"] })).unwrap_err().contains("[0]"));
        assert!(validate(&s, &json!({ "tags": [1] })).is_err());
        assert!(validate(&s, &json!({ "d": {} })).unwrap_err().contains("q: Required"));
        assert!(validate(&s, &json!({ "d": { "q": "x", "z": 1 } })).unwrap_err().contains("Unrecognized key 'z'"));
    }
}
