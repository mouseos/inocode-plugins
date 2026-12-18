//! Everything that runs on CEF's UI thread: the browsers, their handlers and
//! the DevTools observer. CEF objects stay on that thread; other threads
//! reach them only through [`run`], and share plain data through [`STATE`].

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use cef::*;
use serde_json::Value;

use crate::sites;

/// The size a page is drawn at until `resize_page` changes it.
pub const DEFAULT_SIZE: (i32, i32) = (1280, 800);

/// A JavaScript dialog the page opened and waits on.
pub struct Dialog {
    pub kind: &'static str,
    pub message: String,
    pub default_prompt: String,
}

/// What other threads may read and change of one page.
pub struct Page {
    /// The size CEF draws the page at, in device-independent pixels.
    pub size: (i32, i32),
    /// Physical pixels per device-independent pixel, from the view that
    /// shows the page.
    pub scale: f32,
    pub loading: bool,
    /// Counts the loads of the top frame that started or failed, so that a
    /// caller can wait for the load its own navigation started.
    pub loads: u64,
    pub dialog: Option<Dialog>,
    pub console: Vec<Value>,
    pub network: Vec<Value>,
    pub network_ids: HashMap<String, usize>,
    /// The id of the page's top frame, once DevTools named it.
    pub top_frame: Option<String>,
}

pub struct State {
    pub pages: Mutex<BTreeMap<i32, Page>>,
    pub changed: Condvar,
    pub selected: Mutex<Option<i32>>,
    pending: Mutex<HashMap<i32, mpsc::Sender<Result<Value, Value>>>>,
    next_id: AtomicI32,
    exiting: AtomicBool,
    ready: (Mutex<bool>, Condvar),
}

pub static STATE: std::sync::LazyLock<State> = std::sync::LazyLock::new(|| State {
    pages: Mutex::new(BTreeMap::new()),
    changed: Condvar::new(),
    selected: Mutex::new(None),
    pending: Mutex::new(HashMap::new()),
    next_id: AtomicI32::new(1_000_000),
    exiting: AtomicBool::new(false),
    ready: (Mutex::new(false), Condvar::new()),
});

thread_local! {
    static BROWSERS: RefCell<BTreeMap<i32, Browser>> = const { RefCell::new(BTreeMap::new()) };
    static REGISTRATIONS: RefCell<HashMap<i32, Registration>> = RefCell::new(HashMap::new());
    static DIALOGS: RefCell<HashMap<i32, JsdialogCallback>> = RefCell::new(HashMap::new());
    static MENUS: RefCell<HashMap<i32, RunContextMenuCallback>> = RefCell::new(HashMap::new());
}

/// The item CEF's menu gets for the developer tools.
const DEVTOOLS: i32 = sys::cef_menu_id_t::MENU_ID_USER_FIRST as i32;

pub type Job = Box<dyn FnOnce() + Send>;

wrap_task! {
    struct UiJob {
        job: Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            if let Some(job) = self.job.lock().expect("job lock").take() {
                job();
            }
        }
    }
}

pub fn post(job: Job) {
    let mut task = UiJob::new(Arc::new(Mutex::new(Some(job))));
    post_task(ThreadId::UI, Some(&mut task));
}

/// Runs `job` on the UI thread and waits for its answer.
pub fn run<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (sender, receiver) = mpsc::channel();
    post(Box::new(move || {
        let _ = sender.send(job());
    }));
    receiver
        .recv_timeout(Duration::from_secs(30))
        .map_err(|_| "the browser did not answer in 30 seconds".to_string())
}

/// Waits until CEF has made its first page, or 30 seconds.
pub fn wait_ready() -> Result<(), String> {
    let (lock, signal) = &STATE.ready;
    let ready = lock.lock().expect("ready lock");
    let (ready, _) = signal
        .wait_timeout_while(ready, Duration::from_secs(30), |ready| !*ready)
        .expect("ready lock");
    match *ready {
        true => Ok(()),
        false => Err("the browser did not start in 30 seconds".into()),
    }
}

fn text(value: &CefStringUserfree) -> String {
    CefString::from(value).to_string()
}

fn id_of(browser: Option<&mut Browser>) -> Option<i32> {
    browser.map(|browser| browser.identifier())
}

/// The URL and title of a page, read on the UI thread.
pub fn address(page: i32) -> Option<String> {
    let browser = BROWSERS.with(|browsers| browsers.borrow().get(&page).cloned())?;
    Some(text(&browser.main_frame()?.url()))
}

