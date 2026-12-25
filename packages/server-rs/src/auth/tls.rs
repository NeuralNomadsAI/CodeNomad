//! The HTTPS listener: supplied or locally issued certificates in the private `tls/` folder,
//! connection admission and serving.
use axum::Router;
use codenomad_tls_pin::TlsPin;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::{
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use sha2::{Digest, Sha256};
use std::{io, net::IpAddr, sync::Arc, time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::{tls_admission::ActiveRequests, tls_material};

pub type Failure = Box<dyn std::error::Error>;
/// Handshake, then request headers, must arrive within these.
pub const HANDSHAKE: Duration = Duration::from_secs(5);
pub const IDLE: Duration = Duration::from_secs(10);
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
pub struct Listener {
    pub socket: TcpListener,
    pub acceptor: tokio_rustls::TlsAcceptor,
    pub origin: String,
    pub origins: Arc<[String]>,
    proxy_origins: Arc<[String]>,
    pub direct_origins: Vec<String>,
    pub addresses: Vec<crate::host::addresses::NetworkAddress>,
    pub fingerprint: String,
    /// What a pairing link pins, for a generated certificate.
    pin: Option<TlsPin>,
    pub ingress: bool,
}
pub use crate::auth_types::{Channel, https_only};
pub use crate::fs_util::private_io::write_private;
pub(super) use crate::fs_util::private_io::write_private_with;

#[derive(Clone)]
pub(super) struct ProxyAliases {
    pub origins: Arc<[String]>,
    pub requests: ActiveRequests,
}

pub use crate::host::TlsSettings as Settings;

/// Applications paired with a generated certificate check the leaf they know, whatever its date,
/// and offer no ALPN protocol; browsers always offer one and require a valid certificate.
#[derive(Debug)]
struct Certificates {
    current: Arc<CertifiedKey>,
    paired: Arc<CertifiedKey>,
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(if hello.alpn().is_some() { &self.current } else { &self.paired }.clone())
    }
}
impl Listener {
    pub async fn open(settings: Settings, allowed_origins: &[String]) -> Result<Self, Failure> {
        let ip = settings.bind.ip;
        if !match ip {
            IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_unspecified(),
            IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unspecified(),
        } {
            return Err("An explicit loopback or private TLS interface is required".into());
        }
        let host = settings.name.clone();
        let ingress = crate::bench::ingress();
        if ingress && !ip.is_loopback() {
            return Err("Fixture ingress is loopback-only".into());
        }
        let (listener, dual_stack) = settings.bind.listen_with_dual_stack().await?;
        let port = listener.local_addr()?.port();
        let base = format!("https://{host}");
        let url = reqwest::Url::parse(&base)?;
        if url.origin().ascii_serialization() != base || url.host_str() != Some(&host) {
            return Err("Invalid HTTPS listener name".into());
        }
        let (origin, mut origins, mut direct_origins, addresses) = if ip.is_unspecified() {
            let resolved = crate::host::addresses::resolve_remote(
                ip,
                port,
                dual_stack,
                &crate::host::addresses::host_interface_ips(),
            );
            (resolved.primary_url, resolved.listener_origins, resolved.direct_origins, resolved.addresses)
        } else {
            let origin = if port == 443 { base } else { format!("{base}:{port}") };
            let resolved = crate::host::addresses::resolve_remote(ip, port, false, &[]);
            let mut listener_origins = vec![origin.clone()];
            for extra in resolved.listener_origins {
                if !listener_origins.contains(&extra) {
                    listener_origins.push(extra);
                }
            }
            (origin.clone(), listener_origins, vec![origin], resolved.addresses)
        };
        let mut proxy_origins = Vec::new();
        if !ingress {
            for alias in allowed_origins.iter().filter(|origin| origin.starts_with("https://")) {
                if !origins.contains(alias) {
                    origins.push(alias.clone());
                    proxy_origins.push(alias.clone());
                }
                if super::devices::direct_origin(alias) && !direct_origins.contains(alias) {
                    direct_origins.push(alias.clone());
                }
            }
        }
        let material = tls_material::material(&settings)?;
        let private = PrivateKeyDer::pem_slice_iter(material.key.as_bytes())
            .next()
            .transpose()?
            .ok_or("TLS private key missing")?;
        let digest = |der: &CertificateDer| format!("{:x}", Sha256::digest(der.as_ref()));
        let fingerprint = digest(&tls_material::leaf(&material.chain)?);
        let pin = match &material.paired {
            Some(chain) => {
                let leaf = tls_material::leaf(chain)?;
                let pin = TlsPin::try_from(digest(&leaf))?;
                pin.learn(&codenomad_tls_pin::key_of(&leaf).ok_or("Invalid TLS certificate")?);
                Some(pin)
            }
            None => None,
        };
        let builder = rustls::ServerConfig::builder();
        let provider = builder.crypto_provider().clone();
        let certified = |chain: &str| -> Result<Arc<CertifiedKey>, Failure> {
            let certs = CertificateDer::pem_slice_iter(chain.as_bytes()).collect::<Result<Vec<_>, _>>()?;
            Ok(Arc::new(CertifiedKey::from_der(certs, private.clone_key(), &provider)?))
        };
        let resolver = Certificates {
            current: certified(&material.chain)?,
            paired: certified(material.paired.as_deref().unwrap_or(&material.chain))?,
        };
        let config = builder.with_no_client_auth().with_cert_resolver(Arc::new(resolver));
        Ok(Self {
            socket: listener,
            acceptor: tokio_rustls::TlsAcceptor::from(Arc::new(config)),
            origin,
            origins: Arc::from(origins),
            proxy_origins: Arc::from(proxy_origins),
            direct_origins,
            addresses,
            fingerprint,
            pin,
            ingress,
        })
    }
    pub(super) fn pairing_pin(&self) -> Option<(TlsPin, Vec<String>)> {
        self.pin.clone().map(|pin| {
            let origins =
                self.direct_origins.iter().filter(|origin| !self.proxy_origins.contains(origin)).cloned().collect();
            (pin, origins)
        })
    }

    pub async fn serve(self, router: Router, shutdown: CancellationToken) -> io::Result<()> {
        let Self { socket, acceptor, origin, origins, proxy_origins, ingress, .. } = self;
        let gate = Arc::new(crate::auth::tls_admission::Gate::default());
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            while tasks.try_join_next().is_some() {}
            let (stream_socket, peer) = tokio::select! {
                _ = shutdown.cancelled() => break,
                Some(_) = tasks.join_next(), if !tasks.is_empty() => continue,
                result = socket.accept() => match result {
                    Ok(accepted) => accepted,
                    // A per-connection failure (reset before accept, descriptor
                    // pressure) never stops the listener.
                    Err(_) => { tokio::time::sleep(Duration::from_millis(50)).await; continue }
                },
            };
            let (acceptor, router, stop) = (acceptor.clone(), router.clone(), shutdown.clone());
            // Keep per-connection eviction (`gate`) separate from server `shutdown` so active
            // HTTPS requests drain gracefully before `main` tears down plugin leases.
            let channel = Channel {
                origin: origin.clone(),
                origins: origins.clone(),
                ingress,
                socket: CancellationToken::new(),
                principal: Arc::new(std::sync::Mutex::new(None)),
            };
            let aliases = ProxyAliases { origins: proxy_origins.clone(), requests: ActiveRequests::default() };
            let Some(ticket) =
                gate.admit(peer.ip(), channel.principal.clone(), aliases.requests.clone(), channel.socket.clone())
            else {
                continue;
            };
            tasks.spawn(async move {
                let _ticket = ticket;
                let lifetime = channel.socket.clone();
                let _lifetime_guard = lifetime.clone().drop_guard();
                let io = tokio::select! {
                    _ = lifetime.cancelled() => return,
                    _ = stop.cancelled() => return,
                    result = tokio::time::timeout(HANDSHAKE, acceptor.accept(stream_socket)) => {
                        let Ok(Ok(io)) = result else { return; };
                        io
                    }
                };
                let cancel = crate::shared::WriteCancel::new();
                let io = crate::shared::WriteStallIo::new(io, Duration::from_secs(30), cancel.clone());
                let voice = crate::speech::live::VoiceUpgrade::default();
                let service = router
                    .layer(axum::Extension(channel))
                    .layer(axum::Extension(aliases))
                    .layer(axum::Extension(voice.clone()));
                let connection = http1::Builder::new()
                    .timer(TokioTimer::new())
                    // Also bounds the wait for a request's first byte, after the
                    // handshake and between keep-alive requests (hyper 1.x).
                    .header_read_timeout(IDLE)
                    .serve_connection(TokioIo::new(io), crate::shared::abortable_service(service, cancel))
                    .with_upgrades();
                tokio::pin!(connection);
                tokio::select! {
                    _ = lifetime.cancelled() => {}
                    result = &mut connection => {
                        if result.is_ok() && let Some(finished) = voice.finished.get() {
                            tokio::select! {
                                _ = finished.cancelled() => {}
                                _ = lifetime.cancelled() => {}
                                _ = stop.cancelled() => {}
                            }
                        }
                    }
                    _ = stop.cancelled() => {
                        connection.as_mut().graceful_shutdown();
                        tokio::select! {
                            _ = lifetime.cancelled() => {}
                            _ = connection => {}
                        }
                    }
                }
            });
        }
        drop(socket);
        let _ =
            tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, async { while tasks.join_next().await.is_some() {} }).await;
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tls_material::fresh, *};
    use std::fs;

    #[tokio::test]
    async fn wildcard_listener_opens_and_issues_localhost_cert() {
        // Binding `0.0.0.0` triggers the Windows Firewall prompt for each new test binary; run in CI only.
        if !crate::host::ci_enabled() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("cnrs-tls-wildcard-{}", uuid::Uuid::new_v4()));
        let settings = Settings {
            bind: crate::host::Bind { ip: [0, 0, 0, 0].into(), port: 0, fallback: false },
            name: "localhost".into(),
            dir: dir.clone(),
            files: Default::default(),
            sans: String::new(),
        };
        let listener = Listener::open(settings, &[]).await.unwrap();
        assert_eq!(listener.socket.local_addr().unwrap().ip(), IpAddr::from([0, 0, 0, 0]));
        assert!(listener.origin.starts_with("https://") && !listener.origin.contains("0.0.0.0"), "{}", listener.origin);
        assert!(listener.origins.iter().any(|o| o.starts_with("https://127.0.0.1:")));
        let leaf_pem = fs::read_to_string(dir.join("server-cert.pem")).unwrap();
        assert!(fresh(&leaf_pem, 20, &["localhost".into(), "127.0.0.1".into(), "0.0.0.0".into()]));
        drop(listener);
        let _ = fs::remove_dir_all(&dir);
    }
}
