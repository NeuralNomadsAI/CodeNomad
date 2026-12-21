//! SSRF-hardened Web Push HTTPS endpoint validation and delivery.
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
    header,
    redirect::Policy,
};
use sha2::{Digest, Sha256};

const MAX_ENDPOINT_CHARS: usize = 2048;
const PUSH_TIMEOUT: Duration = Duration::from_secs(10);
const PUSH_TTL_SECS: u32 = 300;

struct PinnedResolver {
    host: String,
    addrs: Vec<SocketAddr>,
}

impl Resolve for PinnedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let addrs = name.as_str().eq_ignore_ascii_case(&self.host).then(|| self.addrs.clone());
        Box::pin(async move {
            match addrs {
                Some(list) => Ok(Box::new(list.into_iter()) as Addrs),
                None => Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "unpinned DNS resolution refused",
                )) as Box<dyn std::error::Error + Send + Sync>),
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedEndpoint {
    pub url: Url,
    pub audience: String,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushSendOutcome {
    Delivered,
    /// Push service returned 404 or 410: subscription is dead and must be pruned.
    Gone,
    Transient(String),
}

pub fn validate_endpoint_url(raw: &str) -> Result<ValidatedEndpoint, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ENDPOINT_CHARS {
        return Err("push endpoint length is invalid");
    }
    let url = Url::parse(trimmed).map_err(|_| "push endpoint is not a valid URL")?;
    if url.scheme() != "https" {
        return Err("push endpoint must use https");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("push endpoint must not include credentials");
    }
    if url.fragment().is_some() {
        return Err("push endpoint must not include a fragment");
    }
    let host = url.host_str().ok_or("push endpoint host is missing")?;
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err("push endpoint host is not allowed");
    }
    let host_lower = host.to_ascii_lowercase();
    if url.host_str() != Some(host_lower.as_str()) {
        return Err("push endpoint host is not canonical");
    }
    if host_lower.is_empty()
        || host_lower.parse::<IpAddr>().is_ok()
        || host_lower.starts_with('[')
        || host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
        || !host_lower.contains('.')
    {
        return Err("push endpoint host is not allowed");
    }
    let port = url.port_or_known_default().unwrap_or(443);
    if port != 443 {
        return Err("push endpoint must use standard HTTPS port 443");
    }
    let audience = url.origin().ascii_serialization();
    Ok(ValidatedEndpoint { url, audience, host: host_lower, port })
}

pub fn is_globally_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_globally_routable_v4(v4),
        IpAddr::V6(v6) => is_globally_routable_v6(v6),
    }
}

fn is_globally_routable_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || ip.is_unspecified()
    {
        return false;
    }
    // 0.0.0.0/8, CGNAT 100.64.0.0/10, IETF 192.0.0.0/24, benchmarking 198.18.0.0/15, reserved >= 240.0.0.0
    if o[0] == 0
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || o[0] >= 240
    {
        return false;
    }
    true
}

fn is_globally_routable_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_globally_routable_v4(v4);
    }
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let segs = ip.segments();
    // Reject unique local fc00::/7, link-local fe80::/10, site-local fec0::/10,
    // documentation 2001:db8::/32 & 3fff::/20 (RFC 9637), 6to4 2002::/16,
    // and IETF protocol assignments 2001::/23 (Teredo 2001::/32, benchmarking 2001:2::/48, ORCHID).
    if (segs[0] & 0xfe00) == 0xfc00
        || (segs[0] & 0xffc0) == 0xfe80
        || (segs[0] & 0xffc0) == 0xfec0
        || (segs[0] == 0x2001 && segs[1] == 0x0db8)
        || (segs[0] == 0x2001 && (segs[1] & 0xfe00) == 0)
        || segs[0] == 0x2002
        || (segs[0] == 0x3fff && (segs[1] & 0xf000) == 0)
    {
        return false;
    }
    // Only allow Global Unicast (2000::/3).
    (segs[0] & 0xe000) == 0x2000
}

