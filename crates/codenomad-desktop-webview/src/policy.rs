//! Navigation, popup, download and SideCar URL security policies aligned with Tauri.

/// Strict credential-free HTTP(S) check for user/host-initiated navigations.
pub fn is_allowed_navigation_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.contains(char::is_control) {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    !authority.is_empty() && !authority.contains('@')
}

/// Site-initiated navigation policy matching Tauri's `embedded_view::site_url_allowed`.
pub fn site_url_allowed(raw: &str, origin: Option<&str>) -> bool {
    if is_allowed_navigation_url(raw) || raw == "about:blank" {
        return true;
    }
    if let Some(inner) = raw.strip_prefix("blob:")
        && is_allowed_navigation_url(inner)
        && let Some(expected) = origin
    {
        return extract_origin(inner).as_deref() == Some(expected);
    }
    false
}

fn strip_ascii_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.as_bytes().get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix.as_bytes()) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

/// True when `raw` begins with the ASCII `data:` scheme (safe on arbitrary UTF-8 input).
pub(crate) fn is_data_url(raw: &str) -> bool {
    strip_ascii_prefix(raw, "data:").is_some()
}

/// Download URL policy matching Tauri's `embedded_view/browser.rs::download`: credential-free
/// HTTP(S), same-origin `blob:`, and `data:` URLs only.
pub fn download_url_allowed(raw: &str, origin: Option<&str>) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_control) {
        return false;
    }
    if is_allowed_navigation_url(trimmed) {
        return true;
    }
    if is_data_url(trimmed) {
        return true;
    }
    if let Some(inner) = strip_ascii_prefix(trimmed, "blob:")
        && is_allowed_navigation_url(inner)
        && let Some(expected) = origin
    {
        return extract_origin(inner).as_deref() == Some(expected);
    }
    false
}

/// True when `raw` points to a capability-bearing `/previews/` route that must never escape to the
/// system browser via `NewWindowRequested` (Android).
pub fn is_private_preview_url(raw: &str) -> bool {
    let Some((_, rest)) = raw.trim().split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let path = &rest[authority_end..];
    path == "/previews" || path.starts_with("/previews/")
}

/// SideCar navigation guard: keeps top-level navigations locked to the owning server origin and
/// exact `/sidecars/<id>` prefix boundary. An empty prefix allows the whole origin, `127.0.0.1`,
/// also under the name `localhost`, where some tools redirect.
pub fn sidecar_url_allowed(raw: &str, allowed_origin: &str, allowed_prefix: &str) -> bool {
    if raw == "about:blank" {
        return true;
    }
    if !is_allowed_navigation_url(raw) {
        return false;
    }
    // Both sides: a view rebuilt after such a redirect starts from `localhost`.
    let same_host = |origin: &str| match origin.strip_prefix("http://localhost:") {
        Some(port) if allowed_prefix.is_empty() => format!("http://127.0.0.1:{port}"),
        _ => origin.to_owned(),
    };
    if extract_origin(raw).map(|origin| same_host(&origin)) != Some(same_host(allowed_origin)) {
        return false;
    }
    let Some((_, rest)) = raw.trim().split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let path_and_more = &rest[authority_end..];
    let path_end = path_and_more
        .find(['?', '#'])
        .unwrap_or(path_and_more.len());
    let raw_path = &path_and_more[..path_end];
    if raw_path.contains('\\') {
        return false;
    }
    let mut segments: Vec<&str> = Vec::new();
    for seg in raw_path.split('/') {
        if seg.is_empty() || seg == "." || seg.eq_ignore_ascii_case("%2e") {
            continue;
        }
        if seg == ".."
            || seg.eq_ignore_ascii_case("%2e%2e")
            || seg.eq_ignore_ascii_case(".%2e")
            || seg.eq_ignore_ascii_case("%2e.")
        {
            segments.pop();
            continue;
        }
        segments.push(seg);
    }
    let normalized = format!("/{}", segments.join("/"));
    let prefix = allowed_prefix.trim_end_matches('/');
    normalized == prefix
        || normalized
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub fn extract_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
}

/// The origin a popup's bar names for `url`: `logical_origin` for a page under the relay's
/// `relay_prefix`, else the page's own, empty without an HTTP(S) one. Android applies the same
/// rule in `WebViewHost.popupDisplayOrigin`.
pub fn popup_display_origin(
    url: &str,
    relay_prefix: Option<&str>,
    logical_origin: Option<&str>,
) -> String {
    if let (Some(prefix), Some(origin)) = (relay_prefix, logical_origin)
        && url
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    {
        return origin.to_owned();
    }
    extract_origin(url.strip_prefix("blob:").unwrap_or(url))
        .filter(|origin| origin.starts_with("http://") || origin.starts_with("https://"))
        .unwrap_or_default()
}

