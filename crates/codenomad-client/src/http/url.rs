#[cfg(target_arch = "wasm32")]
use super::Http;
use crate::history::Result;
#[cfg(target_arch = "wasm32")]
use std::time::Duration;

#[cfg(target_arch = "wasm32")]
pub async fn pairing_required() -> Result<Option<bool>> {
    let base = endpoint("/")?;
    let response = Http::new()?
        .get(format!("{base}api/auth/status"))
        .fetch_cache_no_store()
        .timeout(Duration::from_secs(15))
        .send()
        .await?
        .error_for_status()?;
    let status = crate::backend::read_json_limited(response, 4096).await?;
    Ok(match status["authenticated"].as_bool() {
        Some(true) => Some(false),
        Some(false) if status["pairingRequired"].as_bool() == Some(true) => Some(true),
        _ => None,
    })
}

pub fn is_unauthorized(error: &crate::history::Error) -> bool {
    error.downcast_ref::<crate::files::FileError>() == Some(&crate::files::FileError::Unauthorized)
        || error.downcast_ref::<crate::agent_api::SavedPermissionsError>()
            == Some(&crate::agent_api::SavedPermissionsError::Unauthorized)
        || error.downcast_ref::<crate::context_usage::ContextUsageError>()
            == Some(&crate::context_usage::ContextUsageError::Unauthorized)
        || error.downcast_ref::<crate::session_transfer::SessionTransferError>()
            == Some(&crate::session_transfer::SessionTransferError::Unauthorized)
        || error.downcast_ref::<crate::settings::stats::StatsError>()
            == Some(&crate::settings::stats::StatsError::Unauthorized)
        || error.downcast_ref::<crate::session_jobs::SessionJobsError>()
            == Some(&crate::session_jobs::SessionJobsError::Unauthorized)
        || error
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            == Some(reqwest::StatusCode::UNAUTHORIZED)
}

pub fn authentication_expired(error: &crate::history::Error) -> bool {
    cfg!(not(target_arch = "wasm32"))
        && (error.is::<crate::stream::hub::AuthenticationExpired>()
            || error.downcast_ref::<crate::files::FileError>()
                == Some(&crate::files::FileError::Unauthorized)
            || error.downcast_ref::<crate::agent_api::SavedPermissionsError>()
                == Some(&crate::agent_api::SavedPermissionsError::Unauthorized)
            || error.downcast_ref::<crate::context_usage::ContextUsageError>()
                == Some(&crate::context_usage::ContextUsageError::Unauthorized)
            || error.downcast_ref::<crate::session_transfer::SessionTransferError>()
                == Some(&crate::session_transfer::SessionTransferError::Unauthorized)
            || error.downcast_ref::<crate::settings::stats::StatsError>()
                == Some(&crate::settings::stats::StatsError::Unauthorized)
            || error.downcast_ref::<crate::session_jobs::SessionJobsError>()
                == Some(&crate::session_jobs::SessionJobsError::Unauthorized)
            || error
                .downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status)
                == Some(reqwest::StatusCode::UNAUTHORIZED))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_native_root_url(address: &str) -> Result<reqwest::Url> {
    let trimmed = address.trim();
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return Err("server root endpoint required".into());
    }
    if crate::pairing::carries_credentials(trimmed) {
        return Err("server root endpoint required".into());
    }
    let url = reqwest::Url::parse(trimmed)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(str::is_empty)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("server root endpoint required".into());
    }
    Ok(url)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn loopback_endpoint(address: &str) -> Result<String> {
    let url = parse_native_root_url(address)?;
    if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") {
        return Err("explicit loopback endpoint required".into());
    }
    Ok(url.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn https_endpoint(address: &str) -> Result<String> {
    let url = parse_native_root_url(address)?;
    if url.scheme() != "https" {
        return Err("HTTPS endpoint required".into());
    }
    Ok(url.to_string())
}

pub fn endpoint(address: &str) -> Result<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let origin = web_sys::window()
            .ok_or("browser window required")?
            .location()
            .origin()
            .map_err(|_| "browser origin unavailable")?;
        let url = reqwest::Url::parse(&origin)?.join(address.trim())?;
        if url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("server root endpoint required".into());
        }
        if url.origin().ascii_serialization() != origin
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        {
            return Err("same-origin HTTPS endpoint required".into());
        }
        Ok(url.to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(parse_native_root_url(address)?.to_string())
    }
}

pub fn client_id() -> Result<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Ok(format!(
            "rune-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut bytes = [0u8; 16];
        web_sys::window()
            .ok_or("browser window required")?
            .crypto()
            .map_err(|_| "browser crypto unavailable")?
            .get_random_values_with_u8_array(&mut bytes)
            .map_err(|_| "browser entropy unavailable")?;
        Ok(format!(
            "rune-{}",
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ))
    }
}

/// Cryptographic lowercase RFC 4122 v4 UUID for native control correlation and recovered drafts.
pub fn random_uuid_v4() -> Result<String> {
    let mut bytes = [0u8; 16];
    #[cfg(not(target_arch = "wasm32"))]
    {
        getrandom::fill(&mut bytes).map_err(|_| "random source unavailable")?;
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .ok_or("browser window required")?
            .crypto()
            .map_err(|_| "browser crypto unavailable")?
            .get_random_values_with_u8_array(&mut bytes)
            .map_err(|_| "browser entropy unavailable")?;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}
/// Parse a `file:` URL with the WHATWG URL parser, returning any non-localhost host and raw path.
pub fn file_url_parts(raw: &str) -> Option<(Option<String>, String)> {
    let url = reqwest::Url::parse(raw).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let host = url
        .host_str()
        .filter(|host| !host.is_empty() && !host.eq_ignore_ascii_case("localhost"))
        .map(str::to_owned);
    Some((host, url.path().to_owned()))
}

/// Parse an external link without accepting credentials or active schemes.
pub fn external_http_url(raw: &str) -> Option<(String, String)> {
    let url = credential_free_http_url(raw)?;
    let mut host = url.host_str()?.to_owned();
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    Some((url.into(), host))
}

fn credential_free_http_url(raw: &str) -> Option<reqwest::Url> {
    let trimmed = raw.trim();
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if rest.split(['/', '?', '#']).next()?.contains('@') {
        return None;
    }
    let url = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

/// Match Solid's explicit HTTP(S) conversation links, using the parsed host.
pub fn is_loopback_http_url(raw: &str) -> bool {
    credential_free_http_url(raw).is_some_and(|url| {
        url.host_str().is_some_and(|host| {
            matches!(host, "localhost" | "0.0.0.0" | "[::1]")
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    })
}

/// Return the ASCII origin for strict loopback HTTP(S) endpoints (`localhost`, `127.0.0.0/8`, `[::1]`),
/// excluding wildcard addresses such as `0.0.0.0`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn strict_loopback_origin(base: &str) -> Option<String> {
    let url = reqwest::Url::parse(base).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(|c| c == '[' || c == ']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    is_loopback.then(|| url.origin().ascii_serialization())
}
