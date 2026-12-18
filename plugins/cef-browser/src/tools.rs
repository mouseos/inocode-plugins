//! The MCP tools. Names and arguments follow chrome-devtools-mcp
//! (docs/plugin-spec.md, Q16); `get_dom_tree`, `block_network_request` and
//! `clear_browsing_data` are inocode's own, named the same way. The host marks the results of a
//! browser plugin as untrusted (core/src/plugin_host.rs, mark_untrusted), so
//! the tools give page text as it is.

use std::time::{Duration, Instant};

use base64::Engine as _;
use cef::*;
use serde_json::{json, Map, Value};

use crate::ui::{self, STATE};
use crate::{input, sites, snapshot};

pub struct Tools;

/// What a tool gives back: text, and an image when it took one.
struct Reply {
    text: String,
    image: Option<(String, String)>,
}

impl From<String> for Reply {
    fn from(text: String) -> Self {
        Reply { text, image: None }
    }
}

type Outcome = Result<Reply, String>;

fn tool(name: &str, description: &str, properties: Value, required: &[&str], read_only: bool) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
        "annotations": {"readOnlyHint": read_only},
    })
}

fn page_id() -> Value {
    json!({"type": "number", "description": "The page, as list_pages numbers it."})
}

fn uid(what: &str) -> Value {
    json!({"type": "string", "description": format!("The uid of {what} in the latest take_snapshot.")})
}

fn include_snapshot() -> Value {
    json!({"type": "boolean", "description": "Also answer with a snapshot of the page afterwards."})
}

fn paging() -> (Value, Value) {
    (
        json!({"type": "integer", "minimum": 0, "description": "Which page of the list, from 0."}),
        json!({"type": "integer", "minimum": 1, "description": "How many items a page of the list holds (default 50)."}),
    )
}

