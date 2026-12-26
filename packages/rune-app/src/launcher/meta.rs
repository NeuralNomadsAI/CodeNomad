use super::VersionMeta;
use crate::{State, backend::Backend, platform};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::{Owner, info::metadata},
};
use std::time::Duration;

const STARTUP_RETRY_MS: [u64; 4] = [2_000, 4_000, 8_000, 16_000];
const REFRESH_INTERVAL_MS: u64 = 10 * 60 * 1_000;

#[derive(Default)]
pub(crate) struct Refresh {
    owner: Option<(String, Option<u64>, bool)>,
    flight: Option<(Sender<()>, Receiver<Option<VersionMeta>>)>,
    server_revision: Option<u64>,
    confirmed_revision: Option<u64>,
    delayed: bool,
    home_owner: Option<(String, bool)>,
    home_flight: Option<(String, Sender<()>, Receiver<Option<VersionMeta>>)>,
    home_retry_count: usize,
    retry_count: usize,
    pub(super) direct: Option<VersionMeta>,
}

pub(super) fn invalidate_sidecar_access(s: &mut State) {
    s.version_refresh.server_revision = None;
    s.version_refresh.confirmed_revision = None;
}

impl Refresh {
    pub(super) fn sidecar_access_current(&self, l: &super::Launcher) -> bool {
        l.connection.as_ref().is_some_and(|backend| {
            self.owner.as_ref().is_some_and(|(id, generation, _)| {
                id == &backend.client_id && *generation == Some(l.connection_generation)
            }) && self.confirmed_revision
                == Some(backend.client.preferences_revision(Owner::Server))
        })
    }
}

