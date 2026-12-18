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
//! - Each view instance shows a page of its own under a toolbar
//!   ([`crate::toolbar`]), and names its tab with `view.title`. Both are
//!   browsers drawn off screen and put together in the instance's buffers.
//!   The pointer goes to the part under it, or to the part a held button
//!   was pressed in; keys and the IME go to the part last pressed in.
//!
//! Everything here but the reading of the channel runs on CEF's UI thread.
//! CEF may call back into this module from inside a CEF call, so no CEF
//! call is made while [`VIEWS`] or [`DRAWN`] is borrowed.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;

use cef::*;
use serde_json::{json, Value};

use crate::shm::Shared;
use crate::toolbar;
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

/// The two parts of a view: the toolbar at the top and the page below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Bar,
    Page,
}

struct View {
    page: i32,
    bar: Option<i32>,
    /// The size the host gave, in physical pixels, and its scale.
    width: i32,
    height: i32,
    scale: f32,
    buffers: Vec<Buffer>,
    next_buffer: u32,
    /// A frame is waiting for a free buffer.
    waiting: bool,
    paused: bool,
    /// The host's keys come to this view.
    focused: bool,
    /// The part the keys and the IME go to.
    keys: Part,
    /// The part under the pointer, and the part a held button was pressed in.
    hover: Option<Part>,
    captured: Option<Part>,
    /// The host's theme tokens, for the toolbar.
    theme: Value,
}

impl View {
    fn bar_height(&self) -> i32 {
        match self.bar {
            Some(_) => toolbar::physical_height(self.scale).min(self.height.max(0)),
            None => 0,
        }
    }

    fn browser(&self, part: Part) -> Option<i32> {
        match part {
            Part::Bar => self.bar,
            Part::Page => Some(self.page),
        }
    }

    /// Where `part` starts, in physical pixels from the view's top.
    fn top(&self, part: Part) -> i32 {
        match part {
            Part::Bar => 0,
            Part::Page => self.bar_height(),
        }
    }

    fn part_of(&self, id: i32) -> Option<Part> {
        if id == self.page {
            Some(Part::Page)
        } else if self.bar == Some(id) {
            Some(Part::Bar)
        } else {
            None
        }
    }
}

/// The part of a view under a pointer at physical `y`.
fn part_at(y: i32, bar_height: i32) -> Part {
    match y < bar_height {
        true => Part::Bar,
        false => Part::Page,
    }
}

/// What a page or a toolbar drew last, in physical pixels, BGRA as CEF
/// gives it, and what it said of its cursor and IME.
#[derive(Default)]
struct Drawn {
    view: Vec<u8>,
    width: i32,
    height: i32,
    popup: Option<(Rect, Vec<u8>, i32, i32)>,
    popup_rect: Option<Rect>,
    ime_rect: [i32; 4],
    ime_enabled: bool,
    cursor: Option<&'static str>,
}

/// What the toolbar and the tab show of a page.
#[derive(Default)]
struct Nav {
    url: String,
    title: String,
    loading: bool,
    back: bool,
    forward: bool,
}

impl Nav {
    fn tab_title(&self) -> &str {
        match self.title.trim().is_empty() {
            true => &self.url,
            false => &self.title,
        }
    }
}

thread_local! {
    static VIEWS: RefCell<BTreeMap<i64, View>> = const { RefCell::new(BTreeMap::new()) };
    static DRAWN: RefCell<BTreeMap<i32, Drawn>> = const { RefCell::new(BTreeMap::new()) };
    static NAV: RefCell<BTreeMap<i32, Nav>> = const { RefCell::new(BTreeMap::new()) };
}

fn int(message: &Value, key: &str) -> i64 {
    message.get(key).and_then(Value::as_f64).unwrap_or(0.0) as i64
}

fn scale_of(message: &Value) -> f32 {
    message.get("scale").and_then(Value::as_f64).filter(|s| *s > 0.0).unwrap_or(1.0) as f32
}

fn logical(physical: i32, scale: f32) -> i32 {
    ((physical as f32) / scale).round().max(1.0) as i32
}

fn with_view<T>(instance: i64, job: impl FnOnce(&mut View) -> T) -> Option<T> {
    VIEWS.with(|views| views.borrow_mut().get_mut(&instance).map(job))
}

