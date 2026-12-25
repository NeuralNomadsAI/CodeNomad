//! Remote Control pairing links and device credentials.
//!
//! Mirrors the server pairing link contract (`https://<origin>/remote-pair#<code>`) and keeps
//! pairing codes and device credentials out of `Debug`/`Display` output.
use reqwest::header::HeaderMap;
use std::fmt;

pub use codenomad_tls_pin::TlsPin;
#[cfg(not(target_arch = "wasm32"))]
pub use codenomad_tls_pin::is_pin_mismatch;

pub const PAIR_PAGE_PATH: &str = "/remote-pair";
pub const PAIR_EXCHANGE_PATH: &str = "/api/remote-control/pair";
pub const DEVICE_COOKIE_NAME: &str = "__Host-codenomad_device";

const MAX_CODE_UTF16_LEN: usize = 256;
const MAX_CREDENTIAL_LEN: usize = 256;

/// Validated HTTPS Remote Control pairing link.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub origin: String,
    pub base: String,
    pub tls_pin: Option<TlsPin>,
    code: String,
}

impl PairingLink {
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingLink")
            .field("origin", &self.origin)
            .field("code", &"[redacted]")
            .finish()
    }
}

/// Authenticated device connection returned by [`crate::backend::Backend::pair`].
#[derive(Clone)]
pub struct PairedConnection {
    pub backend: crate::backend::Backend,
    pub origin: String,
    pub tls_pin: Option<TlsPin>,
    credential: String,
}

impl PairedConnection {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn new(
        backend: crate::backend::Backend,
        origin: String,
        credential: String,
        tls_pin: Option<TlsPin>,
    ) -> Self {
        Self {
            backend,
            origin,
            tls_pin,
            credential,
        }
    }

    pub fn credential(&self) -> &str {
        &self.credential
    }
}

impl fmt::Debug for PairedConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairedConnection")
            .field("origin", &self.origin)
            .field("credential", &"[redacted]")
            .finish()
    }
}

/// Structured pairing failure; never embeds URLs, pairing codes or device credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingError {
    InvalidOrExpired,
    Full,
    RateLimited,
    Unavailable,
    InvalidResponse,
    Unreachable,
    InsecureTransport,
    PinMismatch,
}

impl fmt::Display for PairingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOrExpired => f.write_str("pairing link invalid or expired"),
            Self::Full => f.write_str("paired device limit reached"),
            Self::RateLimited => f.write_str("pairing rate limited"),
            Self::Unavailable => f.write_str("pairing unavailable"),
            Self::InvalidResponse => f.write_str("invalid pairing response"),
            Self::Unreachable => f.write_str("server unreachable"),
            Self::InsecureTransport => f.write_str("pairing requires HTTPS"),
            Self::PinMismatch => {
                f.write_str("Server certificate changed. Pair again with a new link.")
            }
        }
    }
}

impl std::error::Error for PairingError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectInput {
    Address(String),
    Pairing(PairingLink),
    InvalidCredentials,
    InsecurePairing,
    InvalidPairing,
}

pub fn carries_credentials(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    if scheme.is_empty()
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return false;
    }
    rest.split(['/', '?', '#'])
        .next()
        .is_some_and(|authority| authority.contains('@'))
}

fn valid_pairing_code(code: &str) -> bool {
    !code.is_empty()
        && code.encode_utf16().count() <= MAX_CODE_UTF16_LEN
        && !code.contains('&')
        && !code.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Classify text entered or pasted into the launcher server address / pairing link field.
pub fn classify_connect_input(raw: &str) -> ConnectInput {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ConnectInput::Address(String::new());
    }
    if carries_credentials(trimmed) {
        return ConnectInput::InvalidCredentials;
    }
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return ConnectInput::Address(trimmed.to_owned());
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return ConnectInput::Address(trimmed.to_owned());
    };
    if !url.username().is_empty() || url.password().is_some() {
        return ConnectInput::InvalidCredentials;
    }
    if matches!(url.scheme(), "http" | "https") && url.path() == PAIR_PAGE_PATH {
        if url.scheme() != "https" {
            return ConnectInput::InsecurePairing;
        }
        let Some((code, tls_pin)) = trimmed
            .split_once('#')
            .and_then(|(_, fragment)| codenomad_tls_pin::pairing_fragment(fragment.trim()))
            .filter(|(code, _)| valid_pairing_code(code))
        else {
            return ConnectInput::InvalidPairing;
        };
        if url.host_str().is_none() {
            return ConnectInput::InvalidPairing;
        }
        if let Some(pin) = &tls_pin
            && let Some((_, key)) = url
                .query_pairs()
                .find(|(name, _)| name == codenomad_tls_pin::PAIRING_KEY_PARAMETER)
        {
            pin.learn(&key);
        }
        let origin = url.origin().ascii_serialization();
        let base = format!("{origin}/");
        return ConnectInput::Pairing(PairingLink {
            origin,
            base,
            tls_pin,
            code: code.to_owned(),
        });
    }
    ConnectInput::Address(trimmed.to_owned())
}

