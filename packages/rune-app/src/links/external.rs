//! Validated external opens for untrusted hrefs: only well-formed
//! `http`/`https`, `mailto:`, `tel:` and `sms:` destinations reach the system opener.

use rune::Tx;
use std::borrow::Cow;

/// Opens a validated external destination; returns whether it opened.
pub(crate) fn open_external(href: &str, tx: &mut Tx) -> bool {
    if let Some(url) = openable_http(href) {
        return tx.open_url(&url).is_ok();
    }
    // Rune checks the address itself, dialer codes included.
    href.trim().split_once(':').is_some_and(|(scheme, _)| {
        ["mailto", "tel", "sms"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
    }) && tx.open_url(href).is_ok()
}

/// The canonical URL an `http`/`https` href names, when it is safe to open.
pub(crate) fn openable_http(href: &str) -> Option<String> {
    let (url, host) = codenomad_client::http::external_http_url(href)?;
    let hostname = host
        .strip_prefix('[')
        .and_then(|rest| rest.split(']').next())
        .unwrap_or_else(|| host.split(':').next().unwrap_or(&host));
    if hostname.starts_with('.') || hostname.contains("..") {
        return None;
    }
    let url = external(&url).into_owned();
    (url.len() <= 8192 && valid_percent(url.as_bytes()) && !has_unsafe_uri_char(&url))
        .then_some(url)
}

fn has_unsafe_uri_char(url: &str) -> bool {
    url.chars().any(|c| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '\\' | '"' | '<' | '>' | '`' | '^' | '{' | '|' | '}')
    })
}

fn valid_percent(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (Some(&a), Some(&b)) = (bytes.get(i + 1), bytes.get(i + 2)) else {
                return false;
            };
            if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() || (a == b'0' && b == b'0') {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

fn external(url: &str) -> Cow<'_, str> {
    let trimmed = url.trim();
    let Some((scheme, rest)) = trimmed.split_once("://").filter(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) else {
        return Cow::Borrowed(trimmed);
    };
    let Some(tail) = rest.find(['/', '?', '#']) else {
        return Cow::Borrowed(trimmed);
    };
    let (host, path) = rest.split_at(tail);
    if !path.contains(['[', ']', '{', '}', '|', '^', '\\']) {
        return Cow::Borrowed(trimmed);
    }
    let mut encoded = String::with_capacity(trimmed.len() + 8);
    encoded.push_str(scheme);
    encoded.push_str("://");
    encoded.push_str(host);
    for ch in path.chars() {
        match ch {
            '[' => encoded.push_str("%5B"),
            ']' => encoded.push_str("%5D"),
            '{' => encoded.push_str("%7B"),
            '}' => encoded.push_str("%7D"),
            '|' => encoded.push_str("%7C"),
            '^' => encoded.push_str("%5E"),
            '\\' => encoded.push_str("%5C"),
            _ => encoded.push(ch),
        }
    }
    Cow::Owned(encoded)
}

#[cfg(test)]
#[test]
fn only_encode_brackets_after_authority() {
    assert_eq!(
        external("https://[::1]:8080/?filter[]=open"),
        "https://[::1]:8080/?filter%5B%5D=open"
    );
    assert_eq!(
        external(" https://[::1]:8080/?filter[]=open&q={id} "),
        "https://[::1]:8080/?filter%5B%5D=open&q=%7Bid%7D"
    );
    assert_eq!(
        external("https://example.org/?filter%5B%5D=open"),
        "https://example.org/?filter%5B%5D=open"
    );
    assert_eq!(
        openable_http(" http://127.0.0.1:8123/a b?q={id} ").as_deref(),
        Some("http://127.0.0.1:8123/a%20b?q=%7Bid%7D")
    );
    for rejected in [
        "http://alice:demo@localhost:8123/",
        "http://@localhost:8123/",
        "http:localhost:8123/",
        "http://127.0.0.1:8123/%ZZ",
        "http://127.0.0.1:8123/%00",
        "http://127.0.0.1:8123/ok\ncmd",
        "http://127.0.0.1:8123\\@evil.example/",
        "https://.example.com/",
        "https://a..b.com/",
    ] {
        assert!(openable_http(rejected).is_none(), "{rejected:?}");
    }
}
