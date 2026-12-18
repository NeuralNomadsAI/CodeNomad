use super::{CodeNomadLink, RemoteServerProfile};
use crate::pairing;
use reqwest::Url;

pub fn carries_credentials(value: &str) -> bool {
    let trimmed = value.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    let valid_scheme = scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !valid_scheme {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

fn pairing_code(url: &Url) -> Option<String> {
    if let Some(frag) = url.fragment() {
        for pair in frag.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "code"
                && !v.is_empty()
            {
                return Some(v.to_owned());
            }
        }
        if !frag.is_empty() && !frag.contains('=') && !frag.contains('&') {
            return Some(frag.to_owned());
        }
    }
    url.query_pairs()
        .find_map(|(k, v)| (k == "code" && !v.is_empty()).then(|| v.into_owned()))
}

pub fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn classify_link(input: &str) -> Option<CodeNomadLink> {
    let text = input.trim();
    if carries_credentials(text) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    let base_url = url.origin().ascii_serialization();
    if url.path() == pairing::PAIR_PAGE_PATH
        && url
            .fragment()
            .is_some_and(|fragment| fragment.contains(codenomad_tls_pin::PAIRING_PIN_SEPARATOR))
    {
        let link = pairing::parse_pairing_link(text)?;
        let pin = link.tls_pin.as_ref()?;
        let entry_url = format!(
            "{base_url}/remote-pair#{}{}{pin_value}",
            link.code(),
            codenomad_tls_pin::PAIRING_PIN_SEPARATOR,
            pin_value = pin.as_str()
        );
        return Some(CodeNomadLink::Pairing {
            base_url,
            entry_url,
            tls_pin: link.tls_pin,
        });
    }
    if url.path() == "/remote-pair"
        && let Some(code) = pairing_code(&url)
    {
        let entry_url = format!("{base_url}/remote-pair#{code}");
        return Some(CodeNomadLink::Pairing {
            base_url,
            entry_url,
            tls_pin: None,
        });
    }
    if url.fragment().is_some() || url.path() == "/remote-pair" {
        return None;
    }
    Some(CodeNomadLink::Address { base_url })
}

pub fn valid_ssh_host(host: &str) -> bool {
    // Offline saves use the relay's destination grammar (server-rs/src/previews/ssh.rs).
    fn token(value: &str, extra: &[u8]) -> bool {
        !value.is_empty()
            && !value.starts_with('-')
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
    }
    if host.len() > 255 {
        return false;
    }
    let uri = host.strip_prefix("ssh://");
    let mut host = uri.unwrap_or(host);
    if let Some((user, address)) = host.split_once('@') {
        if !token(user, b"_.-+") {
            return false;
        }
        host = address;
    }
    if uri.is_some()
        && !host.ends_with(']')
        && let Some((address, port)) = host.rsplit_once(':')
    {
        if !port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|p| p > 0) {
            return false;
        }
        host = address;
    }
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return ip.parse::<std::net::Ipv6Addr>().is_ok();
    }
    token(host, b"_.-") || (uri.is_none() && host.parse::<std::net::Ipv6Addr>().is_ok())
}

pub fn link_default_name(base_url: &str) -> String {
    let Ok(url) = Url::parse(base_url) else {
        return base_url.to_owned();
    };
    let Some(host) = url.host_str() else {
        return base_url.to_owned();
    };
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn hostname_of(base_url: &str) -> Option<String> {
    Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

pub fn display_name(profile: &RemoteServerProfile, all: &[RemoteServerProfile]) -> String {
    let name = profile.name.trim();
    if let Ok(url) = Url::parse(&profile.base_url)
        && let Some(host) = url.host_str()
    {
        let host_port = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        let origin = url.origin().ascii_serialization();
        let trimmed = name.trim_end_matches('/');
        let raw_match = name.is_empty()
            || trimmed == host_port
            || trimmed == origin
            || trimmed == url.as_str().trim_end_matches('/')
            || trimmed == profile.base_url.trim().trim_end_matches('/');
        if raw_match {
            let shared = all.iter().any(|other| {
                other.id != profile.id
                    && other.base_url != profile.base_url
                    && hostname_of(&other.base_url).as_deref() == Some(host)
            });
            return if shared { host_port } else { host.to_owned() };
        }
    }
    if !name.is_empty() {
        name.to_owned()
    } else {
        profile.base_url.clone()
    }
}
