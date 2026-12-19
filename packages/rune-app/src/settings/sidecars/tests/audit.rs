use super::*;
use crate::{
    files::test_http::{Http, wait},
    platform::block_on,
    settings::ServerOwner,
};
use serde_json::{Value, json};

fn docs() -> Value {
    json!({"id":"docs", "kind":"port", "name":"Docs", "port":3000, "insecure":false,
           "prefixMode":"strip", "status":"running", "createdAt":"t", "updatedAt":"t"})
}

fn meta() -> Value {
    json!({"apiContract":1, "serverId":"host", "capabilities":["sidecars"], "localRequest":true})
}

async fn fixture() -> (Http, Preferences) {
    let mut http = Http::new().await;
    http.backend.workspace.clear();
    http.backend.session.clear();
    let backend = http.backend.clone();
    let attest = tokio::spawn(async move { backend.attest_server().await });
    http.accept().await.reply(200, meta()).await;
    wait(attest).await.unwrap().unwrap();
    let mut prefs = Preferences::default();
    prefs.backend = Some(http.backend.clone());
    prefs
        .sidecars
        .seed_for_test_with_owner(&http.backend.client_id, vec![]);
    (http, prefs)
}

async fn until(mut done: impl FnMut() -> bool) {
    wait(async {
        while !done() {
            tokio::task::yield_now().await;
        }
    })
    .await
}

fn start_add(prefs: &Preferences) -> SideCarsSection {
    let binding = (
        ServerOwner::from_backend(prefs.backend.as_ref().unwrap()),
        prefs.binding_epoch(),
    );
    let mut section = SideCarsSection::default();
    section.sync_form_draft_rev();
    section.name = TextEdit::new("Docs");
    section.record_form_binding(Some(binding.clone()));
    section.submit(prefs, Some(binding));
    assert!(section.busy());
    section
}

async fn finish_read(http: &Http, prefs: &mut Preferences, items: Value) {
    let read = http.accept().await;
    assert!(read.header.starts_with("GET /api/sidecars "));
    read.reply(200, json!({"sidecars":items})).await;
    http.accept().await.reply(200, meta()).await;
    until(|| prefs.sidecars.poll(Some(&http.backend))).await;
}

#[test]
fn audit_prefs_sidecar_save_survives_older_list() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        prefs
            .sidecars
            .ensure_loaded(Some(&http.backend), None, true);
        http.accept().await.reply(200, meta()).await;
        let stale = http.accept().await;
        assert!(stale.header.starts_with("GET /api/sidecars "));
        let mut section = start_add(&prefs);
        http.accept().await.reply(200, meta()).await;
        let post = http.accept().await;
        assert!(post.header.starts_with("POST /api/sidecars "));
        post.reply(201, docs()).await;
        until(|| section.poll(&mut prefs, true)).await;
        let saved = sidecars::parse_sidecar(&docs()).unwrap();
        assert_eq!(prefs.sidecars.items(), std::slice::from_ref(&saved));
        stale.reply(200, json!({"sidecars":[]})).await;
        http.accept().await.reply(200, meta()).await;
        until(|| prefs.sidecars.poll(Some(&http.backend))).await;
        assert_eq!(prefs.sidecars.items(), &[saved]);
    });
}

#[test]
fn audit_prefs_sidecar_failed_attestation_parks_initial_load() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        prefs.sidecars.reset_for_owner(None);
        let mut section = SideCarsSection::default();
        assert!(section.poll(&mut prefs, true));
        http.accept().await.reply(200, json!({})).await;
        until(|| prefs.sidecars.poll(Some(&http.backend))).await;
        assert!(!ServerOwner::backend_verified(&http.backend));
        section.poll(&mut prefs, true);
        prefs.sidecars.poll(Some(&http.backend));
        assert!(
            !section.poll(&mut prefs, true),
            "repeatedly starts a read that cannot run"
        );
    });
}

