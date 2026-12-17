use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct KnownPath {
    pub(super) comparable: String,
    pub(super) windows: bool,
}

impl KnownPath {
    pub(super) fn new(raw: &str) -> Option<Self> {
        let comparable = comparable(raw);
        if comparable.is_empty() || has_parent_segment(&comparable) {
            return None;
        }
        let windows = windows_path(&comparable);
        Some(Self {
            comparable,
            windows,
        })
    }
}

pub(super) fn file_url_fallback_label(src: &str) -> String {
    let cleaned = preprocess_whatwg_url(src);
    let tail = cleaned
        .get(5..)
        .unwrap_or_default()
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    let decoded = decode_uri_component(tail);
    decoded
        .split(['/', '\\'])
        .rfind(|segment| !segment.is_empty() && !matches!(*segment, "." | ".."))
        .unwrap_or_else(|| trim_whatwg_c0_space(src))
        .to_owned()
}

/// Agents write Markdown images of files on their machine (`C:/…/image.png`, `/tmp/…`, `./out.png`).
/// The renderer cannot load such paths directly; it can reuse a completed tool image already held
/// by the same session.
pub(crate) fn local_image_path(src: &str) -> Option<String> {
    let cleaned_url = preprocess_whatwg_url(src);
    if cleaned_url.is_empty()
        || cleaned_url.starts_with("//")
        || cleaned_url.starts_with('#')
        || starts_with_any_ascii_ci(
            &cleaned_url,
            &["http:", "https:", "data:", "blob:", "mailto:"],
        )
    {
        return None;
    }
    if cleaned_url
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        return parse_file_url(&cleaned_url);
    }
    if has_uri_scheme(&cleaned_url) && !has_windows_drive_prefix(&cleaned_url) {
        return None;
    }
    Some(normalize_path(trim_whatwg_c0_space(src)))
}

fn trim_whatwg_c0_space(value: &str) -> &str {
    value.trim_matches(|c: char| c <= '\u{0020}')
}

fn preprocess_whatwg_url(value: &str) -> Cow<'_, str> {
    let trimmed = trim_whatwg_c0_space(value);
    if trimmed.contains(['\t', '\r', '\n']) {
        Cow::Owned(
            trimmed
                .chars()
                .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
                .collect(),
        )
    } else {
        Cow::Borrowed(trimmed)
    }
}

fn parse_file_url(cleaned: &str) -> Option<String> {
    // Check double-dot segments independently on the WHATWG-preprocessed URL before URL parsing
    // collapses dot segments (including when later segments hold malformed `%ZZ` escapes).
    let raw_tail = cleaned
        .get(5..)?
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    if has_file_url_parent_segment(raw_tail) {
        return None;
    }
    let (host, raw_path) = codenomad_client::http::file_url_parts(cleaned)?;
    let path = decode_uri_component(&raw_path);
    if has_parent_segment(&path) {
        return None;
    }
    if let Some(host) = host {
        return Some(format!("//{host}{path}"));
    }
    Some(strip_leading_drive_slash(&path).into_owned())
}

fn has_file_url_parent_segment(raw_tail: &str) -> bool {
    let normalized = raw_tail.replace('\\', "/");
    normalized.split('/').any(|segment| {
        segment == ".."
            || segment.eq_ignore_ascii_case(".%2e")
            || segment.eq_ignore_ascii_case("%2e.")
            || segment.eq_ignore_ascii_case("%2e%2e")
            || decode_uri_component(segment) == ".."
    })
}

/// Whether a Markdown image source is a `file:` URL, whose path is already percent-decoded.
pub(crate) fn is_file_url(src: &str) -> bool {
    let cleaned = preprocess_whatwg_url(src);
    cleaned
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
}

pub(super) fn filename_label(local: &str) -> String {
    filename_label_for(local, cfg!(windows))
}

pub(super) fn filename_label_for(local: &str, windows_host: bool) -> String {
    let segment = if windows_host && !local.starts_with('/') {
        local
            .split(['/', '\\'])
            .rfind(|segment| !segment.is_empty())
    } else {
        local.split('/').rfind(|segment| !segment.is_empty())
    };
    segment.unwrap_or(local).to_owned()
}

fn starts_with_any_ascii_ci(value: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        value
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    })
}

fn has_uri_scheme(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.first().is_none_or(|b| !b.is_ascii_alphabetic()) {
        return false;
    }
    for &byte in &bytes[1..] {
        if byte == b':' {
            return true;
        }
        if !(byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')) {
            return false;
        }
    }
    false
}

fn has_windows_drive_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn strip_leading_drive_slash(path: &str) -> Cow<'_, str> {
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
        if bytes[2] == b':' && (bytes.len() == 3 || bytes[3] == b'/') {
            return Cow::Borrowed(&path[1..]);
        }
        if bytes[2] == b'|' && (bytes.len() == 3 || bytes[3] == b'/') {
            return Cow::Owned(format!("{}:{}", bytes[1] as char, &path[3..]));
        }
    }
    Cow::Borrowed(path)
}

fn is_windows_style_path(value: &str) -> bool {
    has_windows_drive_prefix(value) || value.starts_with("\\\\") || value.starts_with("//")
}

fn normalize_path(value: &str) -> String {
    if is_windows_style_path(value) {
        value.replace('\\', "/").trim_end_matches('/').to_owned()
    } else {
        value.trim_end_matches('/').to_owned()
    }
}

pub(super) fn comparable_relative_windows(value: &str) -> Option<String> {
    if value.starts_with('\\') {
        return None;
    }
    let replaced = value.replace('\\', "/");
    let mut out = String::with_capacity(replaced.len());
    let mut has_segment = false;
    for segment in replaced.trim_end_matches('/').split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        if has_segment {
            out.push('/');
        }
        has_segment = true;
        out.push_str(segment);
    }
    has_segment.then(|| out.to_lowercase())
}

pub(super) fn has_parent_segment(normalized: &str) -> bool {
    normalized.split('/').any(|segment| segment == "..")
}

pub(super) fn windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/')
        || value.starts_with("//")
}

pub(super) fn comparable(value: &str) -> String {
    let normalized = normalize_path(value);
    let unc = normalized.starts_with("//");
    let abs = !unc && normalized.starts_with('/');
    let rest = if unc {
        &normalized[2..]
    } else if abs {
        &normalized[1..]
    } else {
        normalized.as_str()
    };
    let mut out = String::with_capacity(normalized.len());
    if unc {
        out.push_str("//");
    } else if abs {
        out.push('/');
    }
    let mut has_segment = false;
    for segment in rest.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if has_segment {
            out.push('/');
        }
        has_segment = true;
        out.push_str(segment);
    }
    if !has_segment {
        return String::new();
    }
    if windows_path(&out) {
        out.to_lowercase()
    } else {
        out
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Exact `decodeURIComponent` behavior: returns the original string unchanged on malformed
/// percent-escapes or invalid UTF-8 sequences.
pub(super) fn decode_uri_component(value: &str) -> Cow<'_, str> {
    if !value.contains('%') {
        return Cow::Borrowed(value);
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(hi) = bytes.get(i + 1).copied().and_then(hex_value) else {
                return Cow::Borrowed(value);
            };
            let Some(lo) = bytes.get(i + 2).copied().and_then(hex_value) else {
                return Cow::Borrowed(value);
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    match String::from_utf8(out) {
        Ok(decoded) => Cow::Owned(decoded),
        Err(_) => Cow::Borrowed(value),
    }
}