/// The server the window shows, which is not always the one that updates this application.
fn shown_backend(s: &State) -> Option<Backend> {
    match s.screen.launcher() {
        Some(l) => l.connection.clone(),
        None => crate::settings::bound_backend(s),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn observe_feed(s: &mut State, client_id: &str, meta: Option<&VersionMeta>) -> bool {
    let own = super::update_backend(s);
    if own.as_ref().is_none_or(|own| own.client_id != client_id) {
        return false;
    }
    let confirmed =
        meta.is_some() && super::desktop_updates::install_allowed(s, own.as_ref(), meta);
    s.desktop_updates
        .observe_feed(meta.and_then(|m| m.update_feed.as_deref()), confirmed)
}

#[cfg(target_arch = "wasm32")]
fn observe_feed(_: &mut State, _: &str, _: Option<&VersionMeta>) -> bool {
    false
}

fn fetch(s: &mut State, backend: crate::backend::Backend, delay_ms: u64) {
    let (cancel, cancelled) = bounded(1);
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    s.version_refresh.delayed = delay_ms != 0;
    if delay_ms == 0 {
        s.version_refresh.server_revision =
            Some(backend.client.preferences_revision(Owner::Server));
    }
    s.version_refresh.flight = Some((cancel, rx));
    platform::spawn(async move {
        let next = platform::reads::cancellable(&cancelled, async {
            if delay_ms != 0 {
                platform::sleep(Duration::from_millis(delay_ms)).await;
            }
            metadata(&backend)
                .await
                .ok()
                .and_then(|value| VersionMeta::from_json(&value))
        })
        .await;
        if let Some(next) = next
            && out.try_send(next).is_ok()
        {
            wake();
        }
    });
}

pub(super) fn sync(s: &mut State) -> bool {
    sync_with_attested(s, None)
}

pub(super) fn sync_with_attested(s: &mut State, attested: Option<VersionMeta>) -> bool {
    let backend = shown_backend(s).filter(|_| {
        s.screen
            .launcher()
            .is_none_or(|l| l.connection_generation != 0)
    });
    let multi_backend = crate::settings::multi_backend(s);
    let owner = backend.as_ref().map(|backend| {
        (
            backend.client_id.clone(),
            s.screen.launcher().map(|l| l.connection_generation),
            multi_backend,
        )
    });
    if s.version_refresh.owner != owner {
        let same_backend = s
            .version_refresh
            .owner
            .as_ref()
            .zip(owner.as_ref())
            .is_some_and(|((a_id, a_gen, _), (b_id, b_gen, _))| a_id == b_id && a_gen == b_gen);
        let direct = if same_backend {
            s.version_refresh.direct.clone()
        } else {
            None
        };
        let home_owner = s.version_refresh.home_owner.clone();
        let home_flight = s.version_refresh.home_flight.take();
        let home_retry_count = s.version_refresh.home_retry_count;
        *s.version_refresh = Refresh {
            owner,
            home_owner,
            home_flight,
            home_retry_count,
            direct,
            ..Refresh::default()
        };
        if let Some(backend) = backend {
            if let Some(meta) = attested {
                let revision = backend.client.preferences_revision(Owner::Server);
                s.version_refresh.server_revision = Some(revision);
                s.version_refresh.confirmed_revision = Some(revision);
                observe_feed(s, &backend.client_id, Some(&meta));
                if let Some(delay) =
                    next_refresh_delay_ms(Some(&meta), false, &mut s.version_refresh.retry_count)
                {
                    fetch(s, backend, delay);
                }
            } else {
                fetch(s, backend, 0);
            }
        }
        return true;
    }
    false
}

fn next_home_retry_delay_ms(retry_count: &mut usize) -> Option<u64> {
    let i = *retry_count;
    let delay = STARTUP_RETRY_MS.get(i).copied()?;
    *retry_count = i + 1;
    Some(delay)
}

fn fetch_home(s: &mut State, backend: crate::backend::Backend, delay_ms: u64) {
    let client_id = backend.client_id.clone();
    let (cancel, cancelled) = bounded(1);
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    s.version_refresh.home_flight = Some((client_id, cancel, rx));
    platform::spawn(async move {
        let next = platform::reads::cancellable(&cancelled, async {
            if delay_ms != 0 {
                platform::sleep(Duration::from_millis(delay_ms)).await;
            }
            metadata(&backend)
                .await
                .ok()
                .and_then(|value| VersionMeta::from_json(&value))
        })
        .await;
        if let Some(next) = next
            && out.try_send(next).is_ok()
        {
            wake();
        }
    });
}

fn poll_home_meta(s: &mut State) -> bool {
    let multi_backend = crate::settings::multi_backend(s);
    let Some((home, known, stale_multi)) = s
        .screen
        .launcher()
        .and_then(super::saved_server::home_connection)
        .map(|(backend, meta)| {
            (
                backend.clone(),
                meta.cloned(),
                multi_backend && meta.is_some_and(|m| !m.allows_servers()),
            )
        })
    else {
        s.version_refresh.home_owner = None;
        s.version_refresh.home_flight = None;
        s.version_refresh.home_retry_count = 0;
        return false;
    };
    let missing = known.is_none();
    let next_owner = (home.client_id.clone(), multi_backend);
    if s.version_refresh.home_owner.as_ref() != Some(&next_owner) {
        let had_owner = s.version_refresh.home_owner.is_some();
        s.version_refresh.home_owner = Some(next_owner);
        s.version_refresh.home_retry_count = 0;
        if missing || stale_multi || had_owner {
            fetch_home(s, home, 0);
            return true;
        }
        s.version_refresh.home_flight = None;
        // Releases for this computer are announced while a saved server is shown.
        if let Some(delay) = next_refresh_delay_ms(
            known.as_ref(),
            false,
            &mut s.version_refresh.home_retry_count,
        ) {
            fetch_home(s, home, delay);
        }
        return false;
    }
    let received = s
        .version_refresh
        .home_flight
        .as_ref()
        .and_then(|(owner, _, rx)| match rx.try_recv() {
            Ok(meta) => Some((owner.clone(), meta)),
            Err(TryRecvError::Closed) => Some((owner.clone(), None)),
            Err(TryRecvError::Empty) => None,
        });
    let Some((owner, meta)) = received else {
        return false;
    };
    s.version_refresh.home_flight = None;
    let feed_changed = observe_feed(s, &owner, meta.as_ref());
    if let Some(meta) = meta {
        if let Some(delay) =
            next_refresh_delay_ms(Some(&meta), false, &mut s.version_refresh.home_retry_count)
        {
            fetch_home(s, home, delay);
        }
        return s
            .screen
            .launcher_mut()
            .is_some_and(|l| super::saved_server::set_home_version_meta(l, &owner, meta))
            | feed_changed;
    }
    let delay = if missing || stale_multi {
        next_home_retry_delay_ms(&mut s.version_refresh.home_retry_count)
    } else {
        Some(REFRESH_INTERVAL_MS)
    };
    if let Some(delay) = delay {
        fetch_home(s, home, delay);
        return true;
    }
    feed_changed
}

fn next_refresh_delay_ms(
    next: Option<&VersionMeta>,
    missing_meta: bool,
    retry_count: &mut usize,
) -> Option<u64> {
    match next {
        Some(next) if next.update_pending => {
            let i = *retry_count;
            *retry_count = (i + 1).min(STARTUP_RETRY_MS.len());
            Some(
                STARTUP_RETRY_MS
                    .get(i)
                    .copied()
                    .unwrap_or(REFRESH_INTERVAL_MS),
            )
        }
        Some(next) => {
            *retry_count = 0;
            (next.update_feed.is_some() || next.update.is_some()).then_some(REFRESH_INTERVAL_MS)
        }
        None if missing_meta => {
            let i = *retry_count;
            *retry_count = (i + 1).min(STARTUP_RETRY_MS.len());
            Some(
                STARTUP_RETRY_MS
                    .get(i)
                    .copied()
                    .unwrap_or(REFRESH_INTERVAL_MS),
            )
        }
        None => Some(REFRESH_INTERVAL_MS),
    }
}

pub(super) fn poll(s: &mut State) -> bool {
    let home_changed = poll_home_meta(s);
    if sync(s) {
        return true;
    }
    if let Some(backend) = stale_sidecar_host(s) {
        // Preempt a scheduled retry; coalesce invalidations behind an active read.
        if !s.version_refresh.delayed
            && let Some((_, flight)) = &s.version_refresh.flight
            && flight.is_empty()
            && !flight.is_closed()
        {
            return home_changed;
        }
        let backend = backend.clone();
        fetch(s, backend, 0);
        return true;
    }
    let Some((_, flight)) = s.version_refresh.flight.as_ref() else {
        return home_changed;
    };
    let next = match flight.try_recv() {
        Ok(next) => next,
        Err(TryRecvError::Closed) => None,
        Err(TryRecvError::Empty) => return home_changed,
    };
    s.version_refresh.flight = None;
    let backend = shown_backend(s);
    let feed_changed = backend
        .as_ref()
        .is_some_and(|b| observe_feed(s, &b.client_id, next.as_ref()));
    let missing_meta = match s.screen.launcher() {
        Some(l) => {
            l.version_meta.is_none()
                || (super::sidecars_supported(l)
                    && l.version_meta.as_ref().and_then(|meta| meta.local_request) != Some(true)
                    && !s.version_refresh.sidecar_access_current(l))
        }
        None => s.version_refresh.direct.is_none(),
    };
    let delay = next_refresh_delay_ms(
        next.as_ref(),
        missing_meta,
        &mut s.version_refresh.retry_count,
    );
    if let Some(delay) = delay
        && let Some(backend) = backend
    {
        // The server owns release discovery. Refresh only its cached metadata.
        fetch(s, backend, delay);
    }
    let Some(next) = next else {
        return home_changed | feed_changed;
    };
    // Keep display metadata on failure, but only a successful read can renew the grant.
    let access_changed = s.version_refresh.confirmed_revision != s.version_refresh.server_revision;
    s.version_refresh.confirmed_revision = s.version_refresh.server_revision;
    let value = match s.screen.launcher_mut() {
        Some(l) => &mut l.version_meta,
        None => &mut s.version_refresh.direct,
    };
    if value.as_ref() == Some(&next) {
        return home_changed | feed_changed | access_changed;
    }
    *value = Some(next);
    true
}

fn stale_sidecar_host(s: &State) -> Option<&crate::backend::Backend> {
    let l = s.screen.launcher()?;
    let backend = l.connection.as_ref()?;
    (l.connection_generation != 0
        && l.project.is_none()
        && l.version_meta.as_ref().and_then(|m| m.local_request) != Some(true)
        && s.version_refresh.server_revision
            != Some(backend.client.preferences_revision(Owner::Server))
        && super::sidecars_supported(l))
    .then_some(backend)
}

#[cfg(test)]
pub(super) fn flight_generation(s: &State) -> Option<u64> {
    s.version_refresh.flight.as_ref()?;
    s.version_refresh.owner.as_ref()?.1
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn fixture_reply(s: &mut State, value: Option<serde_json::Value>) {
    let backend = shown_backend(s).unwrap();
    let generation = s.screen.launcher().map(|l| l.connection_generation);
    s.version_refresh.owner = Some((
        backend.client_id,
        generation,
        crate::settings::multi_backend(s),
    ));
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(value.as_ref().and_then(VersionMeta::from_json))
        .unwrap();
    s.version_refresh.flight = Some((cancel, reply));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn direct_sidecar_access_requires_a_current_successful_probe() {
    use crate::{
        files::test_http::{Http, wait},
        launcher::Launcher,
    };
    use serde_json::json;
    platform::block_on(async {
        let http = Http::new().await;
        let meta = json!({"serverId":"direct","apiContract":1,"capabilities":["sidecars"],
                          "localRequest":false,"sidecarsAllowed":true});
        http.backend.client.require_attestation();
        let (watch, task) = codenomad_client::settings::PreferencesWatch::task(
            http.backend.clone(),
            None,
            std::sync::Arc::new(|| {}),
        );
        platform::spawn(task);
        let probe = http.accept().await;
        assert!(probe.header.starts_with("GET /api/meta "));
        probe.reply(200, meta.clone()).await;
        let mut events = http.accept().await;
        assert!(events.header.starts_with("GET /api/events"));
        events
            .send_open(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                b": ok\n\n",
            )
            .await;
        wait(async {
            while !watch.is_connected() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        let mut l = Launcher::fixture();
        l.server_id = Some("direct".into());
        l.connection = Some(http.backend.clone());
        l.connection_generation = 1;
        l.version_meta = VersionMeta::from_json(&meta);
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(l));
        let allowed = super::remote_sidecars::content_allowed;
        sync_with_attested(&mut s, VersionMeta::from_json(&meta));
        assert!(allowed(&s));
        let revision = || http.backend.client.preferences_revision(Owner::Server);
        let initial = revision();
        events
            .send_open(
                "",
                b"data: {\"type\":\"storage.configChanged\",\"owner\":\"server\",\"value\":{}}\n\n",
            )
            .await;
        wait(async {
            while revision() == initial {
                tokio::task::yield_now().await;
            }
        })
        .await;
        let before_poll = allowed(&s);
        poll(&mut s);
        let request = http.accept().await;
        let pending = allowed(&s);
        request.reply(503, json!({})).await;
        wait(async {
            while !s.version_refresh.delayed {
                poll(&mut s);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            (before_poll, pending, allowed(&s)),
            (false, false, false),
            "invalidated, pending and failed probes"
        );
        invalidate_sidecar_access(&mut s);
        poll(&mut s);
        http.accept().await.reply(200, meta).await;
        wait(async {
            while !allowed(&s) {
                poll(&mut s);
                tokio::task::yield_now().await;
            }
        })
        .await;
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn multi_backend_toggle_reprobes_meta_without_clobbering_current_meta() {
    let mut s = crate::init();
    let mut launcher = super::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend);
    launcher.connection_generation = 1;
    let initial = VersionMeta {
        servers_usable: Some(false),
        local_request: Some(false),
        ..Default::default()
    };
    launcher.version_meta = Some(initial.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );

    assert!(sync(&mut s));
    assert!(!sync(&mut s), "unchanged multi_backend must not refetch");
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial)
    );

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );
    assert!(
        sync(&mut s),
        "enabling multi_backend must re-probe /api/meta"
    );
    assert!(s.version_refresh.flight.is_some());
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial),
        "re-probing must not clobber existing version_meta while in flight"
    );
    assert!(!sync(&mut s));

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );
    assert!(
        sync(&mut s),
        "disabling multi_backend must also re-probe /api/meta"
    );
    assert_eq!(
        s.screen.launcher().unwrap().version_meta.as_ref(),
        Some(&initial)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn attested_meta_avoids_redundant_immediate_fetch_until_multi_backend_changes() {
    let mut s = crate::init();
    let mut launcher = super::Launcher::fixture();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(backend);
    launcher.connection_generation = 1;
    let attested = VersionMeta {
        server_version: Some("2.0.0".into()),
        servers_usable: Some(true),
        local_request: Some(true),
        ..Default::default()
    };
    launcher.version_meta = Some(attested.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );

    assert!(sync_with_attested(&mut s, Some(attested.clone())));
    assert!(
        s.version_refresh.flight.is_none(),
        "attested meta without update feed must skip redundant immediate /api/meta fetch"
    );
    assert!(
        !sync(&mut s),
        "subsequent poll sync must not start a redundant /api/meta fetch"
    );
    assert!(s.version_refresh.flight.is_none());

    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );
    assert!(
        sync(&mut s),
        "toggling multiBackend must still re-probe /api/meta"
    );
    assert!(s.version_refresh.flight.is_some());
}

#[cfg(test)]
#[test]
fn missing_initial_meta_retries_with_bounded_startup_backoff_and_resets_on_success() {
    let mut retries = 0;
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(2_000));
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(4_000));
    assert_eq!(next_refresh_delay_ms(None, true, &mut retries), Some(8_000));
    assert_eq!(
        next_refresh_delay_ms(None, true, &mut retries),
        Some(16_000)
    );
    assert_eq!(
        next_refresh_delay_ms(None, true, &mut retries),
        Some(REFRESH_INTERVAL_MS)
    );
    assert_eq!(retries, STARTUP_RETRY_MS.len());

    let loaded = VersionMeta::fixture_local_servers();
    assert_eq!(
        next_refresh_delay_ms(Some(&loaded), false, &mut retries),
        None
    );
    assert_eq!(retries, 0);
    assert_eq!(
        next_refresh_delay_ms(None, false, &mut retries),
        Some(REFRESH_INTERVAL_MS)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn home_meta_reprobes_stale_pre_toggle_meta_when_multi_backend_enabled_and_preserves_existing_meta()
{
    use codenomad_client::settings::servers::RemoteServerProfile;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = serde_json::json!({
                "localRequest": true,
                "capabilities": ["saved-profile-open"],
                "servers": {
                    "usable": true,
                    "manageable": true,
                    "secretEntryAllowed": true
                }
            })
            .to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    let mut s = crate::init();
    let home_backend =
        crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let remote_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let stale = VersionMeta {
        servers_usable: Some(false),
        local_request: Some(true),
        ..Default::default()
    };
    let mut launcher = super::Launcher::fixture();
    launcher.connection = Some(home_backend.clone());
    launcher.server_id = Some("srv-home".into());
    launcher.connection_generation = 1;
    launcher.version_meta = Some(stale.clone());
    let profile = RemoteServerProfile {
        id: "srv-remote".into(),
        name: "Studio".into(),
        base_url: "https://studio.local:9899".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    super::saved_server::activate(
        &mut launcher,
        Some(super::saved_server::Selection::fixture_connected(
            profile,
            remote_backend,
            "srv-remote-id".into(),
        )),
    );
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );

    // First poll detects stale pre-toggle meta while multiBackend=true and starts re-probe
    // without clobbering existing home_server.version_meta while in flight.
    assert!(poll_home_meta(&mut s));
    assert!(s.version_refresh.home_flight.is_some());
    assert_eq!(
        super::saved_server::host_version_meta(s.screen.launcher().unwrap()),
        Some(&stale),
        "re-probing must preserve existing home version_meta while in flight"
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    while !super::saved_server::host_version_meta(s.screen.launcher().unwrap())
        .is_some_and(VersionMeta::allows_saved_profile_open)
    {
        assert!(
            Instant::now() < deadline,
            "home_server version_meta never updated after multi_backend re-probe"
        );
        poll_home_meta(&mut s);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        super::saved_server::host_version_meta(s.screen.launcher().unwrap())
            .is_some_and(VersionMeta::allows_server_add)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn home_meta_retries_transient_failure_with_bounded_backoff_and_succeeds() {
    use codenomad_client::settings::servers::RemoteServerProfile;

    let mut retries = 0;
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(2_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(4_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(8_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), Some(16_000));
    assert_eq!(next_home_retry_delay_ms(&mut retries), None);

    let mut s = crate::init();
    let home_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let home_id = home_backend.client_id.clone();
    let remote_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
    let mut launcher = super::Launcher::fixture();
    launcher.connection = Some(home_backend);
    launcher.server_id = Some("srv-home".into());
    launcher.connection_generation = 1;
    launcher.version_meta = None;
    let profile = RemoteServerProfile {
        id: "srv-remote".into(),
        name: "Studio".into(),
        base_url: "https://studio.local:9899".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    super::saved_server::activate(
        &mut launcher,
        Some(super::saved_server::Selection::fixture_connected(
            profile,
            remote_backend,
            "srv-remote-id".into(),
        )),
    );
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );

    // Seed an in-flight home probe that fails transiently (`None`).
    s.version_refresh.home_owner = Some((home_id.clone(), true));
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(None).unwrap();
    s.version_refresh.home_flight = Some((home_id.clone(), cancel, reply));

    assert!(
        poll_home_meta(&mut s),
        "transient home /api/meta failure must schedule a bounded retry"
    );
    assert_eq!(s.version_refresh.home_retry_count, 1);
    assert!(s.version_refresh.home_flight.is_some());

    // Deliver a valid VersionMeta on the retry flight -> populates home_server and resets retry count.
    let expected = VersionMeta::fixture_local_servers();
    let (cancel2, _cancelled2) = bounded(1);
    let (send2, reply2) = bounded(1);
    send2.try_send(Some(expected.clone())).unwrap();
    s.version_refresh.home_flight = Some((home_id, cancel2, reply2));

    assert!(poll_home_meta(&mut s));
    assert_eq!(s.version_refresh.home_retry_count, 0);
    assert_eq!(
        super::saved_server::host_version_meta(s.screen.launcher().unwrap()),
        Some(&expected)
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn releases_for_this_computer_stay_followed_while_a_saved_server_is_shown() {
    let mut s = crate::init();
    let mut launcher = super::Launcher::fixture();
    launcher.connection =
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    launcher.server_id = Some("srv-home".into());
    launcher.version_meta = Some(VersionMeta {
        update_feed: Some("stable".into()),
        ..VersionMeta::fixture_local_servers()
    });
    launcher.show_fixture_remote();
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    poll_home_meta(&mut s);
    assert!(s.version_refresh.home_flight.is_some());

    let id = s.version_refresh.home_owner.clone().unwrap().0;
    let (cancel, _cancelled) = bounded(1);
    let (send, reply) = bounded(1);
    send.try_send(None).unwrap();
    s.version_refresh.home_flight = Some((id, cancel, reply));
    poll_home_meta(&mut s);
    assert!(
        s.version_refresh.home_flight.is_some(),
        "one failed read must not end the refresh"
    );
}
