use super::super::{CreateDraft, Mode};
use super::{answer_prefs, detail_snapshot, edit_panel, make_panel, poll_until, summary};
use crate::{files::test_http::Http, missions::directory::Panel, platform::reads::Reads};
use codenomad_client::{
    backend::Backend,
    missions::{Template, content_digest},
};
use rune::edit::TextEdit;
use serde_json::json;
use std::sync::Arc;

#[test]
fn one_time_objective_cannot_exceed_the_plugins_utf16_limit() {
    let mut draft = CreateDraft::new(&Default::default());
    let text = "😀".repeat(codenomad_client::missions::MISSION_OBJECTIVE_MAX / 2);
    draft.objective = TextEdit::new(&text);
    assert_eq!(draft.build_request().unwrap().objective, text);
    draft.objective.text.push('!');
    assert_eq!(
        draft.build_request().unwrap_err(),
        "missions.create.objectivePlaceholder"
    );

    let http = crate::platform::block_on(Http::new());
    let mut panel = edit_panel(&http);
    let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
        unreachable!()
    };
    edit.form.objective = TextEdit::new(&text);
    assert_eq!(edit.build_request().unwrap().objective, text);
    edit.form.objective.text.push('!');
    assert_eq!(
        edit.build_request().unwrap_err(),
        "missions.create.objectivePlaceholder"
    );
}

fn edit_body(field: &str, text: &str) -> serde_json::Value {
    json!({
        "available":true, "version":1, "projectID":"project", "missionID":"msn_1", "revision":4,
        "content":{"kind":"mission", "field":field, "digest":content_digest(text),
            "offset":0, "characters":text.encode_utf16().count(), "text":text, "next":null}
    })
}

#[test]
fn edit_objective_preserves_existing_unicode_notes_at_the_scalar_limit() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        for mut notes in ["a".repeat(19_999) + "😀", "😀".repeat(10_001)] {
            let mut panel = make_panel(&http);
            panel.detail.snapshot = Some(detail_snapshot(
                "msn_1",
                "project",
                "Alpha",
                4,
                Some(&notes),
            ));
            panel.open_edit_mission("msn_1");
            for (field, text) in [
                ("objective", "Full editable objective"),
                ("notes", notes.as_str()),
            ] {
                let read = http.accept().await;
                assert!(read.header.contains(&format!("field={field}")));
                read.reply(200, edit_body(field, text)).await;
            }
            poll_until(
                &mut panel,
                |p| matches!(&p.one_time.mode, Some(Mode::Edit(d)) if d.bodies_ready),
            )
            .await;
            let Some(Mode::Edit(draft)) = &mut panel.one_time.mode else {
                unreachable!()
            };
            assert_eq!(draft.form.notes.text, notes);
            draft.form.objective = TextEdit::new("Updated objective");
            let request = draft
                .build_request()
                .expect("valid notes blocked an objective edit");
            assert_eq!(request.objective, "Updated objective");
            assert!(request.notes.is_none());

            notes.pop();
            notes.push('🚀');
            draft.form.notes = TextEdit::new(&notes);
            assert_eq!(draft.build_request().unwrap().notes, Some(notes));
        }
    });
}

#[test]
fn edit_visible_during_rebind_reloads_the_interrupted_body() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.fixture_set_visible(true);
        panel.detail.snapshot = Some(detail_snapshot("msn_1", "project", "Alpha", 4, None));
        panel.open_edit_mission("msn_1");
        let interrupted = http.accept().await;
        assert!(interrupted.header.contains("field=objective"));
        let mut replacement = Backend::unauthenticated(&http.backend.base).unwrap();
        replacement.workspace.clone_from(&panel.backend.workspace);
        panel.rebind(replacement);
        panel.poll();
        assert!(
            matches!(&panel.one_time.mode, Some(Mode::Edit(d)) if d.loading_bodies),
            "visible editor left locked after rebind without a replacement read"
        );
        drop(interrupted);
        loop {
            let read = http.accept().await;
            if read.header.contains("/missions/msn_1/content?")
                && read.header.contains("field=objective")
            {
                read.reply(200, edit_body("objective", "Full editable objective"))
                    .await;
                break;
            }
            // Directory refreshes can arrive before the editor read.
            read.reply(503, json!({})).await;
        }
        poll_until(&mut panel, |p| {
            matches!(&p.one_time.mode, Some(Mode::Edit(d))
                if d.bodies_ready && !d.loading_bodies && !d.load_failed
                    && d.form.objective.text == "Full editable objective")
        })
        .await;
    });
}

