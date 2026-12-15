//! The text snapshot of a page from its accessibility tree, in the form of
//! chrome-devtools-mcp's `take_snapshot`: one element per line, indented by
//! depth, each with a `uid` the input tools take. The uid is the element's
//! DevTools backend node id, which stays the same until the page loads
//! again.

use std::collections::HashMap;

use serde_json::Value;

/// Roles that only hold other elements and say nothing themselves; they are
/// left out unless `verbose`, their children taking their place.
const SILENT: [&str; 2] = ["generic", "none"];
/// Roles left out unless `verbose`, even with a name: they repeat their parent.
const REPEATS: [&str; 2] = ["InlineTextBox", "LineBreak"];

/// Properties worth a word on the element's line.
const SHOWN: [&str; 12] = [
    "focused", "disabled", "checked", "pressed", "expanded", "selected", "required", "readonly",
    "level", "url", "multiselectable", "invalid",
];

fn value_text(value: Option<&Value>) -> String {
    match value.and_then(|value| value.get("value")) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn quoted(text: &str) -> String {
    let short: String = text.chars().take(300).collect();
    let short = match short.len() < text.len() {
        true => format!("{short}…"),
        false => short,
    };
    serde_json::to_string(&short).unwrap_or_default()
}

/// Writes the tree of `nodes` (the `nodes` of
/// `Accessibility.getFullAXTree`).
pub fn render(nodes: &[Value], verbose: bool) -> String {
    let by_id: HashMap<&str, &Value> = nodes
        .iter()
        .filter_map(|node| Some((node.get("nodeId")?.as_str()?, node)))
        .collect();
    let root = nodes
        .iter()
        .find(|node| node.get("parentId").is_none())
        .or_else(|| nodes.first());
    let mut out = String::new();
    if let Some(root) = root {
        walk(root, &by_id, 0, verbose, &mut out);
    }
    out
}

fn walk(node: &Value, by_id: &HashMap<&str, &Value>, depth: usize, verbose: bool, out: &mut String) {
    let role = value_text(node.get("role"));
    let name = value_text(node.get("name"));
    let ignored = node.get("ignored").and_then(Value::as_bool).unwrap_or(false);
    let silent = ignored
        || REPEATS.contains(&role.as_str())
        || (SILENT.contains(&role.as_str()) && name.is_empty());
    let shown = verbose || !silent;
    if shown {
        let mut line = "  ".repeat(depth);
        match node.get("backendDOMNodeId").and_then(Value::as_i64) {
            Some(uid) => line.push_str(&format!("uid={uid} ")),
            None => line.push_str("uid=- "),
        }
        line.push_str(if role.is_empty() { "unknown" } else { &role });
        if !name.is_empty() {
            line.push(' ');
            line.push_str(&quoted(&name));
        }
        let value = value_text(node.get("value"));
        if !value.is_empty() {
            line.push_str(&format!(" value={}", quoted(&value)));
        }
        for property in node.get("properties").and_then(Value::as_array).into_iter().flatten() {
            let key = property.get("name").and_then(Value::as_str).unwrap_or("");
            if !SHOWN.contains(&key) {
                continue;
            }
            match property.pointer("/value/value") {
                Some(Value::Bool(true)) => line.push_str(&format!(" {key}")),
                Some(Value::String(text)) if text == "true" => line.push_str(&format!(" {key}")),
                Some(Value::Bool(false)) | None => {}
                Some(Value::String(text)) if text == "false" => {}
                Some(Value::String(text)) => line.push_str(&format!(" {key}={}", quoted(text))),
                Some(other) => line.push_str(&format!(" {key}={other}")),
            }
        }
        if ignored {
            line.push_str(" ignored");
        }
        out.push_str(&line);
        out.push('\n');
    }
    let depth = depth + usize::from(shown);
    for child in node.get("childIds").and_then(Value::as_array).into_iter().flatten() {
        if let Some(child) = child.as_str().and_then(|id| by_id.get(id)) {
            walk(child, by_id, depth, verbose, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn silent_holders_are_left_out_and_their_children_kept() {
        let nodes = vec![
            json!({"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": "Title"},
                   "backendDOMNodeId": 3, "childIds": ["2"]}),
            json!({"nodeId": "2", "parentId": "1", "role": {"value": "generic"}, "name": {"value": ""},
                   "backendDOMNodeId": 7, "childIds": ["3"]}),
            json!({"nodeId": "3", "parentId": "2", "role": {"value": "textbox"}, "name": {"value": "Name"},
                   "value": {"value": "abc"}, "backendDOMNodeId": 9,
                   "properties": [{"name": "focused", "value": {"value": true}},
                                  {"name": "required", "value": {"value": false}}]}),
        ];
        assert_eq!(
            render(&nodes, false),
            "uid=3 RootWebArea \"Title\"\n  uid=9 textbox \"Name\" value=\"abc\" focused\n"
        );
        assert!(render(&nodes, true).contains("  uid=7 generic\n    uid=9"));
    }
}