fn definitions() -> Vec<Value> {
    let (page_idx, page_size) = paging();
    vec![
        tool("list_pages", "List the open pages of the browser.", json!({}), &[], true),
        tool(
            "new_page",
            "Open a new page and load a URL in it. The new page becomes the selected one.",
            json!({
                "url": {"type": "string", "description": "The URL to load."},
                "background": {"type": "boolean", "description": "Do not select the new page."},
                "timeout": {"type": "integer", "description": "How long to wait for the load, in milliseconds (default 15000)."},
            }),
            &["url"],
            false,
        ),
        tool(
            "select_page",
            "Select a page as the context for later calls.",
            json!({"pageId": page_id(), "bringToFront": {"type": "boolean", "description": "Accepted for compatibility; pages are drawn off screen."}}),
            &["pageId"],
            false,
        ),
        tool("close_page", "Close a page. The last open page cannot be closed.", json!({"pageId": page_id()}), &["pageId"], false),
        tool(
            "navigate_page",
            "Load a URL in a page, or go back, forward or reload.",
            json!({
                "pageId": page_id(),
                "type": {"type": "string", "enum": ["url", "back", "forward", "reload"], "description": "What to do (default url)."},
                "url": {"type": "string", "description": "The URL, when type is url."},
                "ignoreCache": {"type": "boolean", "description": "Reload without the cache."},
                "timeout": {"type": "integer", "description": "How long to wait for the load, in milliseconds (default 15000)."},
            }),
            &["pageId"],
            false,
        ),
        tool(
            "wait_for",
            "Wait until one of the texts appears on the page, then answer with a snapshot.",
            json!({
                "pageId": page_id(),
                "text": {"type": "array", "items": {"type": "string"}, "minItems": 1, "description": "Texts to wait for; any one is enough."},
                "timeout": {"type": "integer", "description": "How long to wait, in milliseconds (default 5000)."},
            }),
            &["pageId", "text"],
            true,
        ),
        tool(
            "click",
            "Click an element.",
            json!({"pageId": page_id(), "uid": uid("the element"), "dblClick": {"type": "boolean", "description": "Double-click."}, "includeSnapshot": include_snapshot()}),
            &["pageId", "uid"],
            false,
        ),
        tool(
            "hover",
            "Move the mouse over an element.",
            json!({"pageId": page_id(), "uid": uid("the element"), "includeSnapshot": include_snapshot()}),
            &["pageId", "uid"],
            false,
        ),
        tool(
            "fill",
            "Type a value into an input, text area or editable element, or choose an option of a <select>. For a checkbox or radio button, the value is \"true\" or \"false\".",
            json!({"pageId": page_id(), "uid": uid("the element"), "value": {"type": "string", "description": "The value."}, "includeSnapshot": include_snapshot()}),
            &["pageId", "uid", "value"],
            false,
        ),
        tool(
            "fill_form",
            "Fill several form elements at once.",
            json!({
                "pageId": page_id(),
                "elements": {"type": "array", "items": {"type": "object", "properties": {"uid": uid("the element"), "value": {"type": "string"}}, "required": ["uid", "value"]}, "description": "The elements and their values."},
                "includeSnapshot": include_snapshot(),
            }),
            &["pageId", "elements"],
            false,
        ),
        tool(
            "press_key",
            "Press a key or a combination such as Enter, Control+A or Control+Shift+R.",
            json!({"pageId": page_id(), "key": {"type": "string", "description": "The key, after modifiers joined with +."}, "includeSnapshot": include_snapshot()}),
            &["pageId", "key"],
            false,
        ),
        tool(
            "type_text",
            "Type text into the focused element.",
            json!({"pageId": page_id(), "text": {"type": "string", "description": "The text."}, "submitKey": {"type": "string", "description": "A key to press afterwards, such as Enter."}}),
            &["pageId", "text"],
            false,
        ),
        tool(
            "drag",
            "Drag an element onto another with the mouse.",
            json!({"pageId": page_id(), "from_uid": uid("the element to drag"), "to_uid": uid("the element to drop on"), "includeSnapshot": include_snapshot()}),
            &["pageId", "from_uid", "to_uid"],
            false,
        ),
        tool(
            "handle_dialog",
            "Accept or dismiss the dialog (alert, confirm, prompt, beforeunload) the page opened.",
            json!({"pageId": page_id(), "action": {"type": "string", "enum": ["accept", "dismiss"]}, "promptText": {"type": "string", "description": "The answer to a prompt."}}),
            &["pageId", "action"],
            false,
        ),
        tool(
            "upload_file",
            "Give local files to a file input.",
            json!({"pageId": page_id(), "uid": uid("the file input"), "filePaths": {"type": "array", "items": {"type": "string"}, "description": "Absolute paths of the files."}, "includeSnapshot": include_snapshot()}),
            &["pageId", "uid", "filePaths"],
            false,
        ),
        tool(
            "take_snapshot",
            "Take a text snapshot of the page from its accessibility tree: one element per line with the uid the other tools take. Take a new one after the page changes.",
            json!({"pageId": page_id(), "verbose": {"type": "boolean", "description": "Also list the elements that only hold others."}, "filePath": {"type": "string", "description": "Save the snapshot to this file instead of answering with it."}}),
            &["pageId"],
            true,
        ),
        tool(
            "take_screenshot",
            "Take a screenshot of the page or of one element.",
            json!({
                "pageId": page_id(),
                "format": {"type": "string", "enum": ["png", "jpeg", "webp"], "description": "Default png."},
                "quality": {"type": "number", "minimum": 0, "maximum": 100, "description": "For jpeg and webp."},
                "fullPage": {"type": "boolean", "description": "The whole page, not only what is in view."},
                "uid": uid("an element to take alone"),
                "filePath": {"type": "string", "description": "Save the image to this file instead of answering with it."},
            }),
            &["pageId"],
            true,
        ),
        tool(
            "evaluate_script",
            "Run a JavaScript function in the page and answer with what it returns, as JSON. The function may be async.",
            json!({
                "function": {"type": "string", "description": "A function declaration, such as () => document.title or (el) => el.innerText."},
                "args": {"type": "array", "items": {"type": "object", "properties": {"uid": uid("an element")}, "required": ["uid"]}, "description": "Elements passed to the function as its arguments."},
                "pageId": page_id(),
            }),
            &["function"],
            false,
        ),
        tool(
            "list_console_messages",
            "List the console messages of the page since it last loaded.",
            json!({
                "pageId": page_id(),
                "types": {"type": "array", "items": {"type": "string"}, "description": "Only these types, such as error, warning, log."},
                "pageIdx": page_idx,
                "pageSize": page_size,
            }),
            &["pageId"],
            true,
        ),
        tool(
            "get_console_message",
            "Get one console message with its stack trace.",
            json!({"pageId": page_id(), "msgid": {"type": "number", "description": "The msgid from list_console_messages."}}),
            &["pageId", "msgid"],
            true,
        ),
        tool(
            "list_network_requests",
            "List the network requests of the page since it last loaded.",
            json!({
                "pageId": page_id(),
                "resourceTypes": {"type": "array", "items": {"type": "string"}, "description": "Only these types, such as document, script, xhr, fetch, image."},
                "pageIdx": paging().0,
                "pageSize": paging().1,
            }),
            &["pageId"],
            true,
        ),
        tool(
            "get_network_request",
            "Get one network request with its headers and body.",
            json!({
                "pageId": page_id(),
                "reqid": {"type": "number", "description": "The reqid from list_network_requests (default the first, the page's document)."},
                "requestFilePath": {"type": "string", "description": "Save the request body to this file."},
                "responseFilePath": {"type": "string", "description": "Save the response body to this file."},
            }),
            &["pageId"],
            true,
        ),
        tool(
            "resize_page",
            "Change the size the page is drawn at.",
            json!({"pageId": page_id(), "width": {"type": "integer", "minimum": 1}, "height": {"type": "integer", "minimum": 1}}),
            &["pageId", "width", "height"],
            false,
        ),
        tool(
            "emulate",
            "Emulate conditions on the page. Each call replaces the conditions set before.",
            json!({
                "pageId": page_id(),
                "colorScheme": {"type": "string", "enum": ["dark", "light", "auto"]},
                "cpuThrottlingRate": {"type": "number", "minimum": 1, "description": "How many times slower the CPU is (1 is none)."},
                "networkConditions": {"type": "string", "enum": ["Offline", "Slow 3G", "Fast 3G", "Slow 4G", "Fast 4G"]},
                "userAgent": {"type": "string"},
                "viewport": {"type": "string", "description": "WIDTHxHEIGHT or WIDTHxHEIGHTxSCALE, such as 390x844x3."},
            }),
            &["pageId"],
            false,
        ),
        tool(
            "get_css_styles",
            "Get the computed style of an element and the CSS rules that match it.",
            json!({"pageId": page_id(), "uid": uid("the element"), "computedProperties": {"type": "array", "items": {"type": "string"}, "description": "Only these computed properties (default all)."}}),
            &["pageId", "uid"],
            true,
        ),
        tool(
            "get_dom_tree",
            "Get the DOM tree of the page, or of one element, with uids.",
            json!({"pageId": page_id(), "uid": uid("the element to start at"), "depth": {"type": "integer", "minimum": 1, "description": "How many levels to show (default 6)."}}),
            &["pageId"],
            true,
        ),
        tool(
            "clear_browsing_data",
            "Delete every cookie of the browser and empty its cache, for all pages.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "block_network_request",
            "Block the page's requests to URLs that match patterns (* matches anything). An empty list unblocks all.",
            json!({"pageId": page_id(), "urlPatterns": {"type": "array", "items": {"type": "string"}, "description": "Patterns such as *://ads.example.com/*."}}),
            &["pageId", "urlPatterns"],
            false,
        ),
    ]
}

fn string<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn flag(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn number(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_f64).map(|n| n as i64)
}

fn millis(args: &Value, default: u64) -> Duration {
    Duration::from_millis(number(args, "timeout").filter(|n| *n > 0).map_or(default, |n| n as u64))
}

/// The page the arguments name, or the selected one when they name none.
fn page(args: &Value) -> Result<i32, String> {
    let page = match number(args, "pageId") {
        Some(page) => page as i32,
        None => (*STATE.selected.lock().expect("selected lock")).ok_or("no page is open")?,
    };
    match STATE.pages.lock().expect("pages lock").contains_key(&page) {
        true => Ok(page),
        false => Err(format!("no page {page}; list_pages shows the open pages")),
    }
}

fn cdp(page: i32, method: &str, params: Value) -> Result<Value, String> {
    ui::devtools(page, method, params)
}

fn loads(page: i32) -> u64 {
    STATE.pages.lock().expect("pages lock").get(&page).map_or(0, |page| page.loads)
}