#[test]
fn edit_and_delete_mission_handle_conflict_and_clean_removal() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.one_time.prefs.delete_managed_sessions = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 4)];
        panel.detail.snapshot = Some(detail_snapshot(
            "msn_1",
            "project",
            "Alpha",
            4,
            Some("Existing notes"),
        ));
        panel.selected = Some("msn_1".into());

        // 1. Edit loads full objective & notes, then handles 409 revision conflict cleanly.
        panel.open_edit_mission("msn_1");
        let obj_req = http.accept().await;
        assert!(
            obj_req.header.contains("field=objective"),
            "expected objective content fetch: {}",
            obj_req.header
        );
        let obj_text = "Full editable objective";
        obj_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_1",
                    "revision": 4,
                    "content": {
                        "kind": "mission",
                        "field": "objective",
                        "digest": content_digest(obj_text),
                        "offset": 0,
                        "characters": obj_text.encode_utf16().count(),
                        "text": obj_text,
                        "next": null
                    }
                }),
            )
            .await;
        let notes_req = http.accept().await;
        assert!(
            notes_req.header.contains("field=notes"),
            "expected notes content fetch: {}",
            notes_req.header
        );
        let notes_text = "Existing notes";
        notes_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_1",
                    "revision": 4,
                    "content": {
                        "kind": "mission",
                        "field": "notes",
                        "digest": content_digest(notes_text),
                        "offset": 0,
                        "characters": notes_text.encode_utf16().count(),
                        "text": notes_text,
                        "next": null
                    }
                }),
            )
            .await;

        poll_until(&mut panel, |p| {
            matches!(
                &p.one_time.mode,
                Some(Mode::Edit(d)) if !d.loading_bodies && d.form.objective.text == obj_text
            )
        })
        .await;

        let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
            panic!()
        };
        let unchanged = edit.build_request().unwrap();
        assert!(unchanged.launch.is_none());
        assert!(unchanged.title.is_none());
        assert!(unchanged.notes.is_none());
        edit.form.notes = TextEdit::new("");
        assert!(!edit.can_enable());
        edit.form.title = TextEdit::new("Updated title");
        edit.form.template = Template::Debug;
        edit.form
            .set_role_agent("coordinator", Some("build".into()));
        edit.form.parent_id = None;
        assert!(
            edit.build_request().is_ok(),
            "an existing partial profile can keep inherited models"
        );
        panel.unschedule_new_mission();
        panel.submit_one_time();
        let patch_req = http.accept().await;
        assert!(
            patch_req
                .header
                .starts_with("PATCH /api/workspaces/fixture/missions/msn_1 "),
            "unexpected patch req: {}",
            patch_req.header
        );
        assert_eq!(patch_req.body["expectedRevision"], 4);
        assert_eq!(patch_req.body["title"], "Updated title");
        assert_eq!(patch_req.body["template"], "debug");
        assert_eq!(patch_req.body["profiles"]["coordinator"]["agent"], "build");
        assert_eq!(
            patch_req.body.get("parentID"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(patch_req.body.get("launch"), Some(&serde_json::Value::Null));
        assert!(patch_req.body.get("scheduleEnabled").is_none());
        assert_eq!(patch_req.body["objective"], obj_text);
        assert_eq!(patch_req.body["notes"], "");
        patch_req
            .reply(409, json!({ "code": "revision-conflict" }))
            .await;

        poll_until(&mut panel, |p| {
            !p.one_time.busy && p.one_time.error == Some("missions.control.mutation.conflict")
        })
        .await;

        // 2. Delete uses deleteManagedSessions preference and removes mission from list/selection.
        panel.one_time.close();
        panel.open_delete_mission("msn_1");
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Delete(d)) if d.delete_managed_sessions
        ));
        panel.submit_one_time();
        answer_prefs(&http, &mut panel, true).await;
        let del_req = http.accept().await;
        assert!(
            del_req
                .header
                .starts_with("DELETE /api/workspaces/fixture/missions/msn_1 "),
            "unexpected delete req: {}",
            del_req.header
        );
        assert_eq!(del_req.body["expectedRevision"], 4);
        assert_eq!(del_req.body["deleteManagedSessions"], true);
        del_req.reply(200, json!({ "deleted": true })).await;

        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.selected.is_none() && p.summaries.is_empty()
        })
        .await;
    });
}