fn host_of(id: i32) -> Option<BrowserHost> {
    ui::any_browser(id).and_then(|browser| browser.host())
}

/// The scale and the size in device-independent pixels of the toolbar `bar`.
pub fn bar_geometry(bar: i32) -> Option<(f32, (i32, i32))> {
    VIEWS.with(|views| {
        let views = views.borrow();
        let view = views.values().find(|view| view.bar == Some(bar))?;
        Some((view.scale, (logical(view.width, view.scale), toolbar::HEIGHT)))
    })
}

/// Sizes the page and the toolbar of a view from the view's size.
fn size_view(instance: i64) {
    let Some((page, bar, width, height, scale)) =
        with_view(instance, |view| (view.page, view.bar, view.width, view.height - view.bar_height(), view.scale))
    else {
        return;
    };
    if let Some(state) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
        state.size = (logical(width, scale), logical(height, scale));
        state.scale = scale;
    }
    for host in [Some(page), bar].into_iter().flatten().filter_map(host_of) {
        host.notify_screen_info_changed();
        host.was_resized();
        host.invalidate(PaintElementType::VIEW);
    }
}

fn handle(message: Value) {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    let instance = int(&message, "instance");
    let paused = || VIEWS.with(|views| views.borrow().get(&instance).is_none_or(|view| view.paused));
    match kind {
        "hello_ok" => {}
        "view.open" => open(instance, &message),
        "view.close" => close(instance),
        "view.resize" => {
            let found = with_view(instance, |view| {
                view.width = int(&message, "width") as i32;
                view.height = int(&message, "height") as i32;
                view.scale = scale_of(&message);
            });
            if found.is_some() {
                size_view(instance);
            }
        }
        "view.visible" => {
            let hidden = i32::from(message.get("visible") == Some(&Value::Bool(false)));
            let ids = with_view(instance, |view| [Some(view.page), view.bar]).unwrap_or_default();
            for host in ids.into_iter().flatten().filter_map(host_of) {
                host.was_hidden(hidden);
            }
        }
        "focus" => {
            let focused = message.get("focused") == Some(&Value::Bool(true));
            if with_view(instance, |view| view.focused = focused).is_some() {
                apply_focus(instance);
            }
        }
        "theme" => {
            let tokens = message.get("tokens").and_then(Value::as_object).cloned().unwrap_or_default();
            let bar = with_view(instance, |view| {
                if let Some(theme) = view.theme.as_object_mut() {
                    theme.extend(tokens);
                }
                view.bar.map(|bar| (bar, toolbar::theme_script(&view.theme)))
            });
            if let Some((bar, script)) = bar.flatten() {
                run_script(bar, &script);
            }
        }
        "frame.release" => release(instance, int(&message, "buffer") as u32),
        "paused" => {
            with_view(instance, |view| view.paused = message.get("paused") == Some(&Value::Bool(true)));
        }
        "key" if message.get("key").and_then(Value::as_str) == Some("F12") => {
            if let (false, Some("down"), Some(page)) = (
                paused(),
                message.get("kind").and_then(Value::as_str),
                with_view(instance, |view| view.page),
            ) {
                ui::show_devtools(page, None);
            }
        }
        "context.select" | "context.cancel" => {
            let command = message.get("command").and_then(Value::as_i64).map(|command| command as i32);
            let ids = with_view(instance, |view| [Some(view.page), view.bar]).unwrap_or_default();
            for id in ids.into_iter().flatten() {
                ui::menu_answer(id, command.filter(|_| kind == "context.select"));
            }
        }
        "pointer" if !paused() => pointer(instance, &message),
        "wheel" | "key" | "ime.preedit" | "ime.commit" if !paused() => input(instance, kind, &message),
        // `a11y.action` needs nothing from a page drawn by CEF yet; unknown
        // messages are left alone.
        _ => {}
    }
}

