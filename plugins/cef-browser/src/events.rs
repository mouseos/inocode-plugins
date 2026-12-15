//! Keeps what the DevTools events tell of a page since its last load: the
//! console messages and the network requests.

use serde_json::{json, Value};

use crate::ui::STATE;

/// The most messages and requests kept per page; older ones are dropped.
const KEPT: usize = 1000;

fn console_text(args: &[Value]) -> String {
    args.iter()
        .map(|arg| match arg.get("value") {
            Some(Value::String(text)) => text.clone(),
            Some(value) => value.to_string(),
            None => arg
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_else(|| arg.get("type").and_then(Value::as_str).unwrap_or(""))
                .to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn record(page: i32, method: &str, params: Value) {
    let mut pages = STATE.pages.lock().expect("pages lock");
    let Some(page) = pages.get_mut(&page) else {
        return;
    };
    if method == "Page.frameNavigated" && params.pointer("/frame/parentId").is_none() {
        page.top_frame = params
            .pointer("/frame/id")
            .and_then(Value::as_str)
            .map(str::to_string);
        return;
    }
    // A new document in the top frame starts a new record, as a load does
    // in DevTools.
    let new_document = method == "Network.requestWillBeSent"
        && params.get("type").and_then(Value::as_str) == Some("Document")
        && params.get("requestId") == params.get("loaderId")
        && match (&page.top_frame, params.get("frameId").and_then(Value::as_str)) {
            (Some(top), Some(frame)) => top == frame,
            _ => true,
        };
    if new_document {
        page.console.clear();
        page.network.clear();
        page.network_ids.clear();
    }
    let console = match method {
        "Runtime.consoleAPICalled" => Some(json!({
            "type": params.get("type").cloned().unwrap_or(json!("log")),
            "text": console_text(params.get("args").and_then(Value::as_array).map_or(&[][..], Vec::as_slice)),
            "stackTrace": params.get("stackTrace").cloned().unwrap_or(Value::Null),
        })),
        "Runtime.exceptionThrown" => {
            let details = params.get("exceptionDetails").cloned().unwrap_or(Value::Null);
            let text = details
                .pointer("/exception/description")
                .and_then(Value::as_str)
                .or_else(|| details.get("text").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            Some(json!({
                "type": "error",
                "text": text,
                "url": details.get("url").cloned().unwrap_or(Value::Null),
                "line": details.get("lineNumber").cloned().unwrap_or(Value::Null),
                "stackTrace": details.get("stackTrace").cloned().unwrap_or(Value::Null),
            }))
        }
        "Log.entryAdded" => {
            let entry = params.get("entry").cloned().unwrap_or(Value::Null);
            Some(json!({
                "type": entry.get("level").cloned().unwrap_or(json!("info")),
                "text": entry.get("text").cloned().unwrap_or(json!("")),
                "url": entry.get("url").cloned().unwrap_or(Value::Null),
                "line": entry.get("lineNumber").cloned().unwrap_or(Value::Null),
                "stackTrace": entry.get("stackTrace").cloned().unwrap_or(Value::Null),
            }))
        }
        _ => None,
    };
    if let Some(message) = console {
        if page.console.len() >= KEPT {
            page.console.remove(0);
        }
        page.console.push(message);
        return;
    }
    let Some(id) = params.get("requestId").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    match method {
        "Network.requestWillBeSent" => {
            if page.network.len() >= KEPT {
                page.network.remove(0);
                page.network_ids.retain(|_, index| {
                    *index = index.wrapping_sub(1);
                    *index != usize::MAX
                });
            }
            page.network_ids.insert(id.clone(), page.network.len());
            page.network.push(json!({
                "requestId": id,
                "type": params.get("type").cloned().unwrap_or(json!("Other")),
                "request": params.get("request").cloned().unwrap_or(Value::Null),
            }));
        }
        "Network.responseReceived" | "Network.loadingFinished" | "Network.loadingFailed" => {
            let Some(index) = page.network_ids.get(&id).copied() else {
                return;
            };
            let entry = &mut page.network[index];
            match method {
                "Network.responseReceived" => {
                    entry["response"] = params.get("response").cloned().unwrap_or(Value::Null);
                }
                "Network.loadingFinished" => entry["finished"] = json!(true),
                _ => {
                    entry["failed"] = params.get("errorText").cloned().unwrap_or(json!("failed"));
                    if params.get("blockedReason").is_some() {
                        entry["blockedReason"] = params["blockedReason"].clone();
                    }
                }
            }
        }
        _ => {}
    }
}