/// Parse an HTTPS Remote Control pairing link (`https://<origin>/remote-pair#<code>`).
pub fn parse_pairing_link(raw: &str) -> Option<PairingLink> {
    match classify_connect_input(raw) {
        ConnectInput::Pairing(link) => Some(link),
        _ => None,
    }
}

/// True when the input targets the Remote Control pairing path (`/remote-pair`).
pub fn looks_like_pairing_link(raw: &str) -> bool {
    matches!(
        classify_connect_input(raw),
        ConnectInput::Pairing(_) | ConnectInput::InsecurePairing | ConnectInput::InvalidPairing
    )
}

/// Validate a `__Host-codenomad_device` cookie credential value.
pub fn is_valid_device_credential(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_CREDENTIAL_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Normalize a root HTTPS server address to its canonical `https://<host>[:port]` origin.
#[cfg(not(target_arch = "wasm32"))]
pub fn normalize_https_origin(raw: &str) -> Option<String> {
    let base = crate::http::https_endpoint(raw).ok()?;
    let url = reqwest::Url::parse(&base).ok()?;
    Some(url.origin().ascii_serialization())
}

/// Extract a valid `__Host-codenomad_device` credential from HTTP `Set-Cookie` response headers.
pub fn extract_device_cookie(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(reqwest::header::SET_COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        let pair = raw.split(';').next().unwrap_or_default().trim();
        let Some((name, token)) = pair.split_once('=') else {
            continue;
        };
        if name.trim() == DEVICE_COOKIE_NAME {
            let token = token.trim();
            if is_valid_device_credential(token) {
                return Some(token.to_owned());
            }
        }
    }
    None
}

/// Sanitize a candidate native device display name to match the server's paired-device contract
/// (trimmed, collapsed whitespace, no control characters, at most 80 UTF-16 code units).
pub fn sanitize_device_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut units = 0usize;
    for ch in collapsed.chars() {
        let len = ch.len_utf16();
        if units + len > 80 {
            break;
        }
        out.push(ch);
        units += len;
    }
    let out = out.trim().to_owned();
    (!out.is_empty()).then_some(out)
}

/// Validate a user-entered device name without silently truncating values longer than 80 UTF-16
/// code units, matching the server's `PATCH /api/remote-control/devices/{id}` validation contract.
pub fn validate_device_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.encode_utf16().count() > 80 {
        return None;
    }
    Some(collapsed)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
fn sanitize_host_label(raw: &str) -> Option<String> {
    let clean = sanitize_device_name(raw)?;
    let stripped = if clean.as_bytes().len() > 6
        && clean.as_bytes()[clean.len() - 6..].eq_ignore_ascii_case(b".local")
    {
        clean[..clean.len() - 6].trim()
    } else {
        clean.as_str()
    };
    if stripped.is_empty()
        || stripped.eq_ignore_ascii_case("localhost")
        || stripped.eq_ignore_ascii_case("localhost.localdomain")
        || stripped == "127.0.0.1"
        || stripped == "::1"
    {
        return None;
    }
    Some(stripped.to_owned())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
fn format_host_device_name(host: &str) -> Option<String> {
    const SUFFIX: &str = " · CodeNomad";
    let max_host = 80 - SUFFIX.encode_utf16().count();
    let mut clipped = String::new();
    let mut units = 0usize;
    for ch in host.chars() {
        let len = ch.len_utf16();
        if units + len > max_host {
            break;
        }
        clipped.push(ch);
        units += len;
    }
    let clipped = clipped.trim();
    if clipped.is_empty() {
        return None;
    }
    sanitize_device_name(&format!("{clipped}{SUFFIX}"))
}

#[cfg(target_os = "android")]
fn read_android_prop(name: &str) -> Option<String> {
    let out = std::process::Command::new("/system/bin/getprop")
        .arg(name)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&out.stdout).ok()?;
    sanitize_device_name(text)
}