fn open(instance: i64, message: &Value) {
    if message.get("view").and_then(Value::as_str) != Some("browser") {
        return;
    }
    let url = message
        .pointer("/args/url")
        .and_then(Value::as_str)
        .filter(|url| crate::sites::blocked(url).is_none())
        .map(str::to_string);
    let first = VIEWS.with(|views| views.borrow().is_empty());
    let selected = *STATE.selected.lock().expect("selected lock");
    let page = match (url, selected) {
        (Some(url), _) => ui::create(&url),
        (None, Some(page)) if first && ui::browser(page).is_some() => Some(page),
        _ => ui::create(&crate::home_page()),
    };
    let Some(page) = page else { return };
    let bar = ui::create_bar();
    let theme = message.pointer("/theme/tokens").filter(|tokens| tokens.is_object()).cloned().unwrap_or(json!({}));
    VIEWS.with(|views| {
        views.borrow_mut().insert(
            instance,
            View {
                page,
                bar,
                width: int(message, "width") as i32,
                height: int(message, "height") as i32,
                scale: scale_of(message),
                buffers: Vec::new(),
                next_buffer: 1,
                waiting: false,
                paused: false,
                focused: false,
                keys: Part::Page,
                hover: None,
                captured: None,
                theme,
            },
        )
    });
    size_view(instance);
    let title = NAV.with(|nav| nav.borrow().get(&page).map(|nav| nav.tab_title().to_string()));
    let title = title.filter(|title| !title.is_empty()).or_else(|| ui::address(page)).unwrap_or_default();
    send(json!({"type": "view.title", "instance": instance, "title": title}));
}

/// Closes a view with its toolbar, and its page unless another view shows
/// it or it is the last page.
fn close(instance: i64) {
    let Some(view) = VIEWS.with(|views| views.borrow_mut().remove(&instance)) else { return };
    for buffer in &view.buffers {
        send(json!({"type": "buffer.remove", "instance": instance, "buffer": buffer.id}));
    }
    if let Some(host) = view.bar.and_then(host_of) {
        host.close_browser(1);
    }
    let shown = VIEWS.with(|views| views.borrow().values().any(|other| other.page == view.page));
    let last = STATE.pages.lock().expect("pages lock").len() <= 1;
    if !shown && !last {
        if let Some(host) = host_of(view.page) {
            host.close_browser(1);
        }
    }
}

/// Gives CEF's focus to the part of a view that takes the keys while the
/// host's keys come to the view, and takes it from the other part.
fn apply_focus(instance: i64) {
    let Some((keys, focused, page, bar)) = with_view(instance, |view| (view.keys, view.focused, view.page, view.bar))
    else {
        return;
    };
    let mut parts = [(Part::Page, Some(page)), (Part::Bar, bar)];
    // The part that loses the focus lets go of it first.
    parts.sort_by_key(|(part, _)| *part == keys && focused);
    for (part, id) in parts {
        if let Some(host) = id.and_then(host_of) {
            host.set_focus(i32::from(focused && part == keys));
        }
    }
}

/// Sends the keys and the IME of a view to `part`.
fn set_keys(instance: i64, part: Part) {
    let changed = with_view(instance, |view| std::mem::replace(&mut view.keys, part) != part).unwrap_or(false);
    if !changed {
        return;
    }
    apply_focus(instance);
    let Some((id, top)) = with_view(instance, |view| view.browser(part).map(|id| (id, view.top(part)))).flatten() else {
        return;
    };
    let (enabled, rect) = DRAWN.with(|drawn| drawn.borrow().get(&id).map_or((false, [0; 4]), |drawn| (drawn.ime_enabled, drawn.ime_rect)));
    send(ime_state(instance, enabled, rect, top));
}

/// Makes the page of a view the one the AI's tools act on, as the person
/// works in it.
fn select(instance: i64) {
    let Some(page) = with_view(instance, |view| view.page) else { return };
    let open = STATE.pages.lock().expect("pages lock").contains_key(&page);
    if open {
        *STATE.selected.lock().expect("selected lock") = Some(page);
    }
}