/// Waits until a load that started after `before` has ended, a dialog
/// opened, or `timeout` passed. Returns whether a load ended.
fn wait_load(page: i32, before: u64, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut pages = STATE.pages.lock().expect("pages lock");
    loop {
        let Some(state) = pages.get(&page) else { return false };
        if state.dialog.is_some() {
            return false;
        }
        if state.loads > before && !state.loading {
            return true;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        pages = STATE.changed.wait_timeout(pages, left).expect("pages lock").0;
    }
}

/// Lets a load that an input started finish, for up to five seconds.
fn settle(page: i32, before: u64) {
    std::thread::sleep(Duration::from_millis(150));
    if loads(page) > before {
        wait_load(page, before, Duration::from_secs(5));
    }
}

fn evaluate(page: i32, expression: &str) -> Result<Value, String> {
    let answer = cdp(
        page,
        "Runtime.evaluate",
        json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
    )?;
    if let Some(details) = answer.get("exceptionDetails") {
        return Err(exception(details));
    }
    Ok(answer.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

fn exception(details: &Value) -> String {
    details
        .pointer("/exception/description")
        .and_then(Value::as_str)
        .or_else(|| details.get("text").and_then(Value::as_str))
        .unwrap_or("the script threw")
        .to_string()
}

/// The URL and title of a page, as one line from the page.
fn describe(page: i32) -> String {
    let url = ui::run(move || ui::address(page)).ok().flatten().unwrap_or_default();
    let title = evaluate(page, "document.title")
        .ok()
        .and_then(|title| title.as_str().map(str::to_string))
        .unwrap_or_default();
    format!("{url} {}", serde_json::to_string(&title).unwrap_or_default())
}

fn dialog_note(page: i32) -> String {
    let pages = STATE.pages.lock().expect("pages lock");
    match pages.get(&page).and_then(|page| page.dialog.as_ref()) {
        Some(dialog) => format!(
            "\nA dialog ({}) is open; answer it with handle_dialog. Its message:\n{}",
            dialog.kind,
            match dialog.default_prompt.is_empty() {
                true => dialog.message.clone(),
                false => format!("{}\n(default answer: {})", dialog.message, dialog.default_prompt),
            }
        ),
        None => String::new(),
    }
}

fn list_pages() -> Outcome {
    let pages: Vec<i32> = STATE.pages.lock().expect("pages lock").keys().copied().collect();
    let selected = *STATE.selected.lock().expect("selected lock");
    if pages.is_empty() {
        return Ok("No page is open; new_page opens one.".to_string().into());
    }
    let lines: Vec<String> = pages
        .iter()
        .map(|page| {
            let mark = if Some(*page) == selected { " [selected]" } else { "" };
            format!("pageId={page}{mark} {}", describe(*page))
        })
        .collect();
    Ok(format!("## Pages\n{}", lines.join("\n")).into())
}

fn refuse_blocked(url: &str) -> Result<(), String> {
    match sites::blocked(url) {
        Some(name) => Err(format!(
            "{url} is not opened: the person blocked {name} in the plugin's setting blockedHosts"
        )),
        None => Ok(()),
    }
}

fn after_load(page: i32, loaded: bool, timeout: Duration) -> String {
    let state = match loaded {
        true => String::new(),
        false => format!(" The load did not end within {} ms.", timeout.as_millis()),
    };
    format!(
        "Page {page} shows:{state}\n{}{}",
        describe(page),
        dialog_note(page)
    )
}

fn new_page(args: &Value) -> Outcome {
    let url = string(args, "url").ok_or("url is required")?.to_string();
    refuse_blocked(&url)?;
    let timeout = millis(args, 15_000);
    let page = ui::run(move || ui::create(&url))?.ok_or("the browser could not open a page")?;
    if !flag(args, "background") {
        *STATE.selected.lock().expect("selected lock") = Some(page);
    }
    let loaded = wait_load(page, 0, timeout);
    Ok(after_load(page, loaded, timeout).into())
}

fn select_page(args: &Value) -> Outcome {
    let page = page(args)?;
    *STATE.selected.lock().expect("selected lock") = Some(page);
    Ok(format!("Page {page} is selected.").into())
}

fn close_page(args: &Value) -> Outcome {
    let page = page(args)?;
    if STATE.pages.lock().expect("pages lock").len() <= 1 {
        return Err("the last open page cannot be closed".into());
    }
    ui::with_browser(page, |browser| {
        if let Some(host) = browser.host() {
            host.close_browser(1);
        }
    })?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut pages = STATE.pages.lock().expect("pages lock");
    while pages.contains_key(&page) && Instant::now() < deadline {
        pages = STATE.changed.wait_timeout(pages, Duration::from_millis(200)).expect("pages lock").0;
    }
    drop(pages);
    list_pages()
}

fn navigate_page(args: &Value) -> Outcome {
    let page = page(args)?;
    let timeout = millis(args, 15_000);
    let kind = string(args, "type").unwrap_or(if args.get("url").is_some() { "url" } else { "reload" });
    let before = loads(page);
    match kind {
        "url" => {
            let url = string(args, "url").ok_or("url is required when type is url")?.to_string();
            refuse_blocked(&url)?;
            ui::with_browser(page, move |browser| {
                if let Some(frame) = browser.main_frame() {
                    frame.load_url(Some(&CefString::from(url.as_str())));
                }
            })?;
        }
        "back" | "forward" => {
            let back = kind == "back";
            let moved = ui::with_browser(page, move |browser| match back {
                true if browser.can_go_back() == 1 => {
                    browser.go_back();
                    true
                }
                false if browser.can_go_forward() == 1 => {
                    browser.go_forward();
                    true
                }
                _ => false,
            })?;
            if !moved {
                return Err(format!("the page has no history to go {kind}"));
            }
        }
        "reload" => {
            let fresh = flag(args, "ignoreCache");
            ui::with_browser(page, move |browser| match fresh {
                true => browser.reload_ignore_cache(),
                false => browser.reload(),
            })?;
        }
        other => return Err(format!("unknown type {other}")),
    }
    let loaded = wait_load(page, before, timeout);
    Ok(after_load(page, loaded, timeout).into())
}

fn snapshot_text(page: i32, verbose: bool) -> Result<String, String> {
    let tree = cdp(page, "Accessibility.getFullAXTree", json!({}))?;
    let nodes = tree.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(snapshot::render(&nodes, verbose))
}

fn snapshot_reply(page: i32, verbose: bool) -> Result<String, String> {
    Ok(format!(
        "## Snapshot of page {page}\n{}\n{}{}",
        describe(page),
        snapshot_text(page, verbose)?,
        dialog_note(page)
    ))
}

fn take_snapshot(args: &Value) -> Outcome {
    let page = page(args)?;
    let verbose = flag(args, "verbose");
    if let Some(path) = string(args, "filePath") {
        std::fs::write(path, snapshot_text(page, verbose)?).map_err(|error| format!("cannot write {path}: {error}"))?;
        return Ok(format!("Saved the snapshot of page {page} to {path}.").into());
    }
    Ok(snapshot_reply(page, verbose)?.into())
}

fn wait_for(args: &Value) -> Outcome {
    let page = page(args)?;
    let texts: Vec<String> = args
        .get("text")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|text| text.as_str().map(str::to_string))
        .collect();
    if texts.is_empty() {
        return Err("text needs at least one text".into());
    }
    let deadline = Instant::now() + millis(args, 5_000);
    let check = format!(
        "(() => {{ const body = document.body ? document.body.innerText : ''; return {}.find(text => body.includes(text)) ?? null; }})()",
        serde_json::to_string(&texts).unwrap_or_default()
    );
    loop {
        if let Ok(Value::String(found)) = evaluate(page, &check) {
            return Ok(format!(
                "Found {}.\n{}",
                serde_json::to_string(&found).unwrap_or_default(),
                snapshot_reply(page, false)?
            )
            .into());
        }
        if Instant::now() >= deadline {
            return Err(format!("none of the texts appeared before the timeout: {}", texts.join(", ")));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn backend(uid: Option<&str>) -> Result<i64, String> {
    let uid = uid.ok_or("uid is required")?;
    uid.trim()
        .parse()
        .map_err(|_| format!("{uid} is not a uid from take_snapshot"))
}

fn stale(error: String) -> String {
    format!("{error} (the element may be gone: take a new snapshot)")
}

/// The middle of an element on screen, after scrolling it into view.
fn center(page: i32, node: i64) -> Result<(f64, f64), String> {
    let _ = cdp(page, "DOM.scrollIntoViewIfNeeded", json!({"backendNodeId": node}));
    let quads = cdp(page, "DOM.getContentQuads", json!({"backendNodeId": node})).map_err(stale)?;
    let quad: Vec<f64> = quads
        .pointer("/quads/0")
        .and_then(Value::as_array)
        .map(|quad| quad.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    if quad.len() != 8 {
        return Err("the element is not drawn on the page".into());
    }
    Ok((
        quad.iter().step_by(2).sum::<f64>() / 4.0,
        quad.iter().skip(1).step_by(2).sum::<f64>() / 4.0,
    ))
}

fn mouse(page: i32, kind: &str, (x, y): (f64, f64), clicks: u32) -> Result<(), String> {
    let pressed = matches!(kind, "mousePressed" | "mouseReleased");
    cdp(
        page,
        "Input.dispatchMouseEvent",
        json!({
            "type": kind, "x": x, "y": y,
            "button": if pressed { "left" } else { "none" },
            "buttons": if kind == "mousePressed" { 1 } else { 0 },
            "clickCount": clicks,
        }),
    )
    .map(|_| ())
}

fn with_snapshot(args: &Value, page: i32, text: String) -> Outcome {
    let mut text = format!("{text}{}", dialog_note(page));
    if flag(args, "includeSnapshot") {
        text = format!("{text}\n{}", snapshot_reply(page, false)?);
    }
    Ok(text.into())
}

fn click(args: &Value) -> Outcome {
    let page = page(args)?;
    let node = backend(string(args, "uid"))?;
    let at = center(page, node)?;
    let before = loads(page);
    mouse(page, "mouseMoved", at, 0)?;
    let times = if flag(args, "dblClick") { 2 } else { 1 };
    for count in 1..=times {
        mouse(page, "mousePressed", at, count)?;
        mouse(page, "mouseReleased", at, count)?;
    }
    settle(page, before);
    with_snapshot(args, page, format!("Clicked uid={node}."))
}

fn hover(args: &Value) -> Outcome {
    let page = page(args)?;
    let node = backend(string(args, "uid"))?;
    mouse(page, "mouseMoved", center(page, node)?, 0)?;
    with_snapshot(args, page, format!("The mouse is over uid={node}."))
}

const FILL: &str = r#"function (value) {
  const element = this;
  const changed = () => {
    element.dispatchEvent(new Event('input', {bubbles: true}));
    element.dispatchEvent(new Event('change', {bubbles: true}));
  };
  if (element instanceof HTMLSelectElement) {
    const options = [...element.options];
    const option = options.find(o => o.value === value) || options.find(o => o.textContent.trim() === value);
    if (!option) return 'error:the select has no option ' + JSON.stringify(value);
    element.value = option.value;
    changed();
    return 'done';
  }
  if (element instanceof HTMLInputElement && (element.type === 'checkbox' || element.type === 'radio')) {
    if (element.checked !== (value === 'true')) element.click();
    return 'done';
  }
  element.focus();
  if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement) {
    try { element.select(); } catch (e) {}
    if (value === '' || !['text', 'search', 'url', 'tel', 'password', 'email', 'number', 'textarea'].includes(element.type)) {
      element.value = value;
      changed();
      return 'done';
    }
    return 'text';
  }
  if (element.isContentEditable) {
    const range = document.createRange();
    range.selectNodeContents(element);
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    return 'text';
  }
  return 'error:the element takes no value';
}"#;

fn object_of(page: i32, node: i64) -> Result<String, String> {
    cdp(page, "DOM.resolveNode", json!({"backendNodeId": node}))
        .map_err(stale)?
        .pointer("/object/objectId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| stale("the element has no object".into()))
}

fn fill_one(page: i32, node: i64, value: &str) -> Result<(), String> {
    let object = object_of(page, node)?;
    let answer = cdp(
        page,
        "Runtime.callFunctionOn",
        json!({"objectId": object, "functionDeclaration": FILL, "arguments": [{"value": value}], "returnByValue": true}),
    )?;
    if let Some(details) = answer.get("exceptionDetails") {
        return Err(exception(details));
    }
    match answer.pointer("/result/value").and_then(Value::as_str).unwrap_or("") {
        "text" => cdp(page, "Input.insertText", json!({"text": value})).map(|_| ()),
        "done" => Ok(()),
        other => Err(other.trim_start_matches("error:").to_string()),
    }
}

fn fill(args: &Value) -> Outcome {
    let page = page(args)?;
    let node = backend(string(args, "uid"))?;
    let value = string(args, "value").ok_or("value is required")?;
    fill_one(page, node, value)?;
    with_snapshot(args, page, format!("Filled uid={node}."))
}

fn fill_form(args: &Value) -> Outcome {
    let page = page(args)?;
    let elements = args.get("elements").and_then(Value::as_array).ok_or("elements is required")?;
    for element in elements {
        let node = backend(string(element, "uid"))?;
        let value = string(element, "value").ok_or("every element needs a value")?;
        fill_one(page, node, value).map_err(|error| format!("uid={node}: {error}"))?;
    }
    with_snapshot(args, page, format!("Filled {} elements.", elements.len()))
}

fn key_event(page: i32, kind: &str, press: &input::Press, key: &str, code: &str, key_code: u32, text: Option<&str>) -> Result<(), String> {
    let mut params = json!({
        "type": kind, "key": key, "code": code,
        "windowsVirtualKeyCode": key_code, "nativeVirtualKeyCode": key_code,
        "modifiers": press.modifier_bits(),
    });
    if let Some(text) = text {
        params["text"] = json!(text);
        params["unmodifiedText"] = json!(text);
    }
    cdp(page, "Input.dispatchKeyEvent", params).map(|_| ())
}

fn press(page: i32, spec: &str) -> Result<(), String> {
    let press = input::parse(spec)?;
    let held: Vec<_> = press.modifiers.iter().filter(|(name, _)| *name != press.key).collect();
    for (name, _) in &held {
        key_event(page, "rawKeyDown", &press, name, &format!("{name}Left"), 0, None)?;
    }
    let down = if press.text.is_some() { "keyDown" } else { "rawKeyDown" };
    key_event(page, down, &press, &press.key, &press.code, press.key_code, press.text.as_deref())?;
    key_event(page, "keyUp", &press, &press.key, &press.code, press.key_code, None)?;
    for (name, _) in held.iter().rev() {
        key_event(page, "keyUp", &press, name, &format!("{name}Left"), 0, None)?;
    }
    Ok(())
}

fn press_key(args: &Value) -> Outcome {
    let page = page(args)?;
    let key = string(args, "key").ok_or("key is required")?;
    let before = loads(page);
    press(page, key)?;
    settle(page, before);
    with_snapshot(args, page, format!("Pressed {key}."))
}

fn type_text(args: &Value) -> Outcome {
    let page = page(args)?;
    let text = string(args, "text").ok_or("text is required")?;
    cdp(page, "Input.insertText", json!({"text": text}))?;
    let before = loads(page);
    if let Some(key) = string(args, "submitKey") {
        press(page, key)?;
        settle(page, before);
    }
    Ok(format!("Typed {} characters.{}", text.chars().count(), dialog_note(page)).into())
}

fn drag(args: &Value) -> Outcome {
    let page = page(args)?;
    let from = center(page, backend(string(args, "from_uid"))?)?;
    let to = center(page, backend(string(args, "to_uid"))?)?;
    mouse(page, "mouseMoved", from, 0)?;
    mouse(page, "mousePressed", from, 1)?;
    for step in 1..=5 {
        let part = f64::from(step) / 5.0;
        mouse(page, "mouseMoved", (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part), 0)?;
    }
    mouse(page, "mouseReleased", to, 1)?;
    with_snapshot(args, page, "Dragged.".into())
}

fn handle_dialog(args: &Value) -> Outcome {
    let page = page(args)?;
    let accept = match string(args, "action") {
        Some("accept") => true,
        Some("dismiss") => false,
        _ => return Err("action must be accept or dismiss".into()),
    };
    ui::answer_dialog(page, accept, string(args, "promptText").map(str::to_string))?;
    Ok(format!("The dialog was {}ed.", if accept { "accept" } else { "dismiss" }).into())
}

fn upload_file(args: &Value) -> Outcome {
    let page = page(args)?;
    let node = backend(string(args, "uid"))?;
    let files: Vec<String> = args
        .get("filePaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str().map(str::to_string))
        .collect();
    if files.is_empty() {
        return Err("filePaths needs at least one file".into());
    }
    if let Some(missing) = files.iter().find(|path| !std::path::Path::new(path).is_file()) {
        return Err(format!("{missing} is not a file"));
    }
    cdp(page, "DOM.setFileInputFiles", json!({"files": files, "backendNodeId": node})).map_err(stale)?;
    with_snapshot(args, page, format!("Gave {} files to uid={node}.", files.len()))
}

fn take_screenshot(args: &Value) -> Outcome {
    let page = page(args)?;
    let format = string(args, "format").unwrap_or("png");
    if !["png", "jpeg", "webp"].contains(&format) {
        return Err(format!("unknown format {format}"));
    }
    let mut params = json!({"format": format});
    if format != "png" {
        if let Some(quality) = number(args, "quality") {
            params["quality"] = json!(quality);
        }
    }
    if let Some(node) = string(args, "uid") {
        let node = backend(Some(node))?;
        let _ = cdp(page, "DOM.scrollIntoViewIfNeeded", json!({"backendNodeId": node}));
        let model = cdp(page, "DOM.getBoxModel", json!({"backendNodeId": node})).map_err(stale)?;
        let border: Vec<f64> = model
            .pointer("/model/border")
            .and_then(Value::as_array)
            .map(|quad| quad.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        if border.len() != 8 {
            return Err("the element is not drawn on the page".into());
        }
        let xs = border.iter().step_by(2);
        let ys = border.iter().skip(1).step_by(2);
        let (left, right) = xs.fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(*x), hi.max(*x)));
        let (top, bottom) = ys.fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(*y), hi.max(*y)));
        let scroll = evaluate(page, "[scrollX, scrollY]").unwrap_or(json!([0, 0]));
        let (sx, sy) = (scroll[0].as_f64().unwrap_or(0.0), scroll[1].as_f64().unwrap_or(0.0));
        params["clip"] = json!({"x": left + sx, "y": top + sy, "width": right - left, "height": bottom - top, "scale": 1});
        params["captureBeyondViewport"] = json!(true);
    } else if flag(args, "fullPage") {
        let metrics = cdp(page, "Page.getLayoutMetrics", json!({}))?;
        let size = metrics.get("cssContentSize").cloned().unwrap_or(Value::Null);
        params["clip"] = json!({
            "x": 0, "y": 0,
            "width": size.get("width").and_then(Value::as_f64).unwrap_or(1.0),
            "height": size.get("height").and_then(Value::as_f64).unwrap_or(1.0),
            "scale": 1,
        });
        params["captureBeyondViewport"] = json!(true);
    }
    let shot = cdp(page, "Page.captureScreenshot", params)?;
    let data = shot.get("data").and_then(Value::as_str).ok_or("no image came back")?.to_string();
    if let Some(path) = string(args, "filePath") {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&data)
            .map_err(|error| format!("the image is not base64: {error}"))?;
        std::fs::write(path, bytes).map_err(|error| format!("cannot write {path}: {error}"))?;
        return Ok(format!("Saved the screenshot of page {page} to {path}.").into());
    }
    Ok(Reply {
        text: format!("A screenshot of page {page}."),
        image: Some((format!("image/{format}"), data)),
    })
}

fn evaluate_script(args: &Value) -> Outcome {
    let page = page(args)?;
    let function = string(args, "function").ok_or("function is required")?;
    let global = cdp(page, "Runtime.evaluate", json!({"expression": "globalThis"}))?
        .pointer("/result/objectId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or("the page has no script context")?;
    let mut arguments = Vec::new();
    for arg in args.get("args").and_then(Value::as_array).into_iter().flatten() {
        arguments.push(json!({"objectId": object_of(page, backend(string(arg, "uid"))?)?}));
    }
    let answer = cdp(
        page,
        "Runtime.callFunctionOn",
        json!({
            "functionDeclaration": function, "objectId": global, "arguments": arguments,
            "awaitPromise": true, "returnByValue": true,
        }),
    )?;
    if let Some(details) = answer.get("exceptionDetails") {
        return Err(format!("the script threw: {}", exception(details)));
    }
    if answer.is_null() {
        return Ok(format!("The script has not finished: it waits on a dialog.{}", dialog_note(page)).into());
    }
    let value = answer.pointer("/result/value").cloned().unwrap_or(Value::Null);
    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
    Ok(format!("The script returned:\n{}{}", text, dialog_note(page)).into())
}

fn paged<T>(items: &[T], args: &Value) -> (usize, usize, usize) {
    let size = number(args, "pageSize").filter(|n| *n > 0).unwrap_or(50) as usize;
    let pages = items.len().div_ceil(size).max(1);
    let index = (number(args, "pageIdx").unwrap_or(0).max(0) as usize).min(pages - 1);
    (index * size, ((index + 1) * size).min(items.len()), pages)
}

fn wanted(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_ascii_lowercase))
        .collect()
}

fn list_console_messages(args: &Value) -> Outcome {
    let page = page(args)?;
    let types = wanted(args, "types");
    let messages: Vec<(usize, Value)> = STATE.pages.lock().expect("pages lock")[&page]
        .console
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, message)| {
            types.is_empty()
                || types.contains(&message["type"].as_str().unwrap_or("").to_ascii_lowercase())
        })
        .collect();
    if messages.is_empty() {
        return Ok(format!("Page {page} has no console messages since it loaded.").into());
    }
    let (from, to, pages) = paged(&messages, args);
    let lines: Vec<String> = messages[from..to]
        .iter()
        .map(|(id, message)| format!("msgid={id} [{}] {}", message["type"].as_str().unwrap_or(""), message["text"].as_str().unwrap_or("")))
        .collect();
    Ok(format!(
        "## Console messages of page {page} ({} in all, list page {} of {pages})\n{}",
        messages.len(),
        from / (to - from).max(1) + 1,
        lines.join("\n")
    )
    .into())
}

