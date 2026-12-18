use super::super::Mode;
use super::{answer_prefs, make_panel, poll_until, summary};
use crate::{files::test_http::Http, missions::directory::Panel};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn delete_confirms_in_a_floating_dialog_with_dont_ask_again() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.summaries = vec![summary("msn_1", "Alpha", 2)];
    panel.open_delete_mission("msn_1");

    let mut rt = Runtime::new(
        panel,
        |s, _| {
            crate::strings::with_locale("en", || {
                crate::missions::mission_delete_confirmation(
                    s,
                    |s: &mut Panel, accept, _| s.decide_delete(accept),
                    |s: &mut Panel| s.toggle_delete_dont_ask(),
                )
                .unwrap_or_else(rune::el)
            })
        },
        (480.0, 360.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("alert-dialog"), "{tree}");
    assert!(tree.contains("Delete mission “Alpha”?"), "{tree}");
    assert!(rt.find("mission-delete-dont-ask").is_some());

    rt.update(|s, _| s.toggle_delete_dont_ask());
    rt.frame(0.02);
    rt.update(|s, _| assert!(s.delete_dont_ask()));
    rt.update(|s, _| s.decide_delete(false));
    rt.frame(0.04);
    assert!(rt.find("mission-delete-dialog").is_none());
}

#[test]
fn delete_without_confirmation_sends_at_once() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.confirm_delete = false;
        // A stale cached preference: the deletion follows the one read now.
        panel.one_time.prefs.delete_managed_sessions = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 3)];

        panel.open_delete_mission("msn_1");
        assert!(panel.one_time.delete_dialog().is_none());
        // Sent once the current preferences are read.
        answer_prefs(&http, &mut panel, false).await;
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /api/workspaces/fixture/missions/msn_1 ")
        );
        assert_eq!(req.body["expectedRevision"], 3);
        assert_eq!(req.body["deleteManagedSessions"], false);
        req.reply(200, json!({ "deleted": true })).await;
        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.summaries.is_empty()
        })
        .await;
    });
}

#[test]
fn a_failed_preferences_read_sends_no_deletion() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        // The cached value would delete the managed conversations.
        panel.one_time.prefs.delete_managed_sessions = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 3)];

        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        let req = http.accept().await;
        assert!(req.header.starts_with("GET /api/storage/config/ui "));
        req.reply(500, json!({})).await;
        poll_until(&mut panel, |p| p.one_time.error.is_some()).await;
        assert!(matches!(&panel.one_time.mode, Some(Mode::Delete(d)) if !d.confirmed));

        // Confirming again reads the preferences before sending.
        panel.decide_delete(true);
        answer_prefs(&http, &mut panel, false).await;
        let delete = http.accept().await;
        assert!(delete.header.starts_with("DELETE "));
        assert_eq!(delete.body["deleteManagedSessions"], false);
    });
}

#[test]
fn pending_cleanup_survives_dismissal_and_a_status_tick() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 4)];
        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        answer_prefs(&http, &mut panel, true).await;
        let first = http.accept().await;
        let body = first.body.clone();
        first.reply(503, json!({"code": "cleanup-pending"})).await;
        poll_until(&mut panel, |p| p.one_time.delete_dialog().is_some()).await;
        panel.decide_delete(false);
        panel.summaries[0].revision = 5;
        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        let retry = http.accept().await;
        assert_eq!(retry.body, body);
        retry.reply(200, json!({"deleted": true})).await;
        poll_until(&mut panel, |p| p.summaries.is_empty()).await;
    });
}

#[test]
fn a_stale_revision_refusal_deletes_at_the_newer_revision() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 4)];

        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        answer_prefs(&http, &mut panel, false).await;
        let first = http.accept().await;
        assert_eq!(first.body["expectedRevision"], 4);
        let first_request = first.body["requestId"].clone();
        // A status tick moves the Mission on before the refusal arrives.
        panel.summaries[0].revision = 5;
        first
            .reply(409, json!({ "code": "revision-conflict" }))
            .await;
        poll_until(
            &mut panel,
            |p| matches!(&p.one_time.mode, Some(Mode::Delete(d)) if d.expected_revision == 5),
        )
        .await;

        // The resend rereads the preferences too.
        answer_prefs(&http, &mut panel, false).await;
        let second = http.accept().await;
        assert_eq!(second.body["expectedRevision"], 5);
        assert_ne!(second.body["requestId"], first_request);
        second.reply(200, json!({ "deleted": true })).await;
        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.summaries.is_empty()
        })
        .await;
        assert!(panel.one_time.error.is_none());
    });
}