/// Sends a DevTools message to a page; the answer comes back through
/// [`Observer`].
pub fn devtools(page: i32, method: &str, params: Value) -> Result<Value, String> {
    let id = STATE.next_id.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = mpsc::channel();
    STATE.pending.lock().expect("pending lock").insert(id, sender);
    let message = serde_json::json!({"id": id, "method": method, "params": params}).to_string();
    let sent = run(move || {
        let host = BROWSERS.with(|browsers| browsers.borrow().get(&page).and_then(|browser| browser.host()));
        host.map(|host| host.send_dev_tools_message(Some(message.as_bytes())) == 1)
    })?;
    match sent {
        Some(true) => {}
        found => {
            STATE.pending.lock().expect("pending lock").remove(&id);
            return Err(match found {
                None => format!("no page {page}"),
                _ => format!("the browser refused {method}"),
            });
        }
    }
    // A JavaScript dialog holds the page until it is answered, and with it
    // the answer to an input or a script that opened it: the wait ends
    // when one opens, and the caller tells of the dialog.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let answer = loop {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < deadline => {
                let dialog = STATE
                    .pages
                    .lock()
                    .expect("pages lock")
                    .get(&page)
                    .is_some_and(|page| page.dialog.is_some());
                if dialog {
                    break Ok(Ok(Value::Null));
                }
            }
            other => break other,
        }
    };
    STATE.pending.lock().expect("pending lock").remove(&id);
    match answer {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(error)) => Err(format!(
            "{method} failed: {}",
            error.get("message").and_then(Value::as_str).unwrap_or("unknown error")
        )),
        Err(_) => Err(format!("{method} got no answer in 30 seconds")),
    }
}

/// Sends a DevTools message whose answer nobody waits for, on the UI thread.
fn devtools_now(browser: &Browser, method: &str, params: Value) {
    let id = STATE.next_id.fetch_add(1, Ordering::Relaxed);
    let message = serde_json::json!({"id": id, "method": method, "params": params}).to_string();
    if let Some(host) = browser.host() {
        host.send_dev_tools_message(Some(message.as_bytes()));
    }
}

wrap_dev_tools_message_observer! {
    struct Observer;

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            let value = result
                .and_then(|bytes| serde_json::from_slice(bytes).ok())
                .unwrap_or(Value::Null);
            if let Some(sender) = STATE.pending.lock().expect("pending lock").remove(&message_id) {
                let _ = sender.send(match success {
                    1 => Ok(value),
                    _ => Err(value),
                });
            }
        }

        fn on_dev_tools_event(
            &self,
            browser: Option<&mut Browser>,
            method: Option<&CefString>,
            params: Option<&[u8]>,
        ) {
            let (Some(page), Some(method)) = (id_of(browser), method) else {
                return;
            };
            let params: Value = params
                .and_then(|bytes| serde_json::from_slice(bytes).ok())
                .unwrap_or(Value::Null);
            crate::events::record(page, &method.to_string(), params);
        }
    }
}