fn get_console_message(args: &Value) -> Outcome {
    let page = page(args)?;
    let id = number(args, "msgid").ok_or("msgid is required")? as usize;
    let message = STATE.pages.lock().expect("pages lock")[&page]
        .console
        .get(id)
        .cloned()
        .ok_or_else(|| format!("no console message {id}"))?;
    Ok(format!("## Console message {id}\n{}", serde_json::to_string_pretty(&message).unwrap_or_default()).into())
}

fn list_network_requests(args: &Value) -> Outcome {
    let page = page(args)?;
    let types = wanted(args, "resourceTypes");
    let requests: Vec<(usize, Value)> = STATE.pages.lock().expect("pages lock")[&page]
        .network
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, request)| {
            types.is_empty() || types.contains(&request["type"].as_str().unwrap_or("").to_ascii_lowercase())
        })
        .collect();
    if requests.is_empty() {
        return Ok(format!("Page {page} made no requests since it loaded.").into());
    }
    let (from, to, pages) = paged(&requests, args);
    let lines: Vec<String> = requests[from..to]
        .iter()
        .map(|(id, request)| {
            let state = match (&request["response"]["status"], &request["failed"]) {
                (_, Value::String(error)) => format!(
                    "failed: {}",
                    request["blockedReason"].as_str().map_or(error.as_str(), |reason| reason)
                ),
                (Value::Number(status), _) => status.to_string(),
                _ => "pending".to_string(),
            };
            format!(
                "reqid={id} {} {} [{}] {}",
                request["request"]["method"].as_str().unwrap_or(""),
                request["request"]["url"].as_str().unwrap_or(""),
                state,
                request["type"].as_str().unwrap_or("")
            )
        })
        .collect();
    Ok(format!(
        "## Network requests of page {page} ({} in all, list page {} of {pages})\n{}",
        requests.len(),
        from / (to - from).max(1) + 1,
        lines.join("\n")
    )
    .into())
}