/// A download's file in `dir`: the page's suggested name reduced to one safe file name, made
/// unique with ` (n)` before its extension so no existing file is overwritten. `None` once 999
/// copies exist.
pub fn download_destination(dir: &std::path::Path, suggested: &str) -> Option<std::path::PathBuf> {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
        .collect();
    name = name
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_owned();
    if name.is_empty() {
        name = "download".to_owned();
    }
    let (mut stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 => (name[..i].to_owned(), name[i..].to_owned()),
        _ => (name.clone(), String::new()),
    };
    // Shorten the stem, keeping the extension.
    while stem.len() + ext.len() > 200 {
        stem.pop();
    }
    // Only a missing entry is free: a dangling link or an unreadable entry is taken.
    (0..1000)
        .map(|n| {
            if n == 0 {
                format!("{stem}{ext}")
            } else {
                format!("{stem} ({n}){ext}")
            }
        })
        .map(|candidate| dir.join(candidate))
        .find(|path| {
            std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_destination_keeps_one_safe_name_and_never_overwrites() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cn-download-{}-{nanos}", std::process::id()));
        // A fresh directory this test owns: creation fails if it already exists.
        std::fs::create_dir(&dir).unwrap();
        let name = |s: &str| {
            download_destination(&dir, s)
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(name("../../etc/report.csv"), "report.csv");
        assert_eq!(name("C:\\Users\\x\\a:b?.txt"), "ab.txt");
        assert_eq!(name("  .hidden.  "), "hidden");
        assert_eq!(name(""), "download");
        std::fs::write(dir.join("report.csv"), b"x").unwrap();
        assert_eq!(name("report.csv"), "report (1).csv");
        std::fs::write(dir.join("report (1).csv"), b"x").unwrap();
        assert_eq!(name("report.csv"), "report (2).csv");
        let long = format!("{}.pdf", "a".repeat(300));
        assert!(name(&long).ends_with(".pdf") && name(&long).len() <= 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_popup_bar_names_the_project_only_under_the_exact_relay_prefix() {
        let relay = "http://127.0.0.1:40703/previews/tok";
        let project = "http://127.0.0.1:63229";
        let shown = |url: &str| popup_display_origin(url, Some(relay), Some(project));
        for tail in ["", "/", "/a/b", "?q=1", "#top"] {
            assert_eq!(shown(&format!("{relay}{tail}")), project, "{tail:?}");
        }
        // The relay's host alone, or a longer token, is not the project.
        for url in [
            "http://127.0.0.1:40703/other",
            "http://127.0.0.1:40703/previews/other-token/",
            "http://127.0.0.1:40703/previews/tok2",
        ] {
            assert_eq!(shown(url), "http://127.0.0.1:40703", "{url}");
        }
        assert_eq!(
            shown("https://auth.example.com/login"),
            "https://auth.example.com"
        );
        assert_eq!(
            shown("blob:https://auth.example.com/1f2e"),
            "https://auth.example.com"
        );
        for url in ["about:blank", "", "data:text/html,x", "file://host/x"] {
            assert_eq!(shown(url), "", "{url:?}");
        }
        assert_eq!(
            popup_display_origin(&format!("{relay}/a"), None, None),
            "http://127.0.0.1:40703"
        );
    }

    #[test]
    fn navigation_policy_blocks_credentials_and_unsafe_schemes() {
        assert!(is_allowed_navigation_url("http://localhost:3000/app"));
        assert!(is_allowed_navigation_url("https://staging.example.com/"));
        assert!(!is_allowed_navigation_url("file:///C:/Windows/win.ini"));
        assert!(!is_allowed_navigation_url("file:///etc/passwd"));
        assert!(!is_allowed_navigation_url("javascript:alert(1)"));
        assert!(!is_allowed_navigation_url("https://user:pass@example.com/"));

        assert!(site_url_allowed("about:blank", None));
        assert!(site_url_allowed(
            "blob:https://example.com/abc",
            Some("https://example.com")
        ));
        assert!(!site_url_allowed("blob:https://example.com/abc", None));
        assert!(!site_url_allowed(
            "blob:https://evil.example/abc",
            Some("https://example.com")
        ));

        assert!(sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs/guide?tab=1#top",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs2/guide",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs/../../api/sidecars",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs/%2e%2e/%2e%2e/api/sidecars",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        // A SideCar at its own address has no prefix and stays on its port.
        let direct = |url| sidecar_url_allowed(url, "http://127.0.0.1:4000", "");
        assert!(direct("http://127.0.0.1:4000"));
        assert!(direct("http://127.0.0.1:4000/assets/app.js?v=1"));
        assert!(direct("http://localhost:4000/"));
        assert!(!direct("http://127.0.0.1:9898/"));
        assert!(!direct("http://localhost:9898/"));
        assert!(sidecar_url_allowed(
            "http://localhost:4000/",
            "http://localhost:4000",
            ""
        ));
        assert!(!sidecar_url_allowed(
            "http://evil.example/sidecars/docs/",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));

        assert!(download_url_allowed(
            "https://example.com/file.zip",
            Some("https://example.com")
        ));
        assert!(download_url_allowed(
            "data:text/plain;base64,SGVsbG8=",
            None
        ));
        assert!(download_url_allowed(
            "blob:https://example.com/123",
            Some("https://example.com")
        ));
        assert!(!download_url_allowed(
            "blob:https://evil.example/123",
            Some("https://example.com")
        ));
        assert!(!download_url_allowed("file:///C:/secret.txt", None));
        assert!(!download_url_allowed("ééé", Some("https://example.com")));
        assert!(!download_url_allowed("日本語:payload", None));
        assert!(!is_data_url("ééé"));
        assert!(download_url_allowed("DATA:text/plain,ok", None));
        assert!(download_url_allowed(
            "Blob:https://example.com/123",
            Some("https://example.com")
        ));
        assert!(is_private_preview_url(
            "https://host.example/previews/tok-123/index.html"
        ));
        assert!(!is_private_preview_url("https://host.example/app"));
    }
}