fn pointer(instance: i64, message: &Value) {
    let kind = message.get("kind").and_then(Value::as_str).unwrap_or("move");
    let y = int(message, "y") as i32;
    let held = message.get("buttons").and_then(Value::as_array).is_some_and(|buttons| !buttons.is_empty());
    let Some((part, target, left, entered, scale)) = with_view(instance, |view| {
        let part = view.captured.unwrap_or_else(|| part_at(y, view.bar_height()));
        let (left, entered) = match kind {
            "leave" => (view.hover.take(), false),
            _ => {
                let old = view.hover.replace(part);
                (old.filter(|old| *old != part), old != Some(part))
            }
        };
        match kind {
            "down" => view.captured = Some(part),
            "up" if !held => view.captured = None,
            _ => {}
        }
        let left = left.and_then(|left| Some((view.browser(left)?, view.top(left))));
        let target = view.browser(part).map(|id| (id, view.top(part)));
        (part, target, left, entered, view.scale)
    }) else {
        return;
    };
    if let Some((id, top)) = left {
        let mut leave = message.clone();
        leave["kind"] = json!("leave");
        send_input(id, top, scale, "pointer", &leave);
    }
    let Some((id, top)) = target.filter(|_| kind != "leave") else { return };
    if entered {
        // CEF tells only changes of the cursor, so the part the pointer
        // comes into gets the shape it last asked for.
        let shape = DRAWN.with(|drawn| drawn.borrow().get(&id).and_then(|drawn| drawn.cursor));
        send(json!({"type": "cursor", "instance": instance, "shape": shape.unwrap_or("default")}));
    }
    if kind == "down" {
        select(instance);
        set_keys(instance, part);
    }
    send_input(id, top, scale, "pointer", message);
}

fn input(instance: i64, kind: &str, message: &Value) {
    let y = int(message, "y") as i32;
    let Some((target, scale)) = with_view(instance, |view| {
        let part = match kind {
            "wheel" => view.captured.unwrap_or_else(|| part_at(y, view.bar_height())),
            _ => view.keys,
        };
        (view.browser(part).map(|id| (id, view.top(part))), view.scale)
    }) else {
        return;
    };
    if kind == "key" && message.get("kind").and_then(Value::as_str) == Some("down") {
        select(instance);
    }
    if let Some((id, top)) = target {
        send_input(id, top, scale, kind, message);
    }
}

fn release(instance: i64, id: u32) {
    let waiting = with_view(instance, |view| {
        if let Some(buffer) = view.buffers.iter_mut().find(|buffer| buffer.id == id) {
            buffer.busy = false;
        }
        std::mem::take(&mut view.waiting)
    });
    if waiting == Some(true) {
        present_where(|shown, _| shown == instance);
    }
}

