//! The `frames` view (inocode's docs/plugin-spec.md, section 5): the pages
//! drawn into shared memory for the host, and the host's keys, mouse and
//! IME sent back into the page. The same messages on every system:
//!
//! - The host names the channel in `INOCODE_VIEW_ENDPOINT` (`host:port` on
//!   the loopback interface) and its one-time token in `INOCODE_VIEW_TOKEN`.
//!   Each message is a 4-byte little-endian length and UTF-8 JSON.
//! - Buffers are named shared memory ([`crate::shm`]) of RGBA8 with
//!   premultiplied alpha; `buffer.add` names one with `shm`. Each view
//!   instance has three; a buffer is not drawn into again until the host
//!   gives it back with `frame.release`.
//!
//! Everything here but the reading of the channel runs on CEF's UI thread.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;

use cef::*;
use serde_json::{json, Value};

use crate::shm::Shared;
use crate::ui::{self, STATE};

const BUFFERS: u32 = 3;

static OUT: Mutex<Option<TcpStream>> = Mutex::new(None);

fn send(message: Value) {
    let mut out = OUT.lock().expect("view channel lock");
    let Some(stream) = out.as_mut() else { return };
    let body = message.to_string();
    let mut frame = (body.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(body.as_bytes());
    if stream.write_all(&frame).is_err() {
        *out = None;
    }
}

fn read_message(stream: &mut TcpStream) -> Option<Value> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length).ok()?;
    let mut body = vec![0u8; u32::from_le_bytes(length) as usize];
    stream.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Opens the channel the host named, if it named one, and reads it on a
/// thread of its own.
pub fn connect() {
    let (Ok(endpoint), Ok(token)) = (
        std::env::var("INOCODE_VIEW_ENDPOINT"),
        std::env::var("INOCODE_VIEW_TOKEN"),
    ) else {
        return;
    };
    let stream = match TcpStream::connect(&endpoint) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("cannot reach the view channel {endpoint}: {error}");
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    let Ok(reader) = stream.try_clone() else { return };
    *OUT.lock().expect("view channel lock") = Some(stream);
    send(json!({"type": "hello", "token": token, "api": 1, "plugin": "cef-browser"}));
    std::thread::spawn(move || {
        let mut reader = reader;
        while let Some(message) = read_message(&mut reader) {
            ui::post(Box::new(move || handle(message)));
        }
        *OUT.lock().expect("view channel lock") = None;
    });
}

struct Buffer {
    id: u32,
    memory: Shared,
    busy: bool,
}

struct View {
    page: i32,
    width: i32,
    height: i32,
    buffers: Vec<Buffer>,
    next_buffer: u32,
    /// A frame is waiting for a free buffer.
    waiting: bool,
    paused: bool,
}

/// What a page drew last, in physical pixels, BGRA as CEF gives it.
#[derive(Default)]
struct Drawn {
    view: Vec<u8>,
    width: i32,
    height: i32,
    popup: Option<(Rect, Vec<u8>, i32, i32)>,
    popup_rect: Option<Rect>,
    ime_rect: [i32; 4],
}

thread_local! {
    static VIEWS: RefCell<BTreeMap<i64, View>> = const { RefCell::new(BTreeMap::new()) };
    static DRAWN: RefCell<BTreeMap<i32, Drawn>> = const { RefCell::new(BTreeMap::new()) };
}

fn int(message: &Value, key: &str) -> i64 {
    message.get(key).and_then(Value::as_f64).unwrap_or(0.0) as i64
}

fn scale_of(message: &Value) -> f32 {
    message.get("scale").and_then(Value::as_f64).filter(|s| *s > 0.0).unwrap_or(1.0) as f32
}

/// Sets the size CEF draws a page at from a view's physical size.
fn size_page(page: i32, width: i64, height: i64, scale: f32) {
    if let Some(state) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
        state.size = (
            ((width as f32) / scale).round().max(1.0) as i32,
            ((height as f32) / scale).round().max(1.0) as i32,
        );
        state.scale = scale;
    }
    if let Some(host) = ui::browser(page).and_then(|browser| browser.host()) {
        host.notify_screen_info_changed();
        host.was_resized();
        host.invalidate(PaintElementType::VIEW);
    }
}