#[test]
fn audit_prefs_sidecar_cancel_before_post_allows_retry() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        let mut section = start_add(&prefs);
        let check = http.accept().await;
        assert!(check.header.starts_with("GET /api/meta "));
        prefs.mark_transport_lost();
        check.reply(200, meta()).await;
        until(|| section.poll(&mut prefs, false)).await;
        http.quiet().await;
        prefs.clear_transport_lost_for_test();
        assert_eq!(section.name.text, "Docs");
        assert!(!prefs.sidecars.mutation_blocked(), "no POST was dispatched");
    });
}

#[test]
fn audit_prefs_sidecar_readback_unlocks_launcher_after_settings_close() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        let mut section = start_add(&prefs);
        http.accept().await.reply(200, meta()).await;
        http.accept().await.reply(502, json!({})).await;
        until(|| section.poll(&mut prefs, true)).await;
        assert!(!section.busy());
        drop(section);
        http.accept().await.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([docs()])).await;
        prefs.poll();
        assert!(
            !prefs.sidecars.mutation_blocked(),
            "fresh list confirmed the add"
        );
    });
}

#[test]
fn audit_prefs_sidecar_readback_preserves_reopened_draft() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        let mut section = start_add(&prefs);
        http.accept().await.reply(200, meta()).await;
        http.accept().await.reply(502, json!({})).await;
        until(|| section.poll(&mut prefs, true)).await;
        drop(section);

        let mut reopened = SideCarsSection::default();
        reopened.poll(&mut prefs, true);
        reopened.record_form_binding(Some((
            ServerOwner::from_backend(&http.backend),
            prefs.binding_epoch(),
        )));
        reopened.name = TextEdit::new("Other");
        reopened.poll(&mut prefs, true);
        http.accept().await.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([docs()])).await;
        reopened.poll(&mut prefs, true);
        assert_eq!(reopened.name.text, "Other");
        assert!(!prefs.sidecars.mutation_blocked());
    });
}

#[test]
fn audit_prefs_sidecar_partial_read_cannot_confirm_delete_or_prune_tabs() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        let mut bad = docs();
        bad["id"] = json!("bad");
        bad["name"] = json!("Bad");
        prefs
            .sidecars
            .ensure_loaded(Some(&http.backend), None, true);
        http.accept().await.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([bad])).await;
        assert!(prefs.sidecars.listed(&http.backend).is_some());

        let mut section = SideCarsSection::default();
        section.delete(
            &prefs,
            "bad".into(),
            (
                ServerOwner::from_backend(&http.backend),
                prefs.binding_epoch(),
            ),
        );
        http.accept().await.reply(200, meta()).await;
        let delete = http.accept().await;
        assert!(delete.header.starts_with("DELETE /api/sidecars/bad "));
        delete.reply(502, json!({"error":"lost"})).await;
        until(|| section.poll(&mut prefs, true)).await;
        assert_eq!(section.action_error.as_deref(), Some("lost"));

        bad["port"] = json!(65536);
        http.accept().await.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([bad, docs()])).await;
        section.poll(&mut prefs, true);
        assert_eq!(
            prefs.sidecars.items(),
            &[sidecars::parse_sidecar(&docs()).unwrap()]
        );
        assert!(prefs.sidecars.listed(&http.backend).is_none());
        assert!(!prefs.sidecars.stale_for(&http.backend));
        assert!(prefs.sidecars.has_unconfirmed());

        bad["port"] = json!(4000);
        prefs
            .sidecars
            .ensure_loaded(Some(&http.backend), None, true);
        http.accept().await.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([bad, docs()])).await;
        section.poll(&mut prefs, true);
        assert!(prefs.sidecars.mutation_blocked());
        assert!(prefs.take_sidecar_preview_events().is_empty());

        prefs
            .sidecars
            .ensure_loaded(Some(&http.backend), None, true);
        http.accept().await.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([docs()])).await;
        section.poll(&mut prefs, true);
        assert!(prefs.sidecars.listed(&http.backend).is_some());
        assert!(!prefs.sidecars.has_unconfirmed());
        assert!(matches!(
            prefs.take_sidecar_preview_events().as_slice(),
            [(owner, WorkspaceEvent::SidecarRemoved { id })] if owner.client_id == http.backend.client_id && id == "bad"
        ));
    });
}

