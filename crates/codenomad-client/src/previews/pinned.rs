//! One cookie-free loopback origin per pinned preview. Dropping the last lease
//! stops admission, active HTTP responses and upgraded sockets together.
use futures_lite::future::or;
use hyper::{
    Request, Response, StatusCode, body::Incoming, header, server::conn::http1, service::service_fn,
};
use hyper_util::rt::TokioIo;
use reqwest::{Body, Client, Url};
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, watch},
};

#[derive(Clone, Debug)]
pub struct Lease {
    _owner: watch::Sender<()>,
}

struct Bridge {
    client: Client,
    origin: Url,
    host: String,
    prefix: String,
    until: watch::Receiver<()>,
}

pub(super) async fn start(
    base: &str,
    pin: &crate::pairing::TlsPin,
    token: &str,
    content: &str,
) -> Option<(String, Lease)> {
    let origin = Url::parse(base).ok()?;
    let target = origin.join(content).ok()?;
    let prefix = format!("/previews/{token}");
    if origin.scheme() != "https"
        || origin.origin() != target.origin()
        || !within(target.path(), &prefix)
        || token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let client = crate::http::with_tls_pin(
        Client::builder()
            .no_proxy()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10)),
        Some(pin),
    )
    .build()
    .ok()?;
    let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
    let host = listener.local_addr().ok()?.to_string();
    let url = format!("http://{host}{}", local_path(&target)?);
    let (owner, until) = watch::channel(());
    let bridge = Arc::new(Bridge {
        client,
        origin,
        host,
        prefix,
        until: until.clone(),
    });
    tokio::spawn(scoped(until, async move {
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let bridge = bridge.clone();
            tokio::spawn(scoped(bridge.until.clone(), async move {
                let slot = Arc::new(slot);
                let service = service_fn(move |request| {
                    let bridge = bridge.clone();
                    let slot = slot.clone();
                    async move {
                        let response = bridge.forward(request, slot).await.unwrap_or_else(|| {
                            let mut denied = Response::new(Body::default());
                            *denied.status_mut() = StatusCode::NOT_FOUND;
                            denied
                        });
                        Ok::<_, Infallible>(response)
                    }
                });
                let _ = http1::Builder::new()
                    .timer(hyper_util::rt::TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(10))
                    .serve_connection(TokioIo::new(socket), service)
                    .with_upgrades()
                    .await;
            }));
        }
    }));
    Some((url, Lease { _owner: owner }))
}

fn local_path(url: &Url) -> Option<&str> {
    url.as_str()
        .strip_prefix(&url.origin().ascii_serialization())
}

fn within(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
}

async fn scoped(mut until: watch::Receiver<()>, work: impl Future<Output = ()>) {
    or(
        async {
            let _ = until.changed().await;
        },
        work,
    )
    .await
}

