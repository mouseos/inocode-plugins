//! `inocode-cef`: the default browser of inocode. With `--mcp` it is an MCP
//! server on standard input and output that drives CEF pages drawn off
//! screen; CEF starts the same program again for its own processes.
//!
//! `--profile <folder>` is the browser's own profile, apart from the
//! person's everyday browser. DevTools is reached only from inside this
//! process: no remote debugging port is opened, and CEF reads no switches
//! from the command line.

mod address;
mod events;
mod frames;
mod input;
mod mcp;
mod shm;
mod sites;
mod snapshot;
mod toolbar;
mod tools;
mod ui;

use std::path::PathBuf;

use cef::*;

fn usage() -> ! {
    eprintln!("usage: inocode-cef --mcp --profile <folder>");
    std::process::exit(2);
}

fn main() {
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = args::Args::new();
    let code = execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    if code >= 0 {
        std::process::exit(code);
    }

    let mut mcp = false;
    let mut profile = None;
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "--mcp" => mcp = true,
            "--profile" => profile = words.next().map(PathBuf::from),
            _ => usage(),
        }
    }
    let (true, Some(profile)) = (mcp, profile) else { usage() };
    if let Err(error) = std::fs::create_dir_all(&profile) {
        eprintln!("cannot make the profile folder {}: {error}", profile.display());
        std::process::exit(1);
    }
    let profile = std::fs::canonicalize(&profile).unwrap_or(profile);
    let text = |path: PathBuf| CefString::from(path.to_string_lossy().trim_start_matches(r"\\?\"));

    let settings = Settings {
        no_sandbox: 1,
        windowless_rendering_enabled: 1,
        command_line_args_disabled: 1,
        remote_debugging_port: 0,
        root_cache_path: text(profile.clone()),
        cache_path: text(profile.join("Default")),
        log_file: text(profile.join("cef.log")),
        log_severity: LogSeverity::WARNING,
        persist_session_cookies: 1,
        locale: os_locale().map(|name| CefString::from(name.as_str())).unwrap_or_default(),
        ..Default::default()
    };
    let mut app = ui::app(home_page());
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        eprintln!(
            "CEF did not start; another inocode-cef may be using the profile {}",
            profile.display()
        );
        std::process::exit(1);
    }

    frames::connect();
    std::thread::spawn(|| {
        mcp::serve(tools::Tools);
        ui::exit();
    });
    run_message_loop();
    shutdown();
}

/// The setting `homePage`, which inocode passes as
/// `INOCODE_PLUGIN_OPTION_HOMEPAGE`; `about:blank` when it is empty or blocked.
fn home_page() -> String {
    std::env::var("INOCODE_PLUGIN_OPTION_HOMEPAGE")
        .ok()
        .filter(|page| !page.is_empty() && sites::blocked(page).is_none())
        .unwrap_or_else(|| "about:blank".to_string())
}

/// The CEF locale of the system's language, so that the menus, the
/// developer tools and the languages a page is asked for follow it: the
/// name of a `locales/<name>.pak` beside the program (`ja-JP`, else `ja`).
fn os_locale() -> Option<String> {
    let name = os_locale_name()?;
    let folder = std::env::current_exe().ok()?.parent()?.join("locales");
    let language = name.split('-').next()?.to_string();
    [name, language].into_iter().find(|name| folder.join(format!("{name}.pak")).is_file())
}

#[cfg(windows)]
fn os_locale_name() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buffer = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    (length > 1).then(|| String::from_utf16_lossy(&buffer[..length as usize - 1]))
}

#[cfg(not(windows))]
fn os_locale_name() -> Option<String> {
    let text = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))?;
    let name = text.split(['.', '@']).next()?.replace('_', "-");
    (name != "C" && name != "POSIX").then_some(name)
}