fn handle(message: Value) {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    let instance = int(&message, "instance");
    match kind {
        "hello_ok" => {}
        "view.open" => open(instance, &message),
        "view.close" => close(instance),
        "view.resize" => {
            let page = VIEWS.with(|views| {
                let mut views = views.borrow_mut();
                let view = views.get_mut(&instance)?;
                view.width = int(&message, "width") as i32;
                view.height = int(&message, "height") as i32;
                Some(view.page)
            });
            if let Some(page) = page {
                size_page(page, int(&message, "width"), int(&message, "height"), scale_of(&message));
            }
        }
        "view.visible" => with_host(instance, |host| {
            host.was_hidden(i32::from(message.get("visible") == Some(&Value::Bool(false))))
        }),
        "focus" => with_host(instance, |host| {
            host.set_focus(i32::from(message.get("focused") == Some(&Value::Bool(true))))
        }),
        "frame.release" => release(instance, int(&message, "buffer") as u32),
        "paused" => VIEWS.with(|views| {
            if let Some(view) = views.borrow_mut().get_mut(&instance) {
                view.paused = message.get("paused") == Some(&Value::Bool(true));
            }
        }),
        "key" if message.get("key").and_then(Value::as_str) == Some("F12") => {
            let paused = VIEWS.with(|views| views.borrow().get(&instance).is_none_or(|view| view.paused));
            if let (false, Some("down"), Some(page)) =
                (paused, message.get("kind").and_then(Value::as_str), page_of(instance))
            {
                ui::show_devtools(page, None);
            }
        }
        "context.select" | "context.cancel" => {
            if let Some(page) = page_of(instance) {
                let command = message.get("command").and_then(Value::as_i64).map(|command| command as i32);
                ui::menu_answer(page, command.filter(|_| kind == "context.select"));
            }
        }
        "browsing-data.clear" => ui::clear_browsing_data(instance),
        "pointer" | "wheel" | "key" | "ime.preedit" | "ime.commit" => {
            let paused = VIEWS.with(|views| views.borrow().get(&instance).is_none_or(|view| view.paused));
            if !paused {
                input(instance, kind, &message);
            }
        }
        // `theme` and `a11y.action` need nothing from a page drawn by CEF
        // yet; unknown messages are left alone.
        _ => {}
    }
}

fn page_of(instance: i64) -> Option<i32> {
    VIEWS.with(|views| views.borrow().get(&instance).map(|view| view.page))
}

fn with_host(instance: i64, job: impl FnOnce(&BrowserHost)) {
    if let Some(host) = page_of(instance).and_then(ui::browser).and_then(|browser| browser.host()) {
        job(&host);
    }
}

fn open(instance: i64, message: &Value) {
    if message.get("view").and_then(Value::as_str) != Some("browser") {
        return;
    }
    let url = message.pointer("/args/url").and_then(Value::as_str).map(str::to_string);
    let selected = *STATE.selected.lock().expect("selected lock");
    let page = match (url, selected) {
        (Some(url), _) if crate::sites::blocked(&url).is_none() => ui::create(&url),
        (_, Some(page)) => Some(page),
        _ => ui::create("about:blank"),
    };
    let Some(page) = page else { return };
    let (width, height) = (int(message, "width") as i32, int(message, "height") as i32);
    VIEWS.with(|views| {
        views.borrow_mut().insert(
            instance,
            View { page, width, height, buffers: Vec::new(), next_buffer: 1, waiting: false, paused: false },
        )
    });
    size_page(page, width.into(), height.into(), scale_of(message));
}

fn close(instance: i64) {
    let view = VIEWS.with(|views| views.borrow_mut().remove(&instance));
    if let Some(view) = view {
        for buffer in view.buffers {
            send(json!({"type": "buffer.remove", "instance": instance, "buffer": buffer.id}));
        }
    }
}

fn release(instance: i64, id: u32) {
    let (page, waiting) = VIEWS.with(|views| {
        let mut views = views.borrow_mut();
        let Some(view) = views.get_mut(&instance) else { return (None, false) };
        if let Some(buffer) = view.buffers.iter_mut().find(|buffer| buffer.id == id) {
            buffer.busy = false;
        }
        (Some(view.page), std::mem::take(&mut view.waiting))
    });
    if let (Some(page), true) = (page, waiting) {
        present(page);
    }
}

/// Keeps what CEF drew for `page` and hands it to the views that show it.
pub fn paint(page: i32, kind: PaintElementType, buffer: *const u8, width: i32, height: i32) {
    if buffer.is_null() || width <= 0 || height <= 0 {
        return;
    }
    let pixels = unsafe { std::slice::from_raw_parts(buffer, (width * height * 4) as usize) }.to_vec();
    DRAWN.with(|drawn| {
        let mut drawn = drawn.borrow_mut();
        let drawn = drawn.entry(page).or_default();
        match kind {
            PaintElementType::POPUP => {
                if let Some(rect) = drawn.popup_rect.clone() {
                    drawn.popup = Some((rect, pixels, width, height));
                }
            }
            _ => {
                drawn.view = pixels;
                drawn.width = width;
                drawn.height = height;
            }
        }
    });
    present(page);
}