/// Derives an RFC 8030 Topic header (<= 32 URL-safe chars) from a dedup tag.
pub fn topic_header(tag: &str) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let digest = Sha256::digest(tag.as_bytes());
    URL_SAFE_NO_PAD.encode(&digest[..18])
}

pub async fn send_web_push(
    endpoint: &ValidatedEndpoint,
    authorization: &str,
    encrypted_body: Vec<u8>,
    topic: Option<&str>,
) -> PushSendOutcome {
    let addrs: Vec<SocketAddr> = match tokio::time::timeout(
        PUSH_TIMEOUT,
        tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port)),
    )
    .await
    {
        Ok(Ok(iter)) => iter.collect(),
        Ok(Err(_)) => return PushSendOutcome::Transient("push endpoint DNS lookup failed".into()),
        Err(_) => return PushSendOutcome::Transient("push endpoint DNS lookup timed out".into()),
    };
    if addrs.is_empty() || addrs.iter().any(|addr| !is_globally_routable_ip(addr.ip())) {
        return PushSendOutcome::Transient("push endpoint resolved to a non-public address".into());
    }
    let resolver = Arc::new(PinnedResolver { host: endpoint.host.clone(), addrs });
    let client = match reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .timeout(PUSH_TIMEOUT)
        .dns_resolver(resolver)
        .build()
    {
        Ok(c) => c,
        Err(_) => return PushSendOutcome::Transient("failed to build push HTTP client".into()),
    };
    let mut req = client
        .post(endpoint.url.clone())
        .header(header::AUTHORIZATION, authorization)
        .header(header::CONTENT_ENCODING, "aes128gcm")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header("TTL", PUSH_TTL_SECS.to_string())
        .header("Urgency", "high")
        .body(encrypted_body);
    if let Some(t) = topic {
        req = req.header("Topic", t);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(_) => return PushSendOutcome::Transient("push delivery request failed".into()),
    };
    let status = resp.status().as_u16();
    match status {
        200..=299 => PushSendOutcome::Delivered,
        404 | 410 => PushSendOutcome::Gone,
        _ => PushSendOutcome::Transient(format!("push service returned HTTP {status}")),
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn endpoint_validation_enforces_https_public_host_and_port_443() {
        let ok = validate_endpoint_url("https://fcm.googleapis.com/fcm/send/abc123").unwrap();
        assert_eq!(ok.audience, "https://fcm.googleapis.com");
        assert_eq!(ok.host, "fcm.googleapis.com");
        assert_eq!(ok.port, 443);

        for bad in [
            "http://fcm.googleapis.com/fcm/send/abc",
            "https://user:pass@fcm.googleapis.com/send",
            "https://fcm.googleapis.com/send#frag",
            "https://fcm.googleapis.com./send",
            "https://.fcm.googleapis.com/send",
            "https://fcm..googleapis.com/send",
            "https://127.0.0.1/send",
            "https://[::1]/send",
            "https://localhost/send",
            "https://foo.localhost/send",
            "https://printer.local/send",
            "https://service.internal/send",
            "https://fcm.googleapis.com:8443/send",
            "https://intranet/send",
        ] {
            assert!(validate_endpoint_url(bad).is_err(), "expected refusal for {bad}");
        }
    }

    #[test]
    fn global_ip_filter_rejects_private_loopback_link_local_and_mapped_v4() {
        assert!(is_globally_routable_ip("142.250.190.78".parse().unwrap()));
        assert!(is_globally_routable_ip("2607:f8b0:4005:80b::200e".parse().unwrap()));
        for blocked in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "fe80::1",
            "fc00::1",
            "2001:db8::1",
            "2001::1",
            "2001:2::1",
            "2001:20::1",
            "2002:7f00:0001::1",
            "3fff::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ] {
            assert!(!is_globally_routable_ip(blocked.parse().unwrap()), "expected block for {blocked}");
        }
    }
}