/// Keeps what CEF drew for the page or toolbar `id` and hands it to the
/// views that show it.
pub fn paint(id: i32, kind: PaintElementType, buffer: *const u8, width: i32, height: i32) {
    if buffer.is_null() || width <= 0 || height <= 0 {
        return;
    }
    let pixels = unsafe { std::slice::from_raw_parts(buffer, (width * height * 4) as usize) }.to_vec();
    DRAWN.with(|drawn| {
        let mut drawn = drawn.borrow_mut();
        let drawn = drawn.entry(id).or_default();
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
    present(id);
}

pub fn popup_show(id: i32, show: bool) {
    if !show {
        DRAWN.with(|drawn| {
            if let Some(drawn) = drawn.borrow_mut().get_mut(&id) {
                drawn.popup = None;
                drawn.popup_rect = None;
            }
        });
        present(id);
    }
}

/// The scale of the views that show the page or toolbar `id`.
fn scale_for(id: i32) -> f32 {
    VIEWS.with(|views| views.borrow().values().find(|view| view.part_of(id).is_some()).map_or(1.0, |view| view.scale))
}

pub fn popup_size(id: i32, rect: &Rect) {
    let scale = scale_for(id);
    let physical = Rect {
        x: (rect.x as f32 * scale).round() as i32,
        y: (rect.y as f32 * scale).round() as i32,
        width: (rect.width as f32 * scale).round() as i32,
        height: (rect.height as f32 * scale).round() as i32,
    };
    DRAWN.with(|drawn| drawn.borrow_mut().entry(id).or_default().popup_rect = Some(physical));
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

/// Copies the BGRA picture `from`, `size` wide and high, into the RGBA
/// `target`, `width` wide, with its corner at `at`. Only the rows from
/// `rows.0` up to `rows.1` and the columns inside `target` are drawn.
fn blit(target: &mut [u8], width: i32, rows: (i32, i32), from: &[u8], size: (i32, i32), at: (i32, i32)) {
    let height = (target.len() / 4) as i32 / width.max(1);
    let (first, last) = (rows.0.max(at.1).max(0), rows.1.min(at.1 + size.1).min(height));
    let (left, right) = (at.0.max(0), (at.0 + size.0).min(width));
    if left >= right {
        return;
    }
    let count = ((right - left) * 4) as usize;
    for y in first..last {
        let source = (((y - at.1) * size.0 + (left - at.0)) * 4) as usize;
        let to = ((y * width + left) * 4) as usize;
        swizzle(&from[source..source + count], &mut target[to..to + count]);
    }
}

fn present(id: i32) {
    present_where(|_, view| view.part_of(id).is_some());
}

/// Draws the latest frames of the views `wanted` picks into a free buffer
/// of each, and tells the host.
fn present_where(wanted: impl Fn(i64, &View) -> bool) {
    DRAWN.with(|drawn| {
        let drawn = drawn.borrow();
        let latest = |id: i32| drawn.get(&id).filter(|drawn| !drawn.view.is_empty());
        VIEWS.with(|views| {
            for (instance, view) in views.borrow_mut().iter_mut().filter(|(instance, view)| wanted(**instance, view)) {
                let page = latest(view.page);
                let bar = view.bar.and_then(latest);
                if page.is_some() || bar.is_some() {
                    draw_into(*instance, view, page, bar);
                }
            }
        });
    });
}

fn draw_into(instance: i64, view: &mut View, page: Option<&Drawn>, bar: Option<&Drawn>) {
    let (width, height) = (view.width.max(1), view.height.max(1));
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
    let top = view.bar_height();
    let Some(buffer) = view.buffers.iter_mut().find(|buffer| !buffer.busy) else {
        view.waiting = true;
        return;
    };
    let target = buffer.memory.bytes();
    target.fill(0);
    if let Some(bar) = bar {
        blit(target, width, (0, top), &bar.view, (bar.width, bar.height), (0, 0));
    }
    if let Some(page) = page {
        blit(target, width, (top, height), &page.view, (page.width, page.height), (0, top));
        if let Some((rect, pixels, popup_width, popup_height)) = &page.popup {
            blit(target, width, (top, height), pixels, (*popup_width, *popup_height), (rect.x, rect.y + top));
        }
    }
    if let Some((rect, pixels, popup_width, popup_height)) = bar.and_then(|bar| bar.popup.as_ref()) {
        blit(target, width, (0, height), pixels, (*popup_width, *popup_height), (rect.x, rect.y));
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

/// Sends one input message of the host to the page or toolbar `id`, whose
/// top is `top` physical pixels below the view's.
fn send_input(id: i32, top: i32, scale: f32, kind: &str, message: &Value) {
    let Some(host) = host_of(id) else { return };
    let mouse = || MouseEvent {
        x: (int(message, "x") as f32 / scale).round() as i32,
        y: ((int(message, "y") as i32 - top) as f32 / scale).round() as i32,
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

/// Where the page or toolbar `id` is shown: the view, the part, and the
/// part's top in physical pixels and scale.
struct Shown {
    instance: i64,
    part: Part,
    top: i32,
    scale: f32,
    /// The pointer is over the part.
    pointer: bool,
    /// The part takes the keys.
    keys: bool,
}

fn shown(id: i32) -> Vec<Shown> {
    VIEWS.with(|views| {
        views
            .borrow()
            .iter()
            .filter_map(|(instance, view)| {
                let part = view.part_of(id)?;
                Some(Shown {
                    instance: *instance,
                    part,
                    top: view.top(part),
                    scale: view.scale,
                    pointer: view.captured.or(view.hover) == Some(part),
                    keys: view.keys == part,
                })
            })
            .collect()
    })
}

pub fn cursor(id: i32, kind: CursorType) {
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
    DRAWN.with(|drawn| drawn.borrow_mut().entry(id).or_default().cursor = Some(shape));
    for shown in shown(id).into_iter().filter(|shown| shown.pointer) {
        send(json!({"type": "cursor", "instance": shown.instance, "shape": shape}));
    }
}

/// Shows the menu of the page or toolbar `id` at `at` (its view
/// coordinates) in the views that show it. False when none does: nobody
/// can choose from it.
pub fn context_menu(id: i32, at: (i32, i32), items: Vec<Value>) -> bool {
    let shown = shown(id);
    for shown in &shown {
        let x = (at.0 as f32 * shown.scale).round() as i32;
        let y = (at.1 as f32 * shown.scale).round() as i32 + shown.top;
        send(json!({"type": "context.menu", "instance": shown.instance, "x": x, "y": y, "items": items}));
    }
    !shown.is_empty()
}

pub fn status(page: i32, text: &str) {
    for shown in shown(page).into_iter().filter(|shown| shown.part == Part::Page) {
        send(json!({"type": "status", "instance": shown.instance, "text": text}));
    }
}

/// `ime.state` with the place of the text being typed, `rect` in the part's
/// physical pixels; CEF tells that text can be typed before it tells where,
/// so until it gives a place the message has no `rect`.
fn ime_state(instance: i64, enabled: bool, rect: [i32; 4], top: i32) -> Value {
    let mut message = json!({"type": "ime.state", "instance": instance, "enabled": enabled});
    if rect != [0; 4] {
        message["rect"] = json!([rect[0], rect[1] + top, rect[2], rect[3]]);
    }
    message
}

/// Tells the host where the text being typed is, for its IME window.
pub fn ime_bounds(id: i32, bounds: &[Rect]) {
    let Some(last) = bounds.last() else { return };
    let scale = scale_for(id);
    let rect = [
        (last.x as f32 * scale).round() as i32,
        (last.y as f32 * scale).round() as i32,
        (last.width.max(1) as f32 * scale).round() as i32,
        (last.height as f32 * scale).round() as i32,
    ];
    DRAWN.with(|drawn| {
        let mut drawn = drawn.borrow_mut();
        let drawn = drawn.entry(id).or_default();
        drawn.ime_rect = rect;
        drawn.ime_enabled = true;
    });
    for shown in shown(id).into_iter().filter(|shown| shown.keys) {
        send(ime_state(shown.instance, true, rect, shown.top));
    }
}

pub fn ime_enabled(id: i32, enabled: bool) {
    let rect = DRAWN.with(|drawn| {
        let mut drawn = drawn.borrow_mut();
        let drawn = drawn.entry(id).or_default();
        drawn.ime_enabled = enabled;
        drawn.ime_rect
    });
    for shown in shown(id).into_iter().filter(|shown| shown.keys) {
        send(ime_state(shown.instance, enabled, rect, shown.top));
    }
}

fn run_script(bar: i32, script: &str) {
    if let Some(frame) = ui::any_browser(bar).and_then(|browser| browser.main_frame()) {
        frame.execute_java_script(Some(&CefString::from(script)), None, 0);
    }
}

/// Tells the toolbars above `page` its address, whether it loads, and
/// whether it can go back and forward.
fn push_state(page: i32) {
    let Some(script) = NAV.with(|nav| {
        let nav = nav.borrow();
        let nav = nav.get(&page)?;
        Some(toolbar::state_script(&nav.url, nav.loading, nav.back, nav.forward))
    }) else {
        return;
    };
    let bars: Vec<i32> =
        VIEWS.with(|views| views.borrow().values().filter(|view| view.page == page).filter_map(|view| view.bar).collect());
    for bar in bars {
        run_script(bar, &script);
    }
}

fn send_titles(page: i32) {
    let Some(title) = NAV.with(|nav| nav.borrow().get(&page).map(|nav| nav.tab_title().to_string())) else { return };
    for shown in shown(page).into_iter().filter(|shown| shown.part == Part::Page) {
        send(json!({"type": "view.title", "instance": shown.instance, "title": title}));
    }
}

pub fn title_changed(page: i32, title: &str) {
    NAV.with(|nav| nav.borrow_mut().entry(page).or_default().title = title.to_string());
    send_titles(page);
}

pub fn address_changed(page: i32, url: &str) {
    NAV.with(|nav| nav.borrow_mut().entry(page).or_default().url = url.to_string());
    send_titles(page);
    push_state(page);
}

pub fn loading_changed(page: i32, loading: bool, back: bool, forward: bool) {
    NAV.with(|nav| {
        let mut nav = nav.borrow_mut();
        let nav = nav.entry(page).or_default();
        (nav.loading, nav.back, nav.forward) = (loading, back, forward);
    });
    push_state(page);
}

/// The toolbar `bar` has loaded: it is told the state of its page and the
/// host's theme.
pub fn bar_loaded(bar: i32) {
    let Some((page, theme)) = VIEWS.with(|views| {
        let views = views.borrow();
        let view = views.values().find(|view| view.bar == Some(bar))?;
        Some((view.page, toolbar::theme_script(&view.theme)))
    }) else {
        return;
    };
    run_script(bar, &theme);
    push_state(page);
}

/// What the person did in the toolbar `bar`: a JSON message from
/// `toolbar.html`.
pub fn bar_message(bar: i32, payload: &str) {
    let Ok(message) = serde_json::from_str::<Value>(payload) else { return };
    let Some((instance, page)) = VIEWS.with(|views| {
        views.borrow().iter().find(|(_, view)| view.bar == Some(bar)).map(|(instance, view)| (*instance, view.page))
    }) else {
        return;
    };
    let Some(browser) = ui::browser(page) else { return };
    match message.get("type").and_then(Value::as_str) {
        Some("back") => browser.go_back(),
        Some("forward") => browser.go_forward(),
        Some("reload") => browser.reload(),
        Some("stop") => browser.stop_load(),
        Some("go") => match crate::address::url(message.get("text").and_then(Value::as_str).unwrap_or("")) {
            Some(url) => {
                if let Some(frame) = browser.main_frame() {
                    frame.load_url(Some(&CefString::from(url.as_str())));
                }
                set_keys(instance, Part::Page);
            }
            None => push_state(page),
        },
        _ => {}
    }
}

/// Forgets a closed page or toolbar; its views show nothing more of it.
pub fn forget(id: i32) {
    DRAWN.with(|drawn| drawn.borrow_mut().remove(&id));
    NAV.with(|nav| nav.borrow_mut().remove(&id));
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

    #[test]
    fn the_pointer_goes_to_the_toolbar_above_its_height_and_to_the_page_below() {
        assert_eq!(part_at(0, 54), Part::Bar);
        assert_eq!(part_at(53, 54), Part::Bar);
        assert_eq!(part_at(54, 54), Part::Page);
        assert_eq!(part_at(0, 0), Part::Page);
        assert_eq!(toolbar::physical_height(1.5), 54);
        assert_eq!(toolbar::physical_height(1.0), toolbar::HEIGHT);
    }

    /// A 1-pixel-per-byte picture: each pixel is BGRA (n, 0, 0, 255).
    fn picture(values: &[u8]) -> Vec<u8> {
        values.iter().flat_map(|value| [*value, 0, 0, 255]).collect()
    }

    fn reds(target: &[u8]) -> Vec<u8> {
        target.chunks_exact(4).map(|pixel| pixel[2]).collect()
    }

    #[test]
    fn a_picture_is_put_at_its_place_and_cut_to_its_rows_and_the_target() {
        // A 3×3 target; a 2×2 picture at (2, 1) keeps only its left column.
        let mut target = vec![0u8; 3 * 3 * 4];
        blit(&mut target, 3, (0, 3), &picture(&[1, 2, 3, 4]), (2, 2), (2, 1));
        assert_eq!(reds(&target), [0, 0, 0, 0, 0, 1, 0, 0, 3]);

        // Below a toolbar of one row, a page drawn from the top loses its last row.
        let mut target = vec![0u8; 2 * 3 * 4];
        blit(&mut target, 2, (0, 1), &picture(&[9, 9, 9, 9]), (2, 2), (0, 0));
        blit(&mut target, 2, (1, 3), &picture(&[1, 2, 3, 4, 5, 6]), (2, 3), (0, 1));
        assert_eq!(reds(&target), [9, 9, 1, 2, 3, 4]);

        // A popup above the page's rows is not drawn over the toolbar.
        let mut target = vec![0u8; 2 * 2 * 4];
        blit(&mut target, 2, (1, 2), &picture(&[7, 7, 8, 8]), (2, 2), (0, 0));
        assert_eq!(reds(&target), [0, 0, 8, 8]);
    }
}
