use super::*;
use crate::files::test_http::Http;

const SESSION: &str = "direct-session";
const A: &str = "http://localhost:3000/a";
const NEXT: &str = "http://localhost:3000/a/next";
const B: &str = "http://localhost:3000/b";

fn runtime(bytes: &[u8]) -> Runtime<State> {
    let mut s = test_state();
    s.preview.hydrate_history(bytes);
    Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(true, 1.0))
}

fn open(rt: &mut Runtime<State>, backend: &Backend, url: Option<&str>) {
    rt.update(|s, tx| {
        open_docked_preview(s, SESSION, "direct", url, None, Some(backend.clone()), tx);
    });
}

fn save(s: &State) -> Vec<u8> {
    persistence::encode(&persistence::snapshot_entries(&s.preview))
}

#[test]
fn each_server_recovers_its_own_back_list_after_restart() {
    let a = Http::attested("server-a", &[]);
    let b = Http::attested("server-b", &[]);
    let mut rt = runtime(&[]);
    open(&mut rt, &a.backend, Some(A));
    open(&mut rt, &a.backend, Some(NEXT));
    rt.update(close_active);
    open(&mut rt, &b.backend, None);
    assert_eq!(
        rt.state.preview.sessions[SESSION].target_url,
        DEFAULT_PREVIEW_URL
    );
    assert!(!rt.state.preview.sessions[SESSION].history.can_back());
    open(&mut rt, &b.backend, Some(B));
    rt.update(close_active);

    let mut restored = runtime(&save(&rt.state));
    let restarted = Http::attested("server-a", &[]);
    open(&mut restored, &restarted.backend, None);
    assert_eq!(
        restored.state.preview.sessions[SESSION].history.urls(),
        [A, NEXT]
    );
    restored.update(close_active);
    open(&mut restored, &b.backend, None);
    assert_eq!(
        restored.state.preview.sessions[SESSION].history.urls(),
        [DEFAULT_PREVIEW_URL, B]
    );
}

#[test]
fn deletion_keeps_the_other_servers_closed_and_saved_history() {
    let a = Http::attested("server-a", &[]);
    let b = Http::attested("server-b", &[]);
    let mut rt = runtime(&[]);
    open(&mut rt, &a.backend, Some(A));
    rt.update(close_active);
    on_catalogue_session_deleted(&mut rt.state, SESSION, "other", &b.backend);
    assert_eq!(rt.state.preview.sessions[SESSION].target_url, A);
    open(&mut rt, &b.backend, Some(B));
    assert_eq!(rt.state.preview.sessions[SESSION].history.urls(), [B]);
    let mut restored = runtime(&save(&rt.state));
    open(&mut restored, &b.backend, None);
    on_session_deleted(&mut restored.state, SESSION, &(&a.backend).into());
    assert_eq!(restored.state.preview.sessions[SESSION].target_url, B);
    let mut last = runtime(&save(&restored.state));
    open(&mut last, &a.backend, None);
    assert_eq!(
        last.state.preview.sessions[SESSION].target_url,
        DEFAULT_PREVIEW_URL
    );
    last.update(close_active);
    open(&mut last, &b.backend, None);
    assert_eq!(last.state.preview.sessions[SESSION].target_url, B);
}

#[test]
fn a_conflicting_tab_only_switches_histories_after_explicit_transfer() {
    let a = Http::attested("server-a", &[]);
    let b = Http::attested("server-b", &[]);
    let mut rt = runtime(&[]);
    open(&mut rt, &a.backend, Some(A));
    let revision = rt.state.preview.owners.get(SESSION).unwrap().revision;
    for (transfer, expected) in [(None, A), (Some(revision), B)] {
        rt.update(|s, tx| {
            open_docked_preview(
                s,
                SESSION,
                "second",
                Some(B),
                transfer,
                Some(b.backend.clone()),
                tx,
            );
        });
        assert_eq!(
            rt.state.preview.sessions[SESSION].history.urls(),
            [expected]
        );
    }
    let mut restored = runtime(&save(&rt.state));
    open(&mut restored, &a.backend, None);
    assert_eq!(restored.state.preview.sessions[SESSION].history.urls(), [A]);
}

#[test]
fn a_server_cannot_claim_an_unattributed_address() {
    let bytes = persistence::encode(&[persistence::SavedSession {
        session_id: SESSION.into(),
        entries: vec![A.into()],
        index: 0,
        updated_at: 4,
    }]);
    let b = Http::attested("server-b", &[]);
    let mut rt = runtime(&bytes);
    open(&mut rt, &b.backend, None);
    assert_eq!(
        rt.state.preview.sessions[SESSION].target_url,
        DEFAULT_PREVIEW_URL
    );
    assert!(
        persistence::decode(&save(&rt.state))
            .iter()
            .any(|(key, history, _)| key == SESSION && history.current() == Some(A))
    );
}

#[test]
fn opening_a_saved_server_never_sends_the_home_address_to_its_relay() {
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    let host = Http::attested("same-id", &[]);
    let mut rt = runtime(&[]);
    open(&mut rt, &host.backend, Some(A));
    rt.update(close_active);

    // Both endpoints report the same ID. Only the saved-server route distinguishes them.
    let relay = platform::block_on(async {
        let home = host.backend.clone();
        let profile = RemoteServerProfile {
            id: "studio".into(),
            name: "Studio".into(),
            base_url: home.base.clone(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let admit = tokio::spawn(async move { admit_profile(&home, &profile).await });
        let request = host.accept().await;
        assert!(
            request
                .header
                .starts_with("GET /api/backends/studio/api/meta ")
        );
        let body = br#"{"serverId":"same-id","apiContract":1}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            "a".repeat(43),
            body.len()
        );
        request.send(&header, body).await;
        crate::files::test_http::wait(admit).await.unwrap().unwrap()
    });
    open(&mut rt, &relay, None);
    platform::block_on(async {
        let request = host.accept().await;
        assert!(
            request
                .header
                .starts_with("POST /api/backends/studio/preview-capabilities ")
        );
        assert_eq!(request.body["url"], "http://localhost:3000/");
        request.reply(503, serde_json::json!({})).await;
    });
}
