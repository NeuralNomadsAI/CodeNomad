use crate::backend::Backend;

const AUTHORITY: &str = "x-codenomad-backend-authority";

/// In-memory inputs for a keepalive fetch, scoped by the occurrence's HTTP client.
pub(super) struct Departure {
    pub method: String,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<String>,
}

impl Departure {
    pub fn cancel(backend: &Backend, request_id: &str) -> Option<Self> {
        let body = serde_json::json!({"requestId": request_id}).to_string();
        Self::build(backend, "creation/cancel", Some(body))
    }

    pub fn release(backend: &Backend, workspace_id: &str) -> Option<Self> {
        if !codenomad_client::history::valid_id(workspace_id) {
            return None;
        }
        Self::build(backend, workspace_id, None)
    }

    fn build(backend: &Backend, path: &str, body: Option<String>) -> Option<Self> {
        let url = format!("{}api/workspaces/{path}", backend.base);
        let mut headers = Vec::new();
        let request = if body.is_some() {
            headers.push(("content-type", "application/json".into()));
            backend.client.post(url)
        } else {
            backend.client.delete(url)
        }
        .build()
        .ok()?;
        if backend.client.relayed() {
            let value = request.headers().get(AUTHORITY)?.to_str().ok()?;
            headers.push((AUTHORITY, value.to_owned()));
        }
        Some(Self {
            method: request.method().to_string(),
            url: request.url().to_string(),
            headers,
            body,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod diagnostic_storage_web {
    use super::{AUTHORITY, Backend, Departure};
    use crate::files::test_http::Http;
    use codenomad_client::settings::servers::{RemoteServerProfile, open_profile};

    async fn relay(http: &Http) -> (RemoteServerProfile, Backend) {
        let home = http.backend.clone();
        let job = tokio::spawn(async move {
            let profile: RemoteServerProfile = serde_json::from_value(serde_json::json!({
                "id":"a", "baseUrl":"https://synthetic.example", "name":"test"
            }))
            .unwrap();
            let backend = open_profile(&home, &profile, None, None, None)
                .await
                .unwrap();
            (profile, backend)
        });
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /api/remote-servers/a/connect ")
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\n{AUTHORITY}: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "a".repeat(43)
        );
        req.send(&response, b"").await;
        job.await.unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn files_on_saved_server_are_remote_even_when_home_is_local() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let (profile, mut backend) = relay(&http).await;
            backend.workspace = "project".into();
            backend.session = "ses_test".into();
            let mut s = crate::init();
            let mut launcher = crate::launcher::Launcher::fixture();
            launcher.set_fixture_host(crate::platform::LocalHost::fixture(|| {
                crate::platform::ManagedRenewal::Denied
            }));
            launcher.saved_server =
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    profile,
                    backend.clone(),
                    "synthetic".into(),
                ));
            launcher.project = Some(crate::catalog::Project {
                id: backend.workspace.clone(),
                path: "/project".into(),
                temporary: false,
            });
            launcher.connection = Some(backend.clone());
            assert!(backend.client.relayed());
            assert!(!launcher.local_connection());
            s.screen = crate::Screen::Chat {
                launcher: Some(Box::new(launcher)),
            };
            crate::files::bind(&mut s, &backend);
            assert!(s.files.is_some());
            assert!(!crate::files::is_local(&s));
        });
    }

    #[test]
    fn departure_matches_ordinary_release_and_cancellation_for_saved_server() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let (_, mut remote) = relay(&http).await;
            for backend in [&http.backend, &remote] {
                let cancel = Departure::cancel(backend, "pending").unwrap();
                let release = Departure::release(backend, "current").unwrap();
                assert_eq!(cancel.method, "POST");
                assert_eq!(
                    cancel.url,
                    format!("{}api/workspaces/creation/cancel", backend.base)
                );
                assert_eq!(cancel.body.as_deref(), Some(r#"{"requestId":"pending"}"#));
                assert!(
                    cancel
                        .headers
                        .contains(&("content-type", "application/json".into()))
                );
                assert_eq!(release.method, "DELETE");
                assert_eq!(
                    release.url,
                    format!("{}api/workspaces/current", backend.base)
                );
                assert!(release.body.is_none());
                for (departure, ordinary) in [
                    (&cancel, backend.client.post(cancel.url.as_str())),
                    (&release, backend.client.delete(release.url.as_str())),
                ] {
                    let request = ordinary.build().unwrap();
                    let expected = request
                        .headers()
                        .get(AUTHORITY)
                        .map(|v| v.to_str().unwrap());
                    let actual = departure.headers.iter().find(|(k, _)| *k == AUTHORITY);
                    assert_eq!(expected.is_some(), backend.client.relayed());
                    assert!(actual.map(|(_, v)| v.as_str()) == expected);
                }
            }
            assert!(Departure::release(&remote, "../other").is_none());
            remote.base.clone_from(&http.backend.base);
            assert!(Departure::cancel(&remote, "pending").is_none());
            assert!(Departure::release(&remote, "current").is_none());
        });
    }
}