#[cfg(target_os = "macos")]
fn read_macos_name() -> Option<String> {
    for key in ["ComputerName", "LocalHostName"] {
        if let Ok(out) = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", key])
            .output()
            && out.status.success()
            && let Ok(text) = std::str::from_utf8(&out.stdout)
            && let Some(clean) = sanitize_host_label(text)
        {
            return Some(clean);
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .and_then(|host| sanitize_host_label(&host))
}

#[cfg(target_os = "linux")]
fn read_linux_hostname() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .and_then(|host| sanitize_host_label(&host))
}

/// This computer's name, as its paired-device label shows it.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub fn computer_name() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        read_linux_hostname()
    }
    #[cfg(target_os = "macos")]
    {
        read_macos_name()
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME")
            .ok()
            .and_then(|host| sanitize_host_label(&host))
    }
}

/// Human-readable device name sent during native Remote Control pairing and access requests so
/// paired phones and computers appear by their real name instead of a generic User-Agent label.
pub fn native_device_name() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        read_android_prop("ro.product.marketname").or_else(|| read_android_prop("ro.product.model"))
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        computer_name().and_then(|host| format_host_device_name(&host))
    }
    #[cfg(not(any(
        windows,
        target_os = "android",
        target_os = "linux",
        target_os = "macos"
    )))]
    {
        None
    }
}