wrap_render_handler! {
    struct Render;

    impl RenderHandler {
        fn view_rect(&self, browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            let size = id_of(browser)
                .and_then(|page| STATE.pages.lock().expect("pages lock").get(&page).map(|page| page.size))
                .unwrap_or(DEFAULT_SIZE);
            if let Some(rect) = rect {
                rect.x = 0;
                rect.y = 0;
                rect.width = size.0;
                rect.height = size.1;
            }
        }

        fn screen_info(
            &self,
            browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> ::std::os::raw::c_int {
            let (Some(page), Some(info)) = (id_of(browser), screen_info) else { return 0 };
            let (scale, size) = STATE
                .pages
                .lock()
                .expect("pages lock")
                .get(&page)
                .map_or((1.0, DEFAULT_SIZE), |page| (page.scale, page.size));
            let rect = Rect { x: 0, y: 0, width: size.0, height: size.1 };
            info.device_scale_factor = scale;
            info.depth = 32;
            info.depth_per_component = 8;
            info.rect = rect.clone();
            info.available_rect = rect;
            1
        }

        fn on_paint(
            &self,
            browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            if let Some(page) = id_of(browser) {
                crate::frames::paint(page, type_, buffer, width, height);
            }
        }

        fn on_popup_show(&self, browser: Option<&mut Browser>, show: ::std::os::raw::c_int) {
            if let Some(page) = id_of(browser) {
                crate::frames::popup_show(page, show == 1);
            }
        }

        fn on_popup_size(&self, browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let (Some(page), Some(rect)) = (id_of(browser), rect) {
                crate::frames::popup_size(page, rect);
            }
        }

        fn on_ime_composition_range_changed(
            &self,
            browser: Option<&mut Browser>,
            _selected_range: Option<&Range>,
            character_bounds: Option<&[Rect]>,
        ) {
            if let (Some(page), Some(bounds)) = (id_of(browser), character_bounds) {
                crate::frames::ime_bounds(page, bounds);
            }
        }

        fn on_virtual_keyboard_requested(&self, browser: Option<&mut Browser>, input_mode: TextInputMode) {
            if let Some(page) = id_of(browser) {
                crate::frames::ime_enabled(page, input_mode != TextInputMode::NONE);
            }
        }
    }
}

wrap_life_span_handler! {
    struct LifeSpan;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // A page that opens a window gets a new page of its own instead,
            // drawn off screen like every other.
            if let Some(url) = target_url.map(|url| url.to_string()) {
                if sites::blocked(&url).is_none() {
                    post(Box::new(move || {
                        create(&url);
                    }));
                }
            }
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else { return };
            let page = browser.identifier();
            let mut observer = Observer::new();
            if let Some(registration) = browser
                .host()
                .and_then(|host| host.add_dev_tools_message_observer(Some(&mut observer)))
            {
                REGISTRATIONS.with(|all| all.borrow_mut().insert(page, registration));
            }
            for method in ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"] {
                devtools_now(browser, method, serde_json::json!({}));
            }
            BROWSERS.with(|all| all.borrow_mut().insert(page, browser.clone()));
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let Some(page) = id_of(browser) else { return };
            BROWSERS.with(|all| all.borrow_mut().remove(&page));
            REGISTRATIONS.with(|all| all.borrow_mut().remove(&page));
            DIALOGS.with(|all| all.borrow_mut().remove(&page));
            MENUS.with(|all| all.borrow_mut().remove(&page));
            crate::frames::forget(page);
            let empty = {
                let mut pages = STATE.pages.lock().expect("pages lock");
                pages.remove(&page);
                pages.is_empty()
            };
            let mut selected = STATE.selected.lock().expect("selected lock");
            if *selected == Some(page) {
                *selected = STATE.pages.lock().expect("pages lock").keys().next().copied();
            }
            STATE.changed.notify_all();
            if empty && STATE.exiting.load(Ordering::SeqCst) {
                quit_message_loop();
            }
        }
    }
}

wrap_request_handler! {
    struct Requests;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            _is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let url = request.map(|request| text(&request.url())).unwrap_or_default();
            match sites::blocked(&url) {
                Some(_) => 1,
                None => 0,
            }
        }
    }
}

/// Counts a load of the top frame that started or failed to start.
fn count_load(browser: Option<&mut Browser>, frame: Option<&mut Frame>) {
    if frame.is_none_or(|frame| frame.is_main() != 1) {
        return;
    }
    let Some(page) = id_of(browser) else { return };
    if let Some(page) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
        page.loads += 1;
    }
    STATE.changed.notify_all();
}

wrap_load_handler! {
    struct Loads;

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            _can_go_back: ::std::os::raw::c_int,
            _can_go_forward: ::std::os::raw::c_int,
        ) {
            let Some(page) = id_of(browser) else { return };
            if let Some(page) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
                page.loading = is_loading == 1;
            }
            STATE.changed.notify_all();
        }

        fn on_load_start(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            count_load(browser, frame);
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _error_code: Errorcode,
            _error_text: Option<&CefString>,
            _failed_url: Option<&CefString>,
        ) {
            count_load(browser, frame);
        }
    }
}

wrap_jsdialog_handler! {
    struct Dialogs;

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            _suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let kind = match dialog_type {
                JsdialogType::CONFIRM => "confirm",
                JsdialogType::PROMPT => "prompt",
                _ => "alert",
            };
            hold_dialog(browser, kind, message_text, default_prompt_text, callback)
        }

        fn on_before_unload_dialog(
            &self,
            browser: Option<&mut Browser>,
            message_text: Option<&CefString>,
            _is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            hold_dialog(browser, "beforeunload", message_text, None, callback)
        }
    }
}

/// Keeps a dialog open until `handle_dialog` answers it.
fn hold_dialog(
    browser: Option<&mut Browser>,
    kind: &'static str,
    message: Option<&CefString>,
    default_prompt: Option<&CefString>,
    callback: Option<&mut JsdialogCallback>,
) -> ::std::os::raw::c_int {
    let (Some(page), Some(callback)) = (id_of(browser), callback) else {
        return 0;
    };
    DIALOGS.with(|all| all.borrow_mut().insert(page, callback.clone()));
    if let Some(page) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
        page.dialog = Some(Dialog {
            kind,
            message: message.map(|text| text.to_string()).unwrap_or_default(),
            default_prompt: default_prompt.map(|text| text.to_string()).unwrap_or_default(),
        });
    }
    STATE.changed.notify_all();
    1
}