/// The most characters of a body put in the answer; a file takes it whole.
const BODY_SHOWN: usize = 10_000;

fn get_network_request(args: &Value) -> Outcome {
    let page = page(args)?;
    let id = number(args, "reqid").unwrap_or(0) as usize;
    let request = STATE.pages.lock().expect("pages lock")[&page]
        .network
        .get(id)
        .cloned()
        .ok_or_else(|| format!("no request {id}"))?;
    let mut text = format!(
        "{} {}\nRequest headers: {}\n",
        request["request"]["method"].as_str().unwrap_or(""),
        request["request"]["url"].as_str().unwrap_or(""),
        request["request"]["headers"]
    );
    if let Some(post) = request["request"]["postData"].as_str() {
        match string(args, "requestFilePath") {
            Some(path) => {
                std::fs::write(path, post).map_err(|error| format!("cannot write {path}: {error}"))?;
                text.push_str(&format!("Request body saved to {path}.\n"));
            }
            None => text.push_str(&format!("Request body: {post}\n")),
        }
    }
    if let Some(error) = request["failed"].as_str() {
        text.push_str(&format!("Failed: {error}\n"));
    }
    if request["response"].is_object() {
        text.push_str(&format!(
            "Status: {} {}\nResponse headers: {}\n",
            request["response"]["status"],
            request["response"]["statusText"].as_str().unwrap_or(""),
            request["response"]["headers"]
        ));
        let body = cdp(page, "Network.getResponseBody", json!({"requestId": request["requestId"]}));
        match body {
            Ok(body) => {
                let raw = body["body"].as_str().unwrap_or("");
                let encoded = body["base64Encoded"].as_bool().unwrap_or(false);
                match string(args, "responseFilePath") {
                    Some(path) => {
                        let bytes = match encoded {
                            true => base64::engine::general_purpose::STANDARD.decode(raw).unwrap_or_default(),
                            false => raw.as_bytes().to_vec(),
                        };
                        std::fs::write(path, bytes).map_err(|error| format!("cannot write {path}: {error}"))?;
                        text.push_str(&format!("Response body saved to {path}.\n"));
                    }
                    None if encoded => text.push_str(&format!("Response body: binary, {} base64 characters (responseFilePath saves it).\n", raw.len())),
                    None => {
                        let shown: String = raw.chars().take(BODY_SHOWN).collect();
                        let cut = match shown.len() < raw.len() {
                            true => format!("\n(cut at {BODY_SHOWN} characters; responseFilePath saves it whole)"),
                            false => String::new(),
                        };
                        text.push_str(&format!("Response body:\n{shown}{cut}\n"));
                    }
                }
            }
            Err(error) => text.push_str(&format!("No response body: {error}\n")),
        }
    }
    Ok(format!("## Request {id} of page {page}\n{}", text.trim_end()).into())
}