/// User-Agent sent during native Remote Control pairing and device requests so the host's
/// paired-device inventory identifies the client's platform cleanly.
pub fn native_user_agent() -> &'static str {
    #[cfg(target_os = "android")]
    {
        "CodeNomad (Android)"
    }
    #[cfg(target_os = "ios")]
    {
        "CodeNomad (iPhone)"
    }
    #[cfg(target_os = "windows")]
    {
        "CodeNomad (Windows)"
    }
    #[cfg(target_os = "macos")]
    {
        "CodeNomad (Macintosh)"
    }
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_os = "windows"),
        not(target_os = "macos"),
        target_os = "linux"
    ))]
    {
        "CodeNomad (Linux)"
    }
    #[cfg(not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )))]
    {
        "CodeNomad"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn parses_tunnel_and_direct_https_pairing_links() {
        let tunnel = parse_pairing_link(
            "  https://codenomad-1a2b.abc.opentunnel.xyz/remote-pair#Code_123-x  ",
        )
        .expect("tunnel pairing link");
        assert_eq!(tunnel.origin, "https://codenomad-1a2b.abc.opentunnel.xyz");
        assert_eq!(tunnel.base, "https://codenomad-1a2b.abc.opentunnel.xyz/");
        assert_eq!(tunnel.code(), "Code_123-x");
        assert_eq!(tunnel.tls_pin, None);

        let direct =
            parse_pairing_link("https://192.168.1.20:9898/remote-pair?ignored=1#AbCdEf_0123-xyz")
                .expect("direct HTTPS pairing link");
        assert_eq!(direct.origin, "https://192.168.1.20:9898");
        assert_eq!(direct.base, "https://192.168.1.20:9898/");
        assert_eq!(direct.code(), "AbCdEf_0123-xyz");
    }

    #[test]
    fn pinned_link_keeps_pin_and_code_out_of_the_server_address() {
        let pin = "ab".repeat(32);
        let page = "https://[fd00::1]:9898/remote-pair";
        let url = format!("{page}#code&tlsPin={pin}");
        let link = parse_pairing_link(&url).unwrap();
        assert_eq!(link.base, "https://[fd00::1]:9898/");
        assert_eq!(link.code(), "code");
        assert_eq!(link.tls_pin.unwrap().as_str(), pin);
        for fragment in [
            "code&tlsPin=".to_owned(),
            "code&tlsPin".to_owned(),
            format!("code&tlsPin={pin}&tlsPin={pin}"),
            format!("&tlsPin={pin}"),
            format!("code&tlsPin={}", pin.to_uppercase()),
        ] {
            assert_eq!(
                classify_connect_input(&format!("{page}#{fragment}")),
                ConnectInput::InvalidPairing
            );
        }
    }

    #[test]
    fn a_link_names_the_server_key_outside_what_older_applications_read() {
        let (pin, key) = ("ab".repeat(32), "cd".repeat(32));
        let former = format!("https://192.168.1.20:9898/remote-pair#code&tlsPin={pin}");
        let keyed = codenomad_tls_pin::keyed_link(&former, Some(&key));
        assert_ne!(keyed, former);
        // Older applications read the fragment alone.
        assert_eq!(
            keyed.split_once('#').map(|(_, fragment)| fragment),
            former.split_once('#').map(|(_, fragment)| fragment)
        );
        let link = parse_pairing_link(&keyed).unwrap();
        assert_eq!(link.code(), "code");
        assert_eq!(link.tls_pin.unwrap().key(), Some(key.as_str()));
        assert_eq!(
            parse_pairing_link(&former).unwrap().tls_pin.unwrap().key(),
            None
        );
        let unusable = parse_pairing_link(&former.replace('#', "?tlsKey=short#")).unwrap();
        assert_eq!(unusable.tls_pin.unwrap().key(), None);
    }

    #[test]
    fn rejects_insecure_missing_code_and_credentialed_urls() {
        assert_eq!(
            classify_connect_input("http://192.168.1.20:9898/remote-pair#secret-code"),
            ConnectInput::InsecurePairing
        );
        assert_eq!(
            classify_connect_input("https://host.example/remote-pair"),
            ConnectInput::InvalidPairing
        );
        assert_eq!(
            classify_connect_input("https://host.example/remote-pair#"),
            ConnectInput::InvalidPairing
        );
        assert_eq!(
            classify_connect_input("https://host.example/remote-pair#bad code"),
            ConnectInput::InvalidPairing
        );
        assert_eq!(
            classify_connect_input("https://alice:secret@host.example/remote-pair#code"),
            ConnectInput::InvalidCredentials
        );
        assert_eq!(
            classify_connect_input("http://user@127.0.0.1:9898/"),
            ConnectInput::InvalidCredentials
        );
        assert!(looks_like_pairing_link(
            "https://host.example/remote-pair#secret"
        ));
        assert!(looks_like_pairing_link(
            "http://host.example/remote-pair#secret"
        ));
        assert!(!looks_like_pairing_link("https://host.example/"));
        assert!(!looks_like_pairing_link("http://127.0.0.1:3000/"));
    }

    #[test]
    fn sanitize_device_name_cleans_whitespace_rejects_control_chars_and_clamps() {
        assert_eq!(
            sanitize_device_name("  Xiaomi   14  ").as_deref(),
            Some("Xiaomi 14")
        );
        assert_eq!(sanitize_device_name("   "), None);
        assert_eq!(sanitize_device_name("bad\nname"), None);
        let long = "a".repeat(120);
        assert_eq!(
            sanitize_device_name(&long).unwrap().encode_utf16().count(),
            80
        );
    }

    #[test]
    fn debug_redacts_pairing_code() {
        let link = parse_pairing_link(
            "https://codenomad-test.opentunnel.xyz/remote-pair#top_secret_pair_code_999",
        )
        .unwrap();
        let rendered = format!("{link:?}");
        assert!(rendered.contains("https://codenomad-test.opentunnel.xyz"));
        assert!(!rendered.contains("top_secret_pair_code_999"));
    }

    #[test]
    fn extracts_only_valid_device_cookie() {
        let mut headers = HeaderMap::new();
        headers.append(
            reqwest::header::SET_COOKIE,
            HeaderValue::from_static("other=ignored; Path=/"),
        );
        headers.append(
            reqwest::header::SET_COOKIE,
            HeaderValue::from_static(
                "__Host-codenomad_device=valid_Token-1234567890; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000",
            ),
        );
        assert_eq!(
            extract_device_cookie(&headers).as_deref(),
            Some("valid_Token-1234567890")
        );

        let mut bad = HeaderMap::new();
        bad.append(
            reqwest::header::SET_COOKIE,
            HeaderValue::from_static("__Host-codenomad_device=bad value; Path=/"),
        );
        assert_eq!(extract_device_cookie(&bad), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn loopback_pairing_exchange_authenticates_and_maps_failures() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let origin = "https://codenomad-unit.opentunnel.xyz";
            let token = "deviceToken_0123456789abcdef_0123456789ABCD";
            let expected_code = "pairCode_0123456789abcdef_012345";

            let server = std::thread::spawn(move || {
                let mut captured = Vec::new();
                for _ in 0..4 {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap();
                    let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let lower = raw.to_ascii_lowercase();
                    let (status, headers, body) = if raw.starts_with("POST /api/remote-control/pair ")
                    {
                        if raw.contains(expected_code)
                            && lower.contains(&format!("origin: {origin}"))
                        {
                            (
                                "200 OK",
                                format!(
                                    "Set-Cookie: __Host-codenomad_device={token}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000\r\nCache-Control: no-store\r\n"
                                ),
                                r#"{"device":{"id":"11111111-1111-4111-8111-111111111111","name":"Android · Browser"}}"#,
                            )
                        } else if raw.contains("rate-limited") {
                            ("429 Too Many Requests", String::new(), r#"{"error":"Pairing rate limited"}"#)
                        } else {
                            (
                                "401 Unauthorized",
                                String::new(),
                                r#"{"error":"This pairing link is invalid, already used or expired"}"#,
                            )
                        }
                    } else if raw.starts_with("GET /api/auth/status ") {
                        let authed = lower.contains(&format!("cookie: __host-codenomad_device={}", token.to_ascii_lowercase()))
                            && lower.contains(&format!("origin: {origin}"));
                        if authed {
                            ("200 OK", String::new(), r#"{"authenticated":true}"#)
                        } else {
                            ("200 OK", String::new(), r#"{"authenticated":false,"pairingRequired":true}"#)
                        }
                    } else {
                        ("404 Not Found", String::new(), r#"{"error":"Not found"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    captured.push(raw);
                }
                captured
            });

            let base = format!("http://{addr}/");
            let valid_link =
                parse_pairing_link(&format!("{origin}/remote-pair#{expected_code}")).unwrap();
            let paired = crate::backend::Backend::pair_loopback(&valid_link, &base)
                .await
                .expect("pairing succeeds");
            assert!(paired.backend.client.is_paired_device());
            assert_eq!(paired.origin, origin);
            assert_eq!(paired.credential(), token);
            assert!(!format!("{paired:?}").contains(token));

            let status = paired.backend.auth_status_details().await.unwrap();
            assert!(status.authenticated);
            assert!(!status.pairing_required);

            let expired_link =
                parse_pairing_link(&format!("{origin}/remote-pair#expired_secret_code")).unwrap();
            let err = crate::backend::Backend::pair_loopback(&expired_link, &base)
                .await
                .unwrap_err();
            assert_eq!(err, PairingError::InvalidOrExpired);
            assert!(!err.to_string().contains("expired_secret_code"));

            let limited_link =
                parse_pairing_link(&format!("{origin}/remote-pair#rate-limited")).unwrap();
            let err = crate::backend::Backend::pair_loopback(&limited_link, &base)
                .await
                .unwrap_err();
            assert_eq!(err, PairingError::RateLimited);

            let captured = server.join().unwrap();
            assert_eq!(captured.len(), 4);
        });
    }

    #[test]
    fn device_name_validation_and_utf8_host_labels_are_safe() {
        assert_eq!(
            sanitize_host_label("Café12345").as_deref(),
            Some("Café12345")
        );
        assert_eq!(sanitize_host_label("Café.LOCAL").as_deref(), Some("Café"));
        assert_eq!(sanitize_host_label("localhost.local"), None);

        let long_host = "x".repeat(100);
        let formatted = format_host_device_name(&long_host).unwrap();
        assert!(formatted.ends_with(" · CodeNomad"));
        assert!(formatted.encode_utf16().count() <= 80);

        assert_eq!(
            validate_device_name("  Xiaomi   14  ").as_deref(),
            Some("Xiaomi 14")
        );
        assert_eq!(
            validate_device_name(&"a".repeat(80)).map(|s| s.len()),
            Some(80)
        );
        assert_eq!(validate_device_name(&"a".repeat(81)), None);
        assert_eq!(validate_device_name("bad\nname"), None);
    }
}
