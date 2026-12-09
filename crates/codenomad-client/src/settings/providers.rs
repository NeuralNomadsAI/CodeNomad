use crate::{
    backend::{Backend, read_json},
    history::{Result, valid_id},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub(crate) fn provider_change(frame: &Value) -> Option<&str> {
    let id = match frame["type"].as_str()? {
        "instance.eventStatus" if frame["status"] == "connected" => frame["instanceId"].as_str()?,
        "instance.event"
            if matches!(
                frame["event"]["type"].as_str()?,
                "integration.updated"
                    | "credential.updated"
                    | "credential.switched"
                    | "model.updated"
                    | "provider.updated"
                    | "plugin.updated"
                    | "models-dev.refreshed"
                    | "config.updated"
                    | "websearch.updated"
                    | "session.moved"
                    | "server.connected"
            ) =>
        {
            frame["instanceId"].as_str()?
        }
        _ => return None,
    };
    valid_id(id).then_some(id)
}

pub(crate) fn mission_catalog_change(frame: &Value) -> Option<&str> {
    let id = match frame["type"].as_str()? {
        "instance.event"
            if matches!(
                frame["event"]["type"].as_str()?,
                "agent.updated" | "plugin.updated" | "models-dev.refreshed"
            ) =>
        {
            frame["instanceId"].as_str()?
        }
        _ => return None,
    };
    valid_id(id).then_some(id)
}

pub(crate) async fn route_unavailable(
    response: reqwest::Response,
) -> Result<Option<reqwest::Response>> {
    match response.status() {
        reqwest::StatusCode::NOT_IMPLEMENTED => Ok(None),
        reqwest::StatusCode::NOT_FOUND => {
            let text = read_bounded_utf8(response, 8 * 1024).await?;
            if is_route_not_found_body(&text) {
                return Ok(None);
            }
            if let Ok(value) = serde_json::from_str::<Value>(&text)
                && let Some(message) = value["error"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .filter(|msg| !msg.is_empty())
            {
                return Err(message.into());
            }
            Err("Resource not found".into())
        }
        _ => Ok(Some(response.error_for_status()?)),
    }
}

async fn read_bounded_utf8(response: reqwest::Response, limit: usize) -> Result<String> {
    use futures_lite::StreamExt;
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err("Response body too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| "Invalid UTF-8 response".into())
}

pub(crate) fn is_route_not_found_body(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("404 not found") {
        return true;
    }
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    if let Some(object) = value.as_object()
        && object.len() == 1
        && object
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|msg| msg.eq_ignore_ascii_case("Not Found"))
    {
        return true;
    }
    value["statusCode"].as_u64() == Some(404)
        && value["error"]
            .as_str()
            .is_some_and(|err| err.eq_ignore_ascii_case("Not Found"))
        && value["message"]
            .as_str()
            .is_some_and(|msg| msg.starts_with("Route "))
}

pub(crate) fn encode_location_header(directory: &str) -> String {
    let json = serde_json::json!({ "directory": directory }).to_string();
    let mut out = String::with_capacity(json.len() * 2);
    for byte in json.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub struct Provider {
    pub id: String,
    pub name: String,
    pub active: Option<Account>,
}

pub struct Account {
    pub label: String,
    pub environment: bool,
    default_credential: Option<String>,
}

pub async fn providers(
    backend: &Backend,
    workspace: &str,
    session: Option<&str>,
) -> Result<Vec<Provider>> {
    if !valid_id(workspace) || session.is_some_and(|id| !valid_id(id)) {
        return Err("Invalid provider Location".into());
    }
    let base = format!("{}workspaces/{workspace}/instance/api", backend.base);
    let location = if let Some(session) = session {
        Some(super::session_directory(backend, workspace, session).await?)
    } else {
        None
    };
    let directory = location.as_deref();
    let base = base.as_str();
    let load = |kind| async move {
        let mut request = backend.client.get(format!("{base}/{kind}"));
        if let Some(directory) = directory {
            request = request.query(&[("location[directory]", directory)]);
        }
        read_json(request.send().await?.error_for_status()?).await
    };
    use futures_lite::future::zip;
    let ((integrations, providers), (models, search)) = zip(
        zip(load("integration"), load("provider")),
        zip(load("model"), load("websearch/provider")),
    )
    .await;
    let (integrations, providers, models, search) = (integrations?, providers?, models?, search?);
    let received = integrations["location"]["directory"]
        .as_str()
        .filter(|path| crate::absolute_server_path(path))
        .ok_or("Invalid provider Location")?;
    if [&providers, &models, &search]
        .iter()
        .any(|response| response["location"]["directory"] != received)
        || directory.is_some_and(|requested| !crate::same_server_path(requested, received))
    {
        return Err("Provider Location changed".into());
    }
    let mut rows = metadata(
        &integrations["data"],
        &providers["data"],
        &models["data"],
        &search["data"],
    )?;
    let pending: Vec<(usize, String, String)> = rows
        .iter()
        .enumerate()
        .filter_map(|(idx, row)| {
            let id = row.active.as_ref()?.default_credential.clone()?;
            Some((idx, row.id.clone(), id))
        })
        .collect();
    if !pending.is_empty() && accounts_available(backend).await {
        let logins = run_bounded(
            pending
                .into_iter()
                .map(|(idx, integration, cred_id)| async move {
                    let email =
                        account_login(backend, workspace, &integration, received, &cred_id).await;
                    (idx, email)
                }),
            ACCOUNT_LOOKUP_CONCURRENCY,
        )
        .await;
        for (idx, email) in logins {
            if let Some(email) = email
                && let Some(account) = &mut rows[idx].active
            {
                account.label = email;
            }
        }
    }
    Ok(rows)
}

pub(crate) const ACCOUNT_LOOKUP_CONCURRENCY: usize = 6;

pub(crate) async fn run_bounded<T, F>(futures: impl Iterator<Item = F>, limit: usize) -> Vec<T>
where
    F: std::future::Future<Output = T>,
{
    let mut futures = futures.fuse();
    let limit = limit.max(1);
    let mut active = Vec::with_capacity(limit);
    let mut results = Vec::new();
    for fut in futures.by_ref().take(limit) {
        active.push(Box::pin(fut));
    }
    std::future::poll_fn(|cx| {
        let mut idx = 0;
        while idx < active.len() {
            if let std::task::Poll::Ready(val) = active[idx].as_mut().poll(cx) {
                results.push(val);
                if let Some(next) = futures.next() {
                    active[idx] = Box::pin(next);
                } else {
                    active.swap_remove(idx);
                }
            } else {
                idx += 1;
            }
        }
        if active.is_empty() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    results
}

pub(crate) async fn accounts_available(backend: &Backend) -> bool {
    if backend.client.server_identity().is_some() {
        return backend.client.supports("integrations");
    }
    let Ok(response) = backend
        .client
        .get(format!("{}api/meta", backend.base))
        .send()
        .await
    else {
        return false;
    };
    let Ok(response) = response.error_for_status() else {
        return false;
    };
    read_json(response).await.ok().is_some_and(|meta| {
        meta["capabilities"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == "integrations"))
    })
}

async fn account_login(
    backend: &Backend,
    workspace: &str,
    integration: &str,
    directory: &str,
    credential: &str,
) -> Option<String> {
    let mut url = reqwest::Url::parse(&format!(
        "{}api/workspaces/{workspace}/provider-accounts",
        backend.base
    ))
    .ok()?;
    url.path_segments_mut().ok()?.push(integration);
    let response = backend
        .client
        .get(url)
        .query(&[("directory", directory)])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let snapshot = read_json(response).await.ok()?;
    email(&snapshot["logins"][credential])
}

fn email(value: &Value) -> Option<String> {
    let email = value.as_str()?;
    let (local, domain) = email.split_once('@')?;
    let (host, suffix) = domain.rsplit_once('.')?;
    (!local.is_empty()
        && !host.is_empty()
        && !suffix.is_empty()
        && !domain.contains('@')
        && email.encode_utf16().take(255).count() <= 254
        && !email.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| email.to_owned())
}

pub(crate) async fn workspace_directory(
    backend: &Backend,
    workspace: &str,
    session: Option<&str>,
) -> Result<String> {
    if !valid_id(workspace) || session.is_some_and(|id| !valid_id(id)) {
        return Err("Invalid provider Location".into());
    }
    if let Some(session) = session {
        return super::session_directory(backend, workspace, session).await;
    }
    let request = backend.client.get(format!(
        "{}workspaces/{workspace}/instance/api/provider",
        backend.base
    ));
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let value = read_json(request.send().await?.error_for_status()?).await?;
    value["location"]["directory"]
        .as_str()
        .filter(|path| crate::absolute_server_path(path))
        .map(str::to_owned)
        .ok_or_else(|| "Invalid provider Location".into())
}

pub(crate) fn label(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| {
            !s.is_empty() && s.chars().take(257).count() <= 256 && !s.contains(char::is_control)
        })
        .map(str::to_owned)
}

fn metadata(
    integrations: &Value,
    providers: &Value,
    models: &Value,
    search: &Value,
) -> Result<Vec<Provider>> {
    let integrations = integrations
        .as_array()
        .filter(|rows| rows.len() <= 2048)
        .ok_or("Invalid integrations")?;
    let providers = providers
        .as_array()
        .filter(|rows| rows.len() <= 2048)
        .ok_or("Invalid providers")?;
    let models: HashSet<_> = models
        .as_array()
        .ok_or("Invalid models")?
        .iter()
        .filter_map(|m| m["providerID"].as_str())
        .collect();
    let search: HashSet<_> = search
        .as_array()
        .ok_or("Invalid search providers")?
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    let mut with_models = HashSet::new();
    let mut entries = BTreeMap::new();
    for provider in providers {
        let Some(id) = label(&provider["id"]) else {
            continue;
        };
        let key = label(&provider["integrationID"]).unwrap_or_else(|| id.clone());
        if models.contains(id.as_str()) {
            with_models.insert(key.clone());
        }
        entries.entry(key.clone()).or_insert(Provider {
            name: label(&provider["name"]).unwrap_or_else(|| id.clone()),
            id: key,
            active: None,
        });
    }
    for integration in integrations {
        let Some(id) = label(&integration["id"]) else {
            continue;
        };
        let first = integration["connections"]
            .as_array()
            .and_then(|rows| rows.first());
        if first.is_none() && !entries.contains_key(&id) {
            continue;
        }
        let active = first.and_then(|entry| {
            let environment = match entry["type"].as_str()? {
                "env" => true,
                "credential" => false,
                _ => return None,
            };
            let name = label(&entry[if environment { "name" } else { "label" }])?;
            Some(Account {
                default_credential: (!environment && name == "default")
                    .then(|| label(&entry["id"]))
                    .flatten(),
                label: name,
                environment,
            })
        });
        entries.insert(
            id.clone(),
            Provider {
                name: label(&integration["name"]).unwrap_or_else(|| id.clone()),
                id,
                active,
            },
        );
    }
    let mut rows: Vec<_> = entries
        .into_values()
        .filter(|row| !search.contains(row.id.as_str()) || with_models.contains(&row.id))
        .collect();
    rows.sort_by_cached_key(|row| row.name.to_lowercase());
    Ok(rows)
}

#[cfg(test)]
#[test]
fn invalid_primary_label_never_promotes_a_secondary_account() {
    use serde_json::json;
    let rows = metadata(
        &json!([{
            "id":"provider", "connections":[
                {"type":"credential","label":"invalid\nlabel"},
                {"type":"env","name":"SECONDARY","value":"private"}
            ]
        }]),
        &json!([]),
        &json!([]),
        &json!([]),
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].active.is_none());
}

#[cfg(test)]
#[test]
fn models_exclude_search_only_and_account_login_is_display_only() {
    use serde_json::json;
    let rows = metadata(
        &json!([{"id":"search","connections":[{"type":"credential","label":"Search"}]},
            {"id":"both","connections":[{"type":"credential","id":"active","label":"default"}]}]),
        &json!([{"id":"both-models","integrationID":"both"}]),
        &json!([{"id":"model","providerID":"both-models"}]),
        &json!([{"id":"search"},{"id":"both"}]),
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]
            .active
            .as_ref()
            .unwrap()
            .default_credential
            .as_deref(),
        Some("active")
    );
    assert_eq!(
        email(&json!("user@example.test")).as_deref(),
        Some("user@example.test")
    );
    assert!(email(&json!("user@example.test\nhidden")).is_none());
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn run_bounded_handles_limit_zero_fewer_items_out_of_order_and_non_fused_iterators() {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use tokio::sync::Notify;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // limit == 0 is clamped to 1 and still completes all items.
        let zero_limit = run_bounded((0..3usize).map(|i| async move { i * 10 }), 0).await;
        assert_eq!(zero_limit, vec![0, 10, 20]);

        // Empty and fewer-than-limit inputs complete cleanly.
        let empty: Vec<usize> =
            run_bounded(std::iter::empty::<std::future::Ready<usize>>(), 6).await;
        assert!(empty.is_empty());
        let fewer = run_bounded((0..2usize).map(|i| async move { i + 1 }), 6).await;
        assert_eq!(fewer, vec![1, 2]);

        // Out-of-order completion: task 0 waits until task 1 notifies it.
        let release = Arc::new(Notify::new());
        let release0 = Arc::clone(&release);
        let release1 = Arc::clone(&release);
        let tasks: Vec<Pin<Box<dyn Future<Output = usize>>>> = vec![
            Box::pin(async move {
                let res =
                    tokio::time::timeout(std::time::Duration::from_secs(2), release0.notified())
                        .await;
                assert!(
                    res.is_ok(),
                    "task 1 should run concurrently and release task 0"
                );
                0
            }),
            Box::pin(async move {
                release1.notify_one();
                1
            }),
        ];
        let out_of_order = run_bounded(tasks.into_iter(), 2).await;
        assert_eq!(out_of_order, vec![1, 0]);

        // Non-fused iterator: yields Some(1), None, then would yield Some(99) if polled again.
        struct NonFused(u8);
        impl Iterator for NonFused {
            type Item = std::future::Ready<usize>;
            fn next(&mut self) -> Option<Self::Item> {
                let step = self.0;
                self.0 += 1;
                match step {
                    0 => Some(std::future::ready(1)),
                    1 => None,
                    2 => Some(std::future::ready(99)),
                    _ => None,
                }
            }
        }
        let fused_out = run_bounded(NonFused(0), 2).await;
        assert_eq!(fused_out, vec![1]);
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn accounts_available_and_providers_handle_missing_capability_unattested_fallback_and_partial_errors()
 {
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let meta_hits = Arc::new(AtomicUsize::new(0));
        let account_hits = Arc::new(AtomicUsize::new(0));

        let integrations_body = json!({
            "location": { "directory": "/repo" },
            "data": [
                {
                    "id": "prov-ok",
                    "name": "Provider OK",
                    "connections": [{ "type": "credential", "id": "cred-ok", "label": "default" }]
                },
                {
                    "id": "prov-err",
                    "name": "Provider Err",
                    "connections": [{ "type": "credential", "id": "cred-err", "label": "default" }]
                }
            ]
        })
        .to_string();
        let empty_body = json!({ "location": { "directory": "/repo" }, "data": [] }).to_string();

        let mh = Arc::clone(&meta_hits);
        let ah = Arc::clone(&account_hits);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mh = Arc::clone(&mh);
                let ah = Arc::clone(&ah);
                let integrations_body = integrations_body.clone();
                let empty_body = empty_body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("");
                    let (status, body) = if path.starts_with("/api/meta") {
                        mh.fetch_add(1, Ordering::SeqCst);
                        (
                            "200 OK",
                            json!({ "capabilities": ["integrations"] }).to_string(),
                        )
                    } else if path.starts_with("/workspaces/ws1/instance/api/integration") {
                        ("200 OK", integrations_body)
                    } else if path.starts_with("/workspaces/ws1/instance/api/") {
                        ("200 OK", empty_body)
                    } else if path.starts_with("/api/workspaces/ws1/provider-accounts/prov-err") {
                        ah.fetch_add(1, Ordering::SeqCst);
                        ("500 Internal Server Error", "{}".to_owned())
                    } else if path.starts_with("/api/workspaces/ws1/provider-accounts/prov-ok") {
                        ah.fetch_add(1, Ordering::SeqCst);
                        (
                            "200 OK",
                            json!({ "logins": { "cred-ok": "ok@example.test" } }).to_string(),
                        )
                    } else {
                        ("404 Not Found", "{}".to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        // 1. Attested client lacking "integrations" skips /api/meta and /provider-accounts.
        let no_cap = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        assert!(no_cap.client.attest("srv-test", vec!["other".into()]));
        assert!(!accounts_available(&no_cap).await);
        let rows_no_cap = providers(&no_cap, "ws1", None).await.unwrap();
        assert_eq!(rows_no_cap.len(), 2);
        assert_eq!(meta_hits.load(Ordering::SeqCst), 0);
        assert_eq!(account_hits.load(Ordering::SeqCst), 0);
        assert_eq!(
            rows_no_cap[0].active.as_ref().map(|a| a.label.as_str()),
            Some("default")
        );

        // 2. Unattested client falls back to /api/meta; HTTP 500 on one provider keeps sibling login.
        let unattested = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        assert!(accounts_available(&unattested).await);
        assert_eq!(meta_hits.load(Ordering::SeqCst), 1);
        let rows = providers(&unattested, "ws1", None).await.unwrap();
        server.abort();
        assert_eq!(meta_hits.load(Ordering::SeqCst), 2);
        assert_eq!(account_hits.load(Ordering::SeqCst), 2);
        let ok_row = rows.iter().find(|r| r.id == "prov-ok").unwrap();
        let err_row = rows.iter().find(|r| r.id == "prov-err").unwrap();
        assert_eq!(
            ok_row.active.as_ref().map(|a| a.label.as_str()),
            Some("ok@example.test")
        );
        assert_eq!(
            err_row.active.as_ref().map(|a| a.label.as_str()),
            Some("default")
        );
    });
}