fn resize_page(args: &Value) -> Outcome {
    let page = page(args)?;
    let width = number(args, "width").filter(|n| *n > 0).ok_or("width must be a positive number")? as i32;
    let height = number(args, "height").filter(|n| *n > 0).ok_or("height must be a positive number")? as i32;
    if let Some(state) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
        state.size = (width, height);
    }
    ui::with_browser(page, |browser| {
        if let Some(host) = browser.host() {
            host.was_resized();
        }
    })?;
    std::thread::sleep(Duration::from_millis(200));
    let inner = evaluate(page, "[innerWidth, innerHeight]").unwrap_or(Value::Null);
    Ok(format!("Page {page} is drawn at {width}x{height}; the page sees {inner}.").into())
}

fn emulate(args: &Value) -> Outcome {
    let page = page(args)?;
    let scheme = match string(args, "colorScheme") {
        Some("dark") => "dark",
        Some("light") => "light",
        _ => "",
    };
    cdp(page, "Emulation.setEmulatedMedia", json!({"features": [{"name": "prefers-color-scheme", "value": scheme}]}))?;
    let rate = args.get("cpuThrottlingRate").and_then(Value::as_f64).unwrap_or(1.0).max(1.0);
    cdp(page, "Emulation.setCPUThrottlingRate", json!({"rate": rate}))?;
    // Latency in ms and throughput in bytes per second, as DevTools'
    // presets have them.
    let network = match string(args, "networkConditions") {
        None => json!({"offline": false, "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1}),
        Some("Offline") => json!({"offline": true, "latency": 0, "downloadThroughput": 0, "uploadThroughput": 0}),
        Some("Slow 3G") => json!({"offline": false, "latency": 2000, "downloadThroughput": 50_000, "uploadThroughput": 50_000}),
        Some("Fast 3G") => json!({"offline": false, "latency": 562.5, "downloadThroughput": 180_000, "uploadThroughput": 84_375}),
        Some("Slow 4G") => json!({"offline": false, "latency": 150, "downloadThroughput": 200_000, "uploadThroughput": 84_375}),
        Some("Fast 4G") => json!({"offline": false, "latency": 60, "downloadThroughput": 1_125_000, "uploadThroughput": 375_000}),
        Some(other) => return Err(format!("unknown networkConditions {other}")),
    };
    cdp(page, "Network.emulateNetworkConditions", network)?;
    cdp(page, "Emulation.setUserAgentOverride", json!({"userAgent": string(args, "userAgent").unwrap_or("")}))?;
    match string(args, "viewport") {
        Some(viewport) => {
            let parts: Vec<f64> = viewport.split('x').filter_map(|part| part.trim().parse().ok()).collect();
            let (width, height, scale) = match parts[..] {
                [w, h] => (w, h, 1.0),
                [w, h, s] => (w, h, s),
                _ => return Err(format!("viewport {viewport} is not WIDTHxHEIGHT or WIDTHxHEIGHTxSCALE")),
            };
            cdp(page, "Emulation.setDeviceMetricsOverride", json!({"width": width, "height": height, "deviceScaleFactor": scale, "mobile": false}))?;
        }
        None => {
            cdp(page, "Emulation.clearDeviceMetricsOverride", json!({}))?;
        }
    }
    Ok(format!("Page {page} emulates: {}.", Value::Object(
        args.as_object().cloned().unwrap_or_default().into_iter().filter(|(key, _)| key != "pageId").collect::<Map<_, _>>()
    )).into())
}

fn front_node(page: i32, node: i64) -> Result<i64, String> {
    cdp(page, "DOM.getDocument", json!({"depth": 0}))?;
    cdp(page, "DOM.pushNodesByBackendIdsToFrontend", json!({"backendNodeIds": [node]}))
        .map_err(stale)?
        .pointer("/nodeIds/0")
        .and_then(Value::as_i64)
        .filter(|id| *id != 0)
        .ok_or_else(|| stale("the element is not in the document".into()))
}

fn get_css_styles(args: &Value) -> Outcome {
    let page = page(args)?;
    let node = backend(string(args, "uid"))?;
    cdp(page, "DOM.enable", json!({}))?;
    cdp(page, "CSS.enable", json!({}))?;
    let id = front_node(page, node)?;
    let only = wanted(args, "computedProperties");
    let computed = cdp(page, "CSS.getComputedStyleForNode", json!({"nodeId": id}))?;
    let mut text = String::from("Computed:\n");
    for property in computed["computedStyle"].as_array().into_iter().flatten() {
        let name = property["name"].as_str().unwrap_or("");
        if only.is_empty() || only.contains(&name.to_ascii_lowercase()) {
            text.push_str(&format!("  {name}: {}\n", property["value"].as_str().unwrap_or("")));
        }
    }
    let matched = cdp(page, "CSS.getMatchedStylesForNode", json!({"nodeId": id}))?;
    if let Some(inline) = matched["inlineStyle"]["cssText"].as_str().filter(|css| !css.trim().is_empty()) {
        text.push_str(&format!("Inline style: {inline}\n"));
    }
    text.push_str("Matched rules:\n");
    for rule in matched["matchedCSSRules"].as_array().into_iter().flatten() {
        text.push_str(&format!(
            "  {} {{ {} }} ({})\n",
            rule["rule"]["selectorList"]["text"].as_str().unwrap_or(""),
            rule["rule"]["style"]["cssText"].as_str().unwrap_or("").trim(),
            rule["rule"]["origin"].as_str().unwrap_or("")
        ));
    }
    Ok(format!("## Styles of uid={node}\n{}", text.trim_end()).into())
}

fn dom_lines(node: &Value, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    let uid = node["backendNodeId"].as_i64().unwrap_or(0);
    match node["nodeType"].as_i64() {
        Some(3) => {
            let value = node["nodeValue"].as_str().unwrap_or("").trim();
            if !value.is_empty() {
                let short: String = value.chars().take(200).collect();
                out.push_str(&format!("{indent}{}\n", serde_json::to_string(&short).unwrap_or_default()));
            }
            return;
        }
        Some(1) => {
            let mut tag = format!("{indent}uid={uid} <{}", node["localName"].as_str().unwrap_or(""));
            let attributes: Vec<&str> = node["attributes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            for pair in attributes.chunks(2) {
                if let [name, value] = pair {
                    let short: String = value.chars().take(100).collect();
                    tag.push_str(&format!(" {name}={}", serde_json::to_string(&short).unwrap_or_default()));
                }
            }
            out.push_str(&tag);
            out.push_str(">\n");
        }
        Some(9) => out.push_str(&format!("{indent}uid={uid} #document\n")),
        Some(11) => out.push_str(&format!("{indent}uid={uid} #shadow-root\n")),
        _ => return,
    }
    let children: Vec<&Value> = node["shadowRoots"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(node["contentDocument"].as_object().map(|_| &node["contentDocument"]))
        .chain(node["children"].as_array().into_iter().flatten())
        .collect();
    for child in &children {
        dom_lines(child, depth + 1, out);
    }
    let count = node["childNodeCount"].as_u64().unwrap_or(0) as usize;
    let listed = node["children"].as_array().map_or(0, Vec::len);
    if count > listed {
        out.push_str(&format!("{indent}  … {} more children (get_dom_tree with this uid)\n", count - listed));
    }
}

fn get_dom_tree(args: &Value) -> Outcome {
    let page = page(args)?;
    let depth = number(args, "depth").filter(|n| *n > 0).unwrap_or(6);
    let root = match string(args, "uid") {
        Some(node) => cdp(
            page,
            "DOM.describeNode",
            json!({"backendNodeId": backend(Some(node))?, "depth": depth, "pierce": true}),
        )
        .map_err(stale)?["node"]
            .clone(),
        None => cdp(page, "DOM.getDocument", json!({"depth": depth, "pierce": true}))?["root"].clone(),
    };
    let mut out = String::new();
    dom_lines(&root, 0, &mut out);
    Ok(format!("## DOM of page {page}\n{}", out.trim_end()).into())
}

fn block_network_request(args: &Value) -> Outcome {
    let page = page(args)?;
    let given = args["urlPatterns"].as_array().ok_or("urlPatterns is required")?;
    let raw: Vec<&str> = given.iter().filter_map(Value::as_str).collect();
    if raw.len() != given.len() {
        return Err("urlPatterns must be strings".into());
    }
    let listed: Vec<Value> = raw.iter().map(|pattern| json!({"urlPattern": pattern, "block": true})).collect();
    if cdp(page, "Network.setBlockedURLs", json!({"urlPatterns": listed})).is_err() {
        cdp(page, "Network.setBlockedURLs", json!({"urls": raw}))?;
    }
    Ok(match raw.is_empty() {
        true => format!("Page {page} blocks no requests."),
        false => format!("Page {page} blocks requests to: {}.", raw.join(", ")),
    }
    .into())
}

fn clear_browsing_data() -> Outcome {
    let page = page(&json!({}))?;
    cdp(page, "Network.clearBrowserCache", json!({}))?;
    let (done, deleted) = std::sync::mpsc::channel();
    ui::run(move || ui::delete_cookies(done))?;
    match deleted.recv_timeout(Duration::from_secs(30)) {
        Ok(count) if count >= 0 => Ok(format!("Deleted {count} cookies and emptied the cache.").into()),
        Ok(_) => Err("the cache was emptied, but the cookies could not be reached".into()),
        Err(_) => Err("the cache was emptied, but the cookies were not deleted in 30 seconds".into()),
    }
}

impl Tools {
    pub fn list(&self) -> Vec<Value> {
        definitions()
    }

    pub fn call(&self, name: &str, args: &Value) -> Value {
        let outcome = ui::wait_ready().and_then(|()| match name {
            "list_pages" => list_pages(),
            "new_page" => new_page(args),
            "select_page" => select_page(args),
            "close_page" => close_page(args),
            "navigate_page" => navigate_page(args),
            "wait_for" => wait_for(args),
            "click" => click(args),
            "hover" => hover(args),
            "fill" => fill(args),
            "fill_form" => fill_form(args),
            "press_key" => press_key(args),
            "type_text" => type_text(args),
            "drag" => drag(args),
            "handle_dialog" => handle_dialog(args),
            "upload_file" => upload_file(args),
            "take_snapshot" => take_snapshot(args),
            "take_screenshot" => take_screenshot(args),
            "evaluate_script" => evaluate_script(args),
            "list_console_messages" => list_console_messages(args),
            "get_console_message" => get_console_message(args),
            "list_network_requests" => list_network_requests(args),
            "get_network_request" => get_network_request(args),
            "resize_page" => resize_page(args),
            "emulate" => emulate(args),
            "get_css_styles" => get_css_styles(args),
            "get_dom_tree" => get_dom_tree(args),
            "block_network_request" => block_network_request(args),
            "clear_browsing_data" => clear_browsing_data(),
            _ => Err(format!("unknown tool {name}")),
        });
        match outcome {
            Ok(reply) => {
                let mut content = vec![json!({"type": "text", "text": reply.text})];
                if let Some((mime, data)) = reply.image {
                    content.push(json!({"type": "image", "mimeType": mime, "data": data}));
                }
                json!({"content": content, "isError": false})
            }
            Err(error) => json!({"content": [{"type": "text", "text": error}], "isError": true}),
        }
    }
}