/// Answers the open dialog of `page`, on the UI thread.
pub fn answer_dialog(page: i32, accept: bool, input: Option<String>) -> Result<(), String> {
    run(move || {
        let callback = DIALOGS.with(|all| all.borrow_mut().remove(&page));
        let Some(callback) = callback else {
            return Err("no dialog is open on this page".to_string());
        };
        let input = input.map(|input| CefString::from(input.as_str()));
        callback.cont(accept as _, input.as_ref());
        if let Some(page) = STATE.pages.lock().expect("pages lock").get_mut(&page) {
            page.dialog = None;
        }
        Ok(())
    })?
}

wrap_display_handler! {
    struct Display;

    impl DisplayHandler {
        fn on_status_message(&self, browser: Option<&mut Browser>, value: Option<&CefString>) {
            if let Some(page) = id_of(browser) {
                crate::frames::status(page, &value.map(|value| value.to_string()).unwrap_or_default());
            }
        }

        fn on_cursor_change(
            &self,
            browser: Option<&mut Browser>,
            _cursor: sys::cef_cursor_handle_t,
            type_: CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> ::std::os::raw::c_int {
            if let Some(page) = id_of(browser) {
                crate::frames::cursor(page, type_);
            }
            1
        }
    }
}

/// A menu label without its keyboard accelerator (`&B`, `(&B)`).
fn plain_label(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '(' && chars.peek() == Some(&'&') {
            for c in chars.by_ref() {
                if c == ')' {
                    break;
                }
            }
        } else if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

wrap_context_menu_handler! {
    struct Menus;

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                if model.count() > 0 {
                    model.add_separator();
                }
                model.add_item(DEVTOOLS, Some(&CefString::from("検証")));
            }
        }

        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> ::std::os::raw::c_int {
            let (Some(page), Some(model), Some(callback)) = (id_of(browser), model, callback) else {
                return 0;
            };
            let mut items = Vec::new();
            for index in 0..model.count() {
                let kind = model.type_at(index);
                if kind == MenuItemType::SEPARATOR {
                    if items.last().is_some_and(|item: &Value| item.get("separator").is_none()) {
                        items.push(serde_json::json!({"separator": true}));
                    }
                } else if kind == MenuItemType::COMMAND || kind == MenuItemType::CHECK || kind == MenuItemType::RADIO {
                    if model.is_visible_at(index) != 1 {
                        continue;
                    }
                    items.push(serde_json::json!({
                        "command": model.command_id_at(index),
                        "label": plain_label(&text(&model.label_at(index))),
                        "enabled": model.is_enabled_at(index) == 1,
                    }));
                }
            }
            let at = params.map_or((0, 0), |params| (params.xcoord(), params.ycoord()));
            if crate::frames::context_menu(page, at, items) {
                MENUS.with(|all| all.borrow_mut().insert(page, callback.clone()));
            } else {
                callback.cancel();
            }
            1
        }

        fn on_context_menu_command(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            command_id: ::std::os::raw::c_int,
            _event_flags: EventFlags,
        ) -> ::std::os::raw::c_int {
            if command_id != DEVTOOLS {
                return 0;
            }
            if let Some(page) = id_of(browser) {
                let at = params.map(|params| Point { x: params.xcoord(), y: params.ycoord() });
                show_devtools(page, at);
            }
            1
        }
    }
}

/// Runs the item the person chose in the menu of `page`, or none; on the UI thread.
pub fn menu_answer(page: i32, command: Option<i32>) {
    let Some(callback) = MENUS.with(|all| all.borrow_mut().remove(&page)) else { return };
    match command {
        Some(command) => callback.cont(command, EventFlags::default()),
        None => callback.cancel(),
    }
}

wrap_client! {
    struct DevToolsClient;

    impl Client {}
}

/// Opens the developer tools of `page` in a window of their own, inspecting
/// the element at `at` (view coordinates) when given; on the UI thread.
pub fn show_devtools(page: i32, at: Option<Point>) {
    let Some(host) = browser(page).and_then(|browser| browser.host()) else { return };
    #[cfg(windows)]
    let window = WindowInfo::default().set_as_popup(Default::default(), "開発者ツール");
    #[cfg(not(windows))]
    let window = WindowInfo::default();
    let mut client = DevToolsClient::new();
    host.show_dev_tools(Some(&window), Some(&mut client), Some(&BrowserSettings::default()), at.as_ref());
}

