//! The toolbar drawn above each page of a view: back, forward, reload or
//! stop, and the address field. It is a page of its own (`toolbar.html`) in
//! a second off-screen browser, so that text and the IME work in the field
//! as in any page. It calls the binding [`BINDING`] with JSON; Rust tells it
//! the page's state and the host's theme by running its functions.

use base64::Engine as _;
use serde_json::{json, Value};

/// The toolbar's height in device-independent pixels.
pub const HEIGHT: i32 = 36;

/// The function the toolbar calls with a JSON message (`Runtime.addBinding`).
pub const BINDING: &str = "inocodeBar";

/// The toolbar's height in physical pixels at `scale`.
pub fn physical_height(scale: f32) -> i32 {
    (HEIGHT as f32 * scale).round() as i32
}

pub fn url() -> String {
    let page = base64::engine::general_purpose::STANDARD.encode(include_str!("toolbar.html"));
    format!("data:text/html;charset=utf-8;base64,{page}")
}

pub fn state_script(url: &str, loading: bool, back: bool, forward: bool) -> String {
    let state = json!({"url": url, "loading": loading, "back": back, "forward": forward});
    format!("window.inocodeState && inocodeState({state})")
}

pub fn theme_script(tokens: &Value) -> String {
    format!("window.inocodeTheme && inocodeTheme({tokens})")
}
