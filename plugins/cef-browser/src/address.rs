//! What the address field opens for the text typed into it. Words that are
//! not an address are searched for with the setting `searchEngine`, which
//! inocode passes as `INOCODE_PLUGIN_OPTION_SEARCHENGINE`.

use std::sync::OnceLock;

/// The search engines: id, and the search page before the words.
const ENGINES: [(&str, &str); 4] = [
    ("google", "https://www.google.com/search?q="),
    ("yahoo-japan", "https://search.yahoo.co.jp/search?p="),
    ("bing", "https://www.bing.com/search?q="),
    ("duckduckgo", "https://duckduckgo.com/?q="),
];

fn engine() -> &'static str {
    static ENGINE: OnceLock<String> = OnceLock::new();
    ENGINE.get_or_init(|| std::env::var("INOCODE_PLUGIN_OPTION_SEARCHENGINE").unwrap_or_default())
}

/// The URL to open for `text`; None for an empty field.
pub fn url(text: &str) -> Option<String> {
    url_of(text, engine())
}

fn url_of(text: &str, engine: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        None
    } else if t.contains("://") || t.starts_with("about:") || t.starts_with("data:") {
        Some(t.into())
    } else if looks_like_host(t) {
        Some(format!("https://{t}"))
    } else {
        let page = ENGINES.iter().find(|(id, _)| *id == engine).unwrap_or(&ENGINES[0]).1;
        Some(format!("{page}{}", form_value(t)))
    }
}

/// `example.com`, `localhost:8080/a`, `[::1]`: no spaces, and a dot, a port or a bracket before the path.
fn looks_like_host(text: &str) -> bool {
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or("");
    host.starts_with('[')
        || host == "localhost"
        || host.starts_with("localhost:")
        || (host.contains('.') && !host.starts_with('.') && !host.ends_with('.'))
}

/// `words` as a form value: UTF-8, spaces as `+`.
fn form_value(words: &str) -> String {
    let mut out = String::new();
    for byte in words.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::url_of;

    #[test]
    fn a_bare_host_gets_https_and_an_empty_field_names_no_page() {
        assert_eq!(url_of("example.com", "google").as_deref(), Some("https://example.com"));
        assert_eq!(url_of(" http://a/b ", "google").as_deref(), Some("http://a/b"));
        assert_eq!(url_of("", "google"), None);
        assert_eq!(url_of("about:blank", "google").as_deref(), Some("about:blank"));
        assert_eq!(url_of("localhost:8080/a", "google").as_deref(), Some("https://localhost:8080/a"));
    }

    #[test]
    fn words_that_are_not_an_address_are_searched_with_the_chosen_engine() {
        assert_eq!(url_of("rust cef", "google").as_deref(), Some("https://www.google.com/search?q=rust+cef"));
        assert_eq!(
            url_of("天気", "yahoo-japan").as_deref(),
            Some("https://search.yahoo.co.jp/search?p=%E5%A4%A9%E6%B0%97")
        );
        assert_eq!(url_of("a&b=c", "bing").as_deref(), Some("https://www.bing.com/search?q=a%26b%3Dc"));
        assert_eq!(url_of("example", "duckduckgo").as_deref(), Some("https://duckduckgo.com/?q=example"));
        assert_eq!(
            url_of("example.com is", "unknown").as_deref(),
            Some("https://www.google.com/search?q=example.com+is")
        );
    }
}