pub fn popup_show(page: i32, show: bool) {
    if !show {
        DRAWN.with(|drawn| {
            if let Some(drawn) = drawn.borrow_mut().get_mut(&page) {
                drawn.popup = None;
                drawn.popup_rect = None;
            }
        });
        present(page);
    }
}

pub fn popup_size(page: i32, rect: &Rect) {
    let scale = STATE.pages.lock().expect("pages lock").get(&page).map_or(1.0, |page| page.scale);
    let physical = Rect {
        x: (rect.x as f32 * scale).round() as i32,
        y: (rect.y as f32 * scale).round() as i32,
        width: (rect.width as f32 * scale).round() as i32,
        height: (rect.height as f32 * scale).round() as i32,
    };
    DRAWN.with(|drawn| drawn.borrow_mut().entry(page).or_default().popup_rect = Some(physical));
}

/// Copies BGRA into RGBA; both are premultiplied.
fn swizzle(from: &[u8], to: &mut [u8]) {
    for (source, target) in from.chunks_exact(4).zip(to.chunks_exact_mut(4)) {
        target[0] = source[2];
        target[1] = source[1];
        target[2] = source[0];
        target[3] = source[3];
    }
}

/// Draws the latest frame of `page` into a free buffer of each view that
/// shows it, with the popup on top, and tells the host.
fn present(page: i32) {
    DRAWN.with(|drawn| {
        let drawn = drawn.borrow();
        let Some(drawn) = drawn.get(&page).filter(|drawn| !drawn.view.is_empty()) else { return };
        VIEWS.with(|views| {
            for (instance, view) in views.borrow_mut().iter_mut().filter(|(_, view)| view.page == page) {
                draw_into(*instance, view, drawn);
            }
        });
    });
}

fn draw_into(instance: i64, view: &mut View, drawn: &Drawn) {
    let (width, height) = (drawn.width, drawn.height);
    let len = (width * height * 4) as usize;
    if view.buffers.first().is_some_and(|buffer| buffer.memory.len() != len) {
        for buffer in view.buffers.drain(..) {
            send(json!({"type": "buffer.remove", "instance": instance, "buffer": buffer.id}));
        }
    }
    while view.buffers.len() < BUFFERS as usize {
        let memory = match Shared::new(len) {
            Ok(memory) => memory,
            Err(error) => {
                eprintln!("{error}");
                return;
            }
        };
        let id = view.next_buffer;
        view.next_buffer += 1;
        send(json!({
            "type": "buffer.add", "instance": instance, "buffer": id, "shm": memory.name,
            "width": width, "height": height, "stride": width * 4, "format": "rgba8_premultiplied",
        }));
        view.buffers.push(Buffer { id, memory, busy: false });
    }
    let Some(buffer) = view.buffers.iter_mut().find(|buffer| !buffer.busy) else {
        view.waiting = true;
        return;
    };
    let target = buffer.memory.bytes();
    swizzle(&drawn.view, target);
    if let Some((rect, pixels, popup_width, popup_height)) = &drawn.popup {
        for row in 0..*popup_height {
            let y = rect.y + row;
            if y < 0 || y >= height {
                continue;
            }
            let left = rect.x.max(0);
            let right = (rect.x + popup_width).min(width);
            if left >= right {
                continue;
            }
            let from = ((row * popup_width + (left - rect.x)) * 4) as usize;
            let to = ((y * width + left) * 4) as usize;
            let count = ((right - left) * 4) as usize;
            swizzle(&pixels[from..from + count], &mut target[to..to + count]);
        }
    }
    buffer.busy = true;
    send(json!({"type": "frame.ready", "instance": instance, "buffer": buffer.id, "damage": []}));
}

fn modifiers(message: &Value) -> u32 {
    let mut flags = 0;
    for name in message.get("modifiers").and_then(Value::as_array).into_iter().flatten() {
        flags |= match name.as_str().unwrap_or("") {
            "shift" => 2,
            "ctrl" | "control" => 4,
            "alt" => 8,
            "meta" | "cmd" | "command" => 128,
            _ => 0,
        };
    }
    for name in message.get("buttons").and_then(Value::as_array).into_iter().flatten() {
        flags |= match name.as_str().unwrap_or("") {
            "left" => 16,
            "middle" => 32,
            "right" => 64,
            _ => 0,
        };
    }
    flags
}