#[test]
fn audit_prefs_sidecar_recreated_during_refresh_stays_listed() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        prefs
            .sidecars
            .upsert(sidecars::parse_sidecar(&docs()).unwrap());
        prefs
            .sidecars
            .ensure_loaded(Some(&http.backend), None, true);
        let check = http.accept().await;
        prefs
            .sidecars
            .apply_event(WorkspaceEvent::SidecarRemoved { id: "docs".into() });
        let mut replacement = docs();
        replacement["createdAt"] = json!("t2");
        replacement["updatedAt"] = json!("t2");
        replacement["port"] = json!(4000);
        let new = sidecars::parse_sidecar(&replacement).unwrap();
        prefs
            .sidecars
            .apply_event(WorkspaceEvent::SidecarUpdated(new.clone()));
        check.reply(200, meta()).await;
        finish_read(&http, &mut prefs, json!([replacement])).await;
        assert_eq!(prefs.sidecars.items(), &[new]);
    });
}

#[test]
fn audit_prefs_sidecar_newer_status_survives_older_list() {
    block_on(async {
        let (http, mut prefs) = fixture().await;
        let mut old = docs();
        old["status"] = json!("stopped");
        old["updatedAt"] = json!("2026-01-01T10:00:00Z");
        prefs
            .sidecars
            .upsert(sidecars::parse_sidecar(&old).unwrap());
        prefs
            .sidecars
            .ensure_loaded(Some(&http.backend), None, true);
        http.accept().await.reply(200, meta()).await;
        http.accept()
            .await
            .reply(200, json!({"sidecars":[old]}))
            .await;
        let post_check = http.accept().await;
        let mut running = docs();
        running["updatedAt"] = json!("2026-01-01T10:00:01Z");
        prefs.sidecars.apply_event(WorkspaceEvent::SidecarUpdated(
            sidecars::parse_sidecar(&running).unwrap(),
        ));
        post_check.reply(200, meta()).await;
        until(|| prefs.sidecars.poll(Some(&http.backend))).await;
        assert!(prefs.sidecars.items()[0].status.is_running());
    });
}

#[test]
fn audit_prefs_sidecar_session_stream_updates_host_list() {
    let (http, _) = block_on(fixture());
    let host = http.backend.clone();
    let mut session = host.clone();
    session.client_id = "conversation".into();
    session.workspace = "project".into();
    session.session = "session".into();
    let mut s = crate::init();
    let mut launcher = crate::launcher::Launcher::new(s.wake.clone());
    launcher.connection = Some(host.clone());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(launcher)),
    };
    crate::settings::fixture_backend(&mut s, host.clone());
    let item = sidecars::parse_sidecar(&docs()).unwrap();
    s.settings
        .shared
        .borrow_mut()
        .sidecars
        .seed_read_for_test(&host, vec![item]);
    let removed = WorkspaceEvent::SidecarRemoved { id: "docs".into() };
    let mut other = crate::backend::Backend::unauthenticated(&host.base).unwrap();
    other.client_id = session.client_id.clone();
    s.transcript_display.messages.seed_backend(other);
    assert!(!crate::settings::apply_sidecar_event(
        &mut s,
        Some(&session.client_id),
        removed.clone(),
    ));
    assert_eq!(crate::settings::sidecars_snapshot(&s).len(), 1);
    s.transcript_display.messages.seed_backend(session);
    let (events, rx) = bounded(1);
    s.incoming = Some(rx);
    assert!(crate::settings::connection::has_conversation_stream_for(
        &s, &host
    ));
    assert!(
        events
            .try_send(crate::transport::Event::Workspace(removed))
            .is_ok()
    );
    crate::chat::events::poll_chat(&mut s, 1);
    assert!(crate::settings::sidecars_snapshot(&s).is_empty());
}
