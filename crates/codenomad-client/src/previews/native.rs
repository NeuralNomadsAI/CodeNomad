//! Native previews can visit the public web from the device displaying the page.
use reqwest::Url;
use std::{net::IpAddr, time::Duration};

fn internet(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    v4.octets(),
                    [0 | 240.., ..] | [100, 64..=127, ..] | [198, 18..=19, ..]
                )
        }
        IpAddr::V6(v6) => !v6.is_unique_local() && !v6.is_unicast_link_local(),
    }
}

/// A link the native browser has followed outside the relay. Device-local destinations
/// and the relay's own content addresses never become public pages.
pub fn web_address(url: &Url) -> bool {
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    if let Some(name) = url.domain() {
        let name = name.trim_end_matches('.');
        return name.contains('.')
            && ![".localhost", ".local", ".lan", ".internal", ".home.arpa"]
                .iter()
                .any(|suffix| name.ends_with(suffix));
    }
    url.host_str()
        .and_then(|host| host.trim_matches(['[', ']']).parse().ok())
        .is_some_and(internet)
}

/// A private network can also use fully qualified names. When this device cannot
/// resolve the name, or any answer is private, keep using the project's server.
pub(super) async fn direct(target: &str) -> bool {
    let Ok(url) = Url::parse(target) else {
        return false;
    };
    if !web_address(&url) {
        return false;
    }
    let Some(name) = url.domain() else {
        return true;
    };
    let lookup = tokio::net::lookup_host((name, url.port_or_known_default().unwrap_or(0)));
    let Ok(Ok(addresses)) = tokio::time::timeout(Duration::from_secs(3), lookup).await else {
        return false;
    };
    let mut addresses = addresses.peekable();
    addresses.peek().is_some() && addresses.all(|addr| internet(addr.ip()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_links_and_project_networks_take_different_paths() {
        for url in [
            "http://localhost:3000",
            "http://app.localhost.",
            "http://alias/",
            "http://device.local/",
            "https://cap.preview.localhost:4000/previews/token",
            "http://10.1.1.1/",
            "http://100.64.1.1/",
            "http://192.168.10.2/",
            "http://172.31.0.1/",
            "http://169.254.1.1/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "https://[fd00::1]/",
            "http://[fe80::1]/",
            "https://user@example.com",
            "file:///example.com",
        ] {
            assert!(!web_address(&Url::parse(url).unwrap()), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://1.1.1.1",
            "https://[2606:4700:4700::1111]/",
        ] {
            assert!(web_address(&Url::parse(url).unwrap()), "{url}");
        }
    }
}