#[test]
fn edit_blocks_save_until_complete_bodies_load_and_recovers_after_failure_or_hide() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.summaries = vec![summary("msn_safe", "Safe Edit", 7)];
        panel.detail.snapshot = Some(detail_snapshot("msn_safe", "project", "Safe Edit", 7, None));
        panel.selected = Some("msn_safe".into());

        // 1. Missing project fails closed and refuses to submit PATCH.
        let mut backend_no_project = http.backend.clone();
        backend_no_project.workspace = "fixture".into();
        let mut no_proj_panel = Panel::new(
            backend_no_project,
            None,
            Reads::default(),
            Arc::new(|| {}),
        );
        no_proj_panel.one_time.prefs_loaded = true;
        no_proj_panel.summaries = vec![summary("msn_safe", "Safe Edit", 7)];
        no_proj_panel.detail.snapshot =
            Some(detail_snapshot("msn_safe", "", "Safe Edit", 7, None));
        no_proj_panel.selected = Some("msn_safe".into());
        no_proj_panel.open_edit_mission("msn_safe");
        assert!(matches!(
            &no_proj_panel.one_time.mode,
            Some(Mode::Edit(d)) if !d.bodies_ready && d.load_failed && d.form.objective.text.is_empty()
        ));
        no_proj_panel.submit_one_time();
        assert!(!no_proj_panel.one_time.busy);

        // 2. Refused objective content fails closed (never treats Refused as Ok(None)).
        panel.open_edit_mission("msn_safe");
        let refused_req = http.accept().await;
        assert!(refused_req.header.contains("field=objective"));
        refused_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_safe",
                    "revision": 7,
                    "refused": "content-changed"
                }),
            )
            .await;
        poll_until(&mut panel, |p| {
            matches!(&p.one_time.mode, Some(Mode::Edit(d)) if !d.loading_bodies && d.load_failed && d.load_changed && !d.bodies_ready)
        })
        .await;
        panel.submit_one_time();
        assert!(!panel.one_time.busy);

        // 3. Retry succeeds when objective returns complete text and notes returns content-not-found.
        panel.reload_edit_mission();
        let obj_req = http.accept().await;
        let full_obj = "Complete mission objective body";
        obj_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_safe",
                    "revision": 7,
                    "content": {
                        "kind": "mission",
                        "field": "objective",
                        "digest": content_digest(full_obj),
                        "offset": 0,
                        "characters": full_obj.encode_utf16().count(),
                        "text": full_obj,
                        "next": null
                    }
                }),
            )
            .await;
        let notes_req = http.accept().await;
        notes_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_safe",
                    "revision": 7,
                    "refused": "content-not-found"
                }),
            )
            .await;
        poll_until(&mut panel, |p| {
            matches!(
                &p.one_time.mode,
                Some(Mode::Edit(d)) if d.bodies_ready && !d.load_failed && d.form.objective.text == full_obj && d.form.notes.text.is_empty()
            )
        })
        .await;

        // 4. Hiding panel while edit bodies load cancels cleanly and flags reload without sticking.
        panel.fixture_set_visible(true);
        panel.one_time.close();
        panel.open_edit_mission("msn_safe");
        let cancelled_req = http.accept().await;
        panel.show(false);
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Edit(d)) if !d.loading_bodies && !d.bodies_ready && d.needs_reload
        ));
        drop(cancelled_req);
    });
}
