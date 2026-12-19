//! Conditional-GET cache-header policy for relayed OpenCode catalog routes.
use axum::http::{
    HeaderMap, HeaderValue,
    header::{self, HeaderName},
};

use super::PROOF;

const MAX_ETAG_BYTES: usize = 512;

/// Matches the eight OpenCode catalog routes that emit weak `ETag` validators and `304` revalidation.
pub(super) fn is_opencode_catalog_route(workspace_route: Option<&str>) -> bool {
    matches!(
        workspace_route,
        Some(
            "/api/config"
                | "/api/config/shell"
                | "/api/model"
                | "/api/provider"
                | "/api/agent"
                | "/api/skill"
                | "/api/project"
                | "/api/location"
        )
    )
}

fn has_valid_etag(headers: &reqwest::header::HeaderMap) -> bool {
    let mut values = headers.get_all(header::ETAG).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let trimmed = first.as_bytes().trim_ascii();
    if trimmed.is_empty() || trimmed.len() > MAX_ETAG_BYTES {
        return false;
    }
    let quoted = trimmed.strip_prefix(b"W/").unwrap_or(trimmed);
    quoted.len() >= 2
        && quoted.first() == Some(&b'"')
        && quoted.last() == Some(&b'"')
        && quoted[1..quoted.len() - 1].iter().all(|&b| b == 0x21 || (0x23..=0x7e).contains(&b) || b >= 0x80)
}

fn split_cache_control(raw: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            parts.push(&raw[start..idx]);
            start = idx + 1;
        }
    }
    if in_quotes {
        return None;
    }
    parts.push(&raw[start..]);
    Some(parts)
}

fn upstream_allows_revalidation(headers: &reqwest::header::HeaderMap) -> bool {
    let mut has_no_cache = false;
    for value in headers.get_all(header::CACHE_CONTROL) {
        let Ok(raw) = value.to_str() else {
            return false;
        };
        let Some(directives) = split_cache_control(raw) else {
            return false;
        };
        for directive in directives {
            let token = directive.trim();
            if token.is_empty() {
                continue;
            }
            let name = token.split_once('=').map_or(token, |(k, _)| k.trim());
            if name.eq_ignore_ascii_case("no-store") {
                return false;
            }
            if token.eq_ignore_ascii_case("no-cache") {
                has_no_cache = true;
            }
        }
    }
    has_no_cache
}

fn merged_vary(headers: &reqwest::header::HeaderMap) -> HeaderValue {
    let mut tokens: Vec<&str> = Vec::new();
    for value in headers.get_all(header::VARY) {
        let Ok(raw) = value.to_str() else {
            return HeaderValue::from_static("*");
        };
        for token in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if token == "*" || HeaderName::from_bytes(token.as_bytes()).is_err() {
                return HeaderValue::from_static("*");
            }
            if !tokens.iter().any(|existing| existing.eq_ignore_ascii_case(token)) {
                tokens.push(token);
            }
        }
    }
    if !tokens.iter().any(|t| t.eq_ignore_ascii_case(PROOF)) {
        tokens.push("X-CodeNomad-Backend-Authority");
    }
    HeaderValue::from_str(&tokens.join(", ")).unwrap_or_else(|_| HeaderValue::from_static("*"))
}