fn input(instance: i64, kind: &str, message: &Value) {
    let Some(page) = page_of(instance) else { return };
    let Some(host) = ui::browser(page).and_then(|browser| browser.host()) else { return };
    let scale = STATE.pages.lock().expect("pages lock").get(&page).map_or(1.0, |page| page.scale);
    let mouse = || MouseEvent {
        x: (int(message, "x") as f32 / scale).round() as i32,
        y: (int(message, "y") as f32 / scale).round() as i32,
        modifiers: modifiers(message),
    };
    match kind {
        "pointer" => {
            let event = mouse();
            let button = match message.get("button").and_then(Value::as_str) {
                Some("right") => MouseButtonType::RIGHT,
                Some("middle") => MouseButtonType::MIDDLE,
                _ => MouseButtonType::LEFT,
            };
            let clicks = int(message, "clicks").max(1) as i32;
            match message.get("kind").and_then(Value::as_str) {
                Some("down") => host.send_mouse_click_event(Some(&event), button, 0, clicks),
                Some("up") => host.send_mouse_click_event(Some(&event), button, 1, clicks),
                Some("leave") => host.send_mouse_move_event(Some(&event), 1),
                _ => host.send_mouse_move_event(Some(&event), 0),
            }
        }
        "wheel" => {
            // DOM deltas grow downward and CEF's upward; a line is 40 pixels
            // as on Windows, where a notch of 120 is three lines.
            let step = match message.get("unit").and_then(Value::as_str) {
                Some("line") => 40.0,
                _ => 1.0 / scale as f64,
            };
            let delta = |key: &str| -(message.get(key).and_then(Value::as_f64).unwrap_or(0.0) * step).round() as i32;
            host.send_mouse_wheel_event(Some(&mouse()), delta("dx"), delta("dy"));
        }
        "key" => {
            let key = message.get("key").and_then(Value::as_str).unwrap_or("");
            let code = message.get("code").and_then(Value::as_str).unwrap_or("");
            let flags = modifiers(message);
            let windows_key_code = crate::input::windows_key_code(key, code) as i32;
            let event = |type_, character: u16| KeyEvent {
                type_,
                modifiers: flags,
                windows_key_code,
                native_key_code: 0,
                is_system_key: 0,
                character,
                unmodified_character: character,
                focus_on_editable_field: 0,
                ..Default::default()
            };
            match message.get("kind").and_then(Value::as_str) {
                Some("up") => host.send_key_event(Some(&event(KeyEventType::KEYUP, 0))),
                _ => {
                    host.send_key_event(Some(&event(KeyEventType::RAWKEYDOWN, 0)));
                    let text = message.get("text").and_then(Value::as_str).unwrap_or("");
                    if flags & (4 | 8 | 128) == 0 {
                        for unit in text.encode_utf16() {
                            host.send_key_event(Some(&KeyEvent {
                                windows_key_code: unit as i32,
                                ..event(KeyEventType::CHAR, unit)
                            }));
                        }
                    }
                }
            }
        }
        "ime.preedit" => {
            let text = message.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                host.ime_cancel_composition();
                return;
            }
            let units = text.encode_utf16().count() as u32;
            let underlines: Vec<CompositionUnderline> = message
                .get("segments")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|segment| CompositionUnderline {
                    range: Range {
                        from: segment.pointer("/range/0").and_then(Value::as_u64).unwrap_or(0) as u32,
                        to: segment.pointer("/range/1").and_then(Value::as_u64).unwrap_or(units as u64) as u32,
                    },
                    thick: i32::from(segment.get("style").and_then(Value::as_str) == Some("thick")),
                    style: CompositionUnderlineStyle::SOLID,
                    ..Default::default()
                })
                .collect();
            let cursor = Range {
                from: message.pointer("/cursor/0").and_then(Value::as_u64).unwrap_or(units as u64) as u32,
                to: message.pointer("/cursor/1").and_then(Value::as_u64).unwrap_or(units as u64) as u32,
            };
            host.ime_set_composition(
                Some(&CefString::from(text)),
                Some(&underlines),
                Some(&NO_RANGE),
                Some(&cursor),
            );
        }
        "ime.commit" => {
            let text = message.get("text").and_then(Value::as_str).unwrap_or("");
            host.ime_commit_text(Some(&CefString::from(text)), Some(&NO_RANGE), 0);
        }
        _ => {}
    }
}

