//! The sites the person blocked: the setting `blockedHosts`, which inocode
//! passes as `INOCODE_PLUGIN_OPTION_BLOCKEDHOSTS` (a JSON array of host
//! names). A name blocks that host and every host under it; a leading
//! `*.` is the same.

use std::sync::OnceLock;

fn list() -> &'static [String] {
    static LIST: OnceLock<Vec<String>> = OnceLock::new();
    LIST.get_or_init(|| {
        let text = std::env::var("INOCODE_PLUGIN_OPTION_BLOCKEDHOSTS").unwrap_or_default();
        parse(&text)
    })
}

fn parse(text: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(text)
        .unwrap_or_default()
        .into_iter()
        .map(|host| normal(host.trim().trim_start_matches("*.")))
        .filter(|host| !host.is_empty())
        .collect()
}

fn normal(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// The host of a URL that names one (`scheme://host...`).
pub fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = match authority.strip_prefix('[') {
        Some(inner) => inner.split(']').next()?,
        None => authority.split(':').next()?,
    };
    Some(normal(host)).filter(|host| !host.is_empty())
}

fn matches(blocked: &[String], url: &str) -> Option<String> {
    let host = host(url)?;
    blocked
        .iter()
        .find(|name| host == **name || host.ends_with(&format!(".{name}")))
        .cloned()
}

/// The blocked name that `url` falls under, if any.
pub fn blocked(url: &str) -> Option<String> {
    matches(list(), url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_blocks_its_host_and_the_hosts_under_it() {
        let blocked = parse(r#"["Example.com", "*.ads.test", " "]"#);
        assert_eq!(blocked, ["example.com", "ads.test"]);
        assert!(matches(&blocked, "https://example.com/").is_some());
        assert!(matches(&blocked, "http://www.example.com:8080/a").is_some());
        assert!(matches(&blocked, "https://user@EXAMPLE.COM./x").is_some());
        assert!(matches(&blocked, "https://x.ads.test").is_some());
        assert!(matches(&blocked, "https://notexample.com/").is_none());
        assert!(matches(&blocked, "https://example.com.evil.test/").is_none());
        assert!(matches(&blocked, "about:blank").is_none());
        assert_eq!(host("http://[::1]:80/").as_deref(), Some("::1"));
    }
}