impl Bridge {
    async fn forward(
        &self,
        mut req: Request<Incoming>,
        slot: Arc<tokio::sync::OwnedSemaphorePermit>,
    ) -> Option<Response<Body>> {
        let h = req.headers();
        let uri = req.uri();
        let local = format!("http://{}", self.host);
        let ws = h.contains_key(header::UPGRADE);
        if uri.scheme().is_some()
            || uri.authority().is_some()
            || !within(uri.path(), &self.prefix)
            || h.get_all(header::HOST).iter().count() != 1
            || h.get(header::HOST)? != self.host.as_str()
            || h.contains_key("service-worker")
            || h.get_all(header::ORIGIN).iter().count() > 1
            || h.get(header::ORIGIN)
                .is_some_and(|o| o != "null" && o != local.as_str())
            || req.method() == hyper::Method::CONNECT
            || (ws
                && (req.method() != hyper::Method::GET
                    || !h.contains_key(header::ORIGIN)
                    || h.get_all(header::UPGRADE).iter().count() != 1
                    || !h
                        .get(header::UPGRADE)?
                        .as_bytes()
                        .eq_ignore_ascii_case(b"websocket")
                    || !h.get_all(header::CONNECTION).iter().any(|value| {
                        value.to_str().is_ok_and(|list| {
                            list.split(',')
                                .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
                        })
                    })))
        {
            return None;
        }
        let target = self.origin.join(uri.path_and_query()?.as_str()).ok()?;
        if target.origin() != self.origin.origin() || target.path() != uri.path() {
            return None;
        }
        let mut send = self.client.request(req.method().clone(), target.clone());
        for (name, value) in h {
            if matches!(
                name.as_str(),
                "accept"
                    | "accept-language"
                    | "content-type"
                    | "range"
                    | "if-range"
                    | "if-none-match"
                    | "if-modified-since"
                    | "last-event-id"
                    | "access-control-request-method"
                    | "access-control-request-headers"
            ) || ws
                && matches!(
                    name.as_str(),
                    "sec-websocket-key"
                        | "sec-websocket-version"
                        | "sec-websocket-protocol"
                        | "sec-websocket-extensions"
                )
            {
                send = send.header(name, value);
            }
        }
        let upgrade = ws.then(|| hyper::upgrade::on(&mut req));
        if ws {
            send = send
                .header(header::UPGRADE, "websocket")
                .header(header::CONNECTION, "Upgrade");
        }
        if ws || req.headers().contains_key(header::ORIGIN) {
            send = send.header(header::ORIGIN, "null");
        }
        if !ws && !matches!(*req.method(), hyper::Method::GET | hyper::Method::HEAD) {
            send = send.body(Body::wrap(req.into_body()));
        }
        let response = tokio::time::timeout(Duration::from_secs(30), send.send())
            .await
            .ok()?
            .ok()?;
        let mut out = Response::builder()
            .status(response.status())
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::REFERRER_POLICY, "no-referrer");
        for (name, value) in response.headers() {
            if matches!(
                name.as_str(),
                "content-type"
                    | "content-encoding"
                    | "content-range"
                    | "accept-ranges"
                    | "content-security-policy"
                    | "x-content-type-options"
                    | "content-disposition"
                    | "cross-origin-resource-policy"
                    | "access-control-allow-origin"
                    | "access-control-allow-methods"
                    | "access-control-allow-headers"
                    | "access-control-allow-credentials"
                    | "access-control-expose-headers"
                    | "vary"
            ) || ws
                && matches!(
                    name.as_str(),
                    "sec-websocket-accept" | "sec-websocket-protocol" | "sec-websocket-extensions"
                )
            {
                out = out.header(name, value);
            }
        }
        if let Some(location) = response.headers().get(header::LOCATION) {
            let next = target.join(location.to_str().ok()?).ok()?;
            if next.origin() != target.origin() || !within(next.path(), &self.prefix) {
                return None;
            }
            out = out.header(header::LOCATION, local_path(&next)?);
        }
        if response.status() == StatusCode::SWITCHING_PROTOCOLS {
            let peer = upgrade?;
            let mut upstream = response.upgrade().await.ok()?;
            tokio::spawn(scoped(self.until.clone(), async move {
                let _slot = slot;
                if let Ok(peer) = peer.await {
                    let _ =
                        tokio::io::copy_bidirectional(&mut TokioIo::new(peer), &mut upstream).await;
                }
            }));
            return out
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .body(Body::default())
                .ok();
        }
        out.body(response.into()).ok()
    }
}

#[cfg(test)]
#[test]
fn bridge_preserves_event_source_resume_cursor() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let source = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = Url::parse(&format!("http://{}", source.local_addr().unwrap())).unwrap();
            tokio::spawn(async move {
                let (socket, _) = source.accept().await.unwrap();
                let echo = service_fn(|request: Request<Incoming>| async move {
                    let cursor = request
                        .headers()
                        .get("last-event-id")
                        .map(|v| v.as_bytes().to_vec());
                    Ok::<_, Infallible>(Response::new(Body::from(cursor.unwrap_or_default())))
                });
                http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), echo)
                    .await
                    .unwrap();
            });
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let host = listener.local_addr().unwrap().to_string();
            let client = Client::builder().no_proxy().build().unwrap();
            let (_owner, until) = watch::channel(());
            let bridge = Arc::new(Bridge {
                client: client.clone(),
                origin,
                host: host.clone(),
                prefix: "/previews/a".into(),
                until,
            });
            tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let forward = service_fn(move |request| {
                    let bridge = bridge.clone();
                    async move {
                        let slot = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
                        Ok::<_, Infallible>(bridge.forward(request, Arc::new(slot)).await.unwrap())
                    }
                });
                http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), forward)
                    .await
                    .unwrap();
            });
            let cursor = client
                .get(format!("http://{host}/previews/a/events"))
                .header(header::ACCEPT, "text/event-stream")
                .header("last-event-id", "7")
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(cursor, "7");
        });
}

#[cfg(test)]
#[test]
fn pinned_content_is_confined_to_one_preview_and_expires_with_its_lease() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let pin = "ab".repeat(32).try_into().unwrap();
            let base = "https://127.0.0.1:9/";
            assert!(start(base, &pin, "a", "/previews/b/").await.is_none());
            let (url, lease) = start(base, &pin, "a", "/previews/a/index?q=1#top")
                .await
                .unwrap();
            assert!(url.ends_with("/previews/a/index?q=1#top"));
            let client = Client::builder()
                .no_proxy()
                .pool_max_idle_per_host(0)
                .build()
                .unwrap();
            let other = Url::parse(&url).unwrap().join("/previews/b/").unwrap();
            assert_eq!(
                client.get(other.clone()).send().await.unwrap().status(),
                StatusCode::NOT_FOUND
            );
            drop(lease);
            tokio::task::yield_now().await;
            assert!(client.get(other).send().await.is_err());
        });
}
