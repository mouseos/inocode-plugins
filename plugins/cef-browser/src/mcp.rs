//! The MCP side: JSON-RPC 2.0 over standard input and output, one message
//! per line (the MCP stdio transport). The server speaks the revisions with
//! an `initialize` handshake; inocode falls back to `initialize` when
//! `server/discover` is refused.

use std::io::{BufRead, Write};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::tools::Tools;

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

static OUT: Mutex<()> = Mutex::new(());

fn send(message: &Value) {
    let _guard = OUT.lock().expect("stdout lock");
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}");
    let _ = out.flush();
}

fn answer(id: &Value, result: Result<Value, (i64, String)>) {
    let message = match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, text)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}})
        }
    };
    send(&message);
}

/// Reads requests until standard input ends, answering them in order.
pub fn serve(tools: Tools) {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(error) => {
                answer(&Value::Null, Err((-32700, format!("not JSON: {error}"))));
                continue;
            }
        };
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let Some(id) = message.get("id") else {
            continue;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => {
                let asked = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let version = VERSIONS
                    .iter()
                    .find(|known| **known == asked)
                    .copied()
                    .unwrap_or(VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "inocode-cef", "version": env!("CARGO_PKG_VERSION")}
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools.list()})),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
                Ok(tools.call(name, &arguments))
            }
            _ => Err((-32601, format!("unknown method {method}"))),
        };
        answer(id, result);
    }
}