/// Preserves conditional revalidation (`private, no-cache` and merged `Vary`) when an unprojected
/// OpenCode catalog response carries a valid `ETag` and `no-cache` without `no-store`.
pub(super) fn apply_catalog_cache_headers(upstream: &reqwest::header::HeaderMap, headers: &mut HeaderMap) {
    if !has_valid_etag(upstream) || !upstream_allows_revalidation(upstream) {
        return;
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    headers.insert(header::VARY, merged_vary(upstream));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_cache_policy_requires_valid_etag_and_no_cache_without_no_store() {
        let mut upstream = reqwest::header::HeaderMap::new();
        upstream.insert(header::ETAG, HeaderValue::from_static(r#"W/"abc123""#));
        upstream.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        upstream.append(header::VARY, HeaderValue::from_static("Accept-Encoding, Authorization"));
        upstream.append(header::VARY, HeaderValue::from_static("X-OpenCode-Directory"));

        let mut out = HeaderMap::new();
        out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        apply_catalog_cache_headers(&upstream, &mut out);
        assert_eq!(out[header::CACHE_CONTROL], "private, no-cache");
        assert_eq!(
            out[header::VARY],
            "Accept-Encoding, Authorization, X-OpenCode-Directory, X-CodeNomad-Backend-Authority"
        );

        // Chained relay does not duplicate X-CodeNomad-Backend-Authority.
        upstream.append(header::VARY, HeaderValue::from_static("x-codenomad-backend-authority"));
        let mut chained = HeaderMap::new();
        chained.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        apply_catalog_cache_headers(&upstream, &mut chained);
        assert_eq!(
            chained[header::VARY],
            "Accept-Encoding, Authorization, X-OpenCode-Directory, x-codenomad-backend-authority"
        );

        // Escaped backslash before closing quote still parses following `no-cache`.
        let mut escaped = reqwest::header::HeaderMap::new();
        escaped.insert(header::ETAG, HeaderValue::from_static(r#"W/"ok""#));
        escaped.insert(header::CACHE_CONTROL, HeaderValue::from_static(r#"ext="a\\", no-cache"#));
        let mut out_escaped = HeaderMap::new();
        out_escaped.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        apply_catalog_cache_headers(&escaped, &mut out_escaped);
        assert_eq!(out_escaped[header::CACHE_CONTROL], "private, no-cache");
        assert_eq!(out_escaped[header::VARY], "X-CodeNomad-Backend-Authority");

        // Counter-proofs keep Cache-Control: no-store and omit Vary.
        for bad in [
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, "no-cache, no-store")],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, "no-store")],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, r#"no-cache="set-cookie""#)],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, r#"private="x, no-cache, y""#)],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, r#"no-cache="x, no-cache, y""#)],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, r#"ext="a\"b, no-cache""#)],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, r#"private="unclosed, no-cache"#)],
            vec![(header::ETAG, r#"W/"abc""#), (header::CACHE_CONTROL, "public, max-age=60")],
            vec![(header::ETAG, r#"W/"abc""#)],
            vec![(header::CACHE_CONTROL, "no-cache")],
            vec![(header::ETAG, "not-quoted"), (header::CACHE_CONTROL, "no-cache")],
            vec![(header::ETAG, r#"w/"lowercase""#), (header::CACHE_CONTROL, "no-cache")],
            vec![(header::ETAG, r#"W/"a", W/"b""#), (header::CACHE_CONTROL, "no-cache")],
            vec![(header::ETAG, r#""has space""#), (header::CACHE_CONTROL, "no-cache")],
            vec![(header::ETAG, r#""inner"quote""#), (header::CACHE_CONTROL, "no-cache")],
            vec![(header::ETAG, r#"W/"a""#), (header::ETAG, r#"W/"b""#), (header::CACHE_CONTROL, "no-cache")],
        ] {
            let mut up = reqwest::header::HeaderMap::new();
            for (k, v) in bad {
                up.append(k, HeaderValue::from_static(v));
            }
            let mut res = HeaderMap::new();
            res.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            apply_catalog_cache_headers(&up, &mut res);
            assert_eq!(res[header::CACHE_CONTROL], "no-store");
            assert!(!res.contains_key(header::VARY));
        }

        // Wildcard or malformed Vary tokens collapse to `*`.
        for vary in ["Accept-Encoding, *", "Accept-Encoding, bad token"] {
            let mut star = reqwest::header::HeaderMap::new();
            star.insert(header::ETAG, HeaderValue::from_static(r#""strong""#));
            star.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
            star.insert(header::VARY, HeaderValue::from_static(vary));
            let mut out_star = HeaderMap::new();
            out_star.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            apply_catalog_cache_headers(&star, &mut out_star);
            assert_eq!(out_star[header::CACHE_CONTROL], "private, no-cache");
            assert_eq!(out_star[header::VARY], "*");
        }
    }
}