/// CEF's invalid range: nothing of the text is replaced.
const NO_RANGE: Range = Range { from: u32::MAX, to: u32::MAX };

fn instances_of(page: i32) -> Vec<i64> {
    VIEWS.with(|views| {
        views.borrow().iter().filter(|(_, view)| view.page == page).map(|(instance, _)| *instance).collect()
    })
}

pub fn cursor(page: i32, kind: CursorType) {
    let shape = match kind {
        CursorType::HAND => "pointer",
        CursorType::IBEAM | CursorType::VERTICALTEXT => "text",
        CursorType::WAIT => "wait",
        CursorType::PROGRESS => "progress",
        CursorType::CROSS => "crosshair",
        CursorType::MOVE => "move",
        CursorType::HELP => "help",
        CursorType::EASTWESTRESIZE | CursorType::EASTRESIZE | CursorType::WESTRESIZE | CursorType::COLUMNRESIZE => "ew-resize",
        CursorType::NORTHSOUTHRESIZE | CursorType::NORTHRESIZE | CursorType::SOUTHRESIZE | CursorType::ROWRESIZE => "ns-resize",
        CursorType::NOTALLOWED | CursorType::NODROP => "not-allowed",
        CursorType::GRAB => "grab",
        CursorType::GRABBING => "grabbing",
        CursorType::NONE => "none",
        _ => "default",
    };
    for instance in instances_of(page) {
        send(json!({"type": "cursor", "instance": instance, "shape": shape}));
    }
}

/// Shows the menu of `page` at `at` (view coordinates) in the views that
/// show the page. False when none does: nobody can choose from it.
pub fn context_menu(page: i32, at: (i32, i32), items: Vec<Value>) -> bool {
    let instances = instances_of(page);
    let scale = STATE.pages.lock().expect("pages lock").get(&page).map_or(1.0, |page| page.scale);
    let (x, y) = ((at.0 as f32 * scale).round() as i32, (at.1 as f32 * scale).round() as i32);
    for instance in &instances {
        send(json!({"type": "context.menu", "instance": instance, "x": x, "y": y, "items": items}));
    }
    !instances.is_empty()
}

/// Tells the view `instance` that the browsing data is gone: `cookies`
/// were deleted, or -1 when the cookies could not be reached.
pub fn data_cleared(instance: i64, cookies: i32) {
    send(json!({"type": "browsing-data.cleared", "instance": instance, "cookies": cookies}));
}

pub fn status(page: i32, text: &str) {
    for instance in instances_of(page) {
        send(json!({"type": "status", "instance": instance, "text": text}));
    }
}

/// Tells the host where the text being typed is, for its IME window.
pub fn ime_bounds(page: i32, bounds: &[Rect]) {
    let scale = STATE.pages.lock().expect("pages lock").get(&page).map_or(1.0, |page| page.scale);
    let Some(last) = bounds.last() else { return };
    let rect = [
        (last.x as f32 * scale).round() as i32,
        (last.y as f32 * scale).round() as i32,
        (last.width.max(1) as f32 * scale).round() as i32,
        (last.height as f32 * scale).round() as i32,
    ];
    DRAWN.with(|drawn| drawn.borrow_mut().entry(page).or_default().ime_rect = rect);
    for instance in instances_of(page) {
        send(json!({"type": "ime.state", "instance": instance, "enabled": true, "rect": rect}));
    }
}

/// CEF tells that text can be typed before it tells where, so until
/// [`ime_bounds`] gives a place the message has no `rect`.
pub fn ime_enabled(page: i32, enabled: bool) {
    let rect = DRAWN.with(|drawn| drawn.borrow().get(&page).map_or([0; 4], |drawn| drawn.ime_rect));
    for instance in instances_of(page) {
        let mut message = json!({"type": "ime.state", "instance": instance, "enabled": enabled});
        if rect != [0; 4] {
            message["rect"] = json!(rect);
        }
        send(message);
    }
}

/// Forgets a closed page; its views show nothing more.
pub fn forget(page: i32) {
    DRAWN.with(|drawn| drawn.borrow_mut().remove(&page));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_becomes_rgba() {
        let mut out = [0u8; 8];
        swizzle(&[1, 2, 3, 4, 5, 6, 7, 8], &mut out);
        assert_eq!(out, [3, 2, 1, 4, 7, 6, 5, 8]);
    }
}