wrap_delete_cookies_callback! {
    struct CookiesDeleted {
        instance: i64,
    }

    impl DeleteCookiesCallback {
        fn on_complete(&self, num_deleted: ::std::os::raw::c_int) {
            crate::frames::data_cleared(self.instance, num_deleted);
        }
    }
}

/// Deletes every cookie and empties the cache of every page; `instance`
/// is told when the cookies are gone. On the UI thread.
pub fn clear_browsing_data(instance: i64) {
    let browsers: Vec<Browser> = BROWSERS.with(|all| all.borrow().values().cloned().collect());
    for browser in &browsers {
        devtools_now(browser, "Network.clearBrowserCache", serde_json::json!({}));
    }
    let mut done = CookiesDeleted::new(instance);
    let deleted = cookie_manager_get_global_manager(None)
        .map(|cookies| cookies.delete_cookies(None, None, Some(&mut done)) == 1);
    if deleted != Some(true) {
        crate::frames::data_cleared(instance, -1);
    }
}

wrap_client! {
    struct PageClient {
        display: DisplayHandler,
        render: RenderHandler,
        life_span: LifeSpanHandler,
        requests: RequestHandler,
        loads: LoadHandler,
        dialogs: JsdialogHandler,
        menus: ContextMenuHandler,
    }

    impl Client {
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(self.menus.clone())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(self.display.clone())
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render.clone())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.life_span.clone())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(self.requests.clone())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(self.loads.clone())
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(self.dialogs.clone())
        }
    }
}

/// Makes a page off screen; on the UI thread. Returns its id.
pub fn create(url: &str) -> Option<i32> {
    let mut client = PageClient::new(
        Display::new(),
        Render::new(),
        LifeSpan::new(),
        Requests::new(),
        Loads::new(),
        Dialogs::new(),
        Menus::new(),
    );
    let window = WindowInfo {
        windowless_rendering_enabled: 1,
        ..Default::default()
    };
    let settings = BrowserSettings {
        windowless_frame_rate: 30,
        ..Default::default()
    };
    let browser = browser_host_create_browser_sync(
        Some(&window),
        Some(&mut client),
        Some(&CefString::from(url)),
        Some(&settings),
        None,
        None,
    )?;
    let page = browser.identifier();
    STATE.pages.lock().expect("pages lock").entry(page).or_insert(Page {
        size: DEFAULT_SIZE,
        scale: 1.0,
        loading: true,
        loads: 0,
        dialog: None,
        console: Vec::new(),
        network: Vec::new(),
        network_ids: HashMap::new(),
        top_frame: None,
    });
    STATE.selected.lock().expect("selected lock").get_or_insert(page);
    STATE.changed.notify_all();
    Some(page)
}

/// The browser of `page`; on the UI thread.
pub fn browser(page: i32) -> Option<Browser> {
    BROWSERS.with(|browsers| browsers.borrow().get(&page).cloned())
}

/// Runs `job` with the browser of `page`, on the UI thread.
pub fn with_browser<T: Send + 'static>(
    page: i32,
    job: impl FnOnce(&Browser) -> T + Send + 'static,
) -> Result<T, String> {
    // The browser is taken out of the map before `job` runs: closing it
    // calls back into code that changes the map.
    run(move || {
        let browser = BROWSERS.with(|browsers| browsers.borrow().get(&page).cloned());
        browser.map(|browser| job(&browser))
    })?
    .ok_or_else(|| format!("no page {page}"))
}

/// Closes every page and then leaves the message loop.
pub fn exit() {
    STATE.exiting.store(true, Ordering::SeqCst);
    post(Box::new(|| {
        let browsers: Vec<Browser> = BROWSERS.with(|all| all.borrow().values().cloned().collect());
        if browsers.is_empty() {
            quit_message_loop();
        }
        for browser in browsers {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        }
    }));
}

wrap_browser_process_handler! {
    struct Process {
        home: String,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            create(&self.home);
            let (lock, signal) = &STATE.ready;
            *lock.lock().expect("ready lock") = true;
            signal.notify_all();
        }
    }
}

wrap_app! {
    pub struct BrowserApp {
        process: BrowserProcessHandler,
    }

    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(self.process.clone())
        }
    }
}

pub fn app(home: String) -> App {
    BrowserApp::new(Process::new(home))
}
