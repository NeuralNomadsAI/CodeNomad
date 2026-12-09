use super::{Editor, Mode};
use crate::{
    files::test_http::Http,
    missions::{Panel, one_time::Mode as EditorMode},
    platform::reads::Reads,
};
use codenomad_client::missions::{MapHeader, Status, Summary, TaskMode, Template, content_digest};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const ID: &str = "004633fb-53c4-477c-8b01-4cc5c177724b";

fn brief() -> Value {
    json!({"version":1,"id":ID,"name":"Saved  brief","objective":"Restore the instructions",
        "notes":"  keep these exact\n","template":"debug","taskMode":"independent",
        "profiles":{"coordinator":{},"roles":{"diagnostician":{"agent":"general"}}}})
}

fn panel(http: &Http) -> Panel {
    let mut backend = http.backend.clone();
    backend.workspace = "fixture".into();
    let mut panel = Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(|| {}),
    );
    panel.one_time.prefs_loaded = true;
    panel
}

async fn settle(panel: &mut Panel) {
    for _ in 0..100 {
        panel.briefs.poll();
        if !panel.briefs.busy() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("brief operation did not settle");
}

#[test]
fn editor_loads_a_brief_and_conditionally_saves_a_new_record_after_conflict() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let http = Http::new().await;
        let mut panel = panel(&http);
        panel.open_create_mission();
        panel.choose_brief(Editor::Create);
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /api/storage/config/ui "));
        request
            .reply(200, json!({"settings":{"missionModels":[brief()]}}))
            .await;
        settle(&mut panel).await;
        panel.apply_brief(ID);
        let Some(EditorMode::Create(draft)) = &panel.one_time.mode else {
            panic!("missing editor")
        };
        assert_eq!(draft.title.text, "Saved brief");
        assert_eq!(draft.objective.text, "Restore the instructions");
        assert_eq!(draft.notes.text, "  keep these exact\n");
        assert_eq!(draft.template, Template::Debug);
        assert_eq!(draft.task_mode, TaskMode::Independent);
        assert_eq!(
            draft.brief().profiles.unwrap().coordinator,
            Some(Default::default())
        );

        panel.save_editor_brief(&Editor::Create);
        let config = json!({"settings":{"missionModels":[brief()]}});
        http.accept().await.reply(200, config.clone()).await;
        settle(&mut panel).await;
        let Some(Mode::Save(save)) = &mut panel.briefs.mode else {
            panic!("missing save editor")
        };
        save.name.text = "Second brief".into();
        panel.briefs.submit(&panel.backend, &panel.wake);
        let write = http.accept().await;
        assert!(
            write
                .header
                .starts_with("PATCH /api/storage/config/ui?conditional=missions-v1 ")
        );
        assert_eq!(
            write.body["expected"],
            json!([{"key":"missionModels","present":true,"value":[brief()]}])
        );
        let added = write.body["patch"]["settings"]["missionModels"][1].clone();
        assert_eq!(added["name"], "Second brief");
        assert_eq!(added["notes"], "  keep these exact\n");
        write.reply(409, json!({"code":"settings-conflict"})).await;
        settle(&mut panel).await;
        assert_eq!(panel.briefs.error, Some("missions.models.error"));
        assert!(!panel.briefs.ready_to_save());

        let mut concurrent = brief();
        concurrent["notes"] = json!("Another window changed this brief.");
        panel.briefs.load(&panel.backend, &panel.wake);
        http.accept()
            .await
            .reply(200, json!({"settings":{"missionModels":[concurrent]}}))
            .await;
        settle(&mut panel).await;
        panel.briefs.submit(&panel.backend, &panel.wake);
        let write = http.accept().await;
        assert_eq!(write.body["expected"][0]["value"], json!([concurrent]));
        assert_eq!(
            write.body["patch"]["settings"]["missionModels"],
            json!([concurrent, added])
        );
        write
            .reply(
                200,
                json!({"settings":{"missionModels":[concurrent, added]}}),
            )
            .await;
        settle(&mut panel).await;
        assert!(panel.briefs.mode.is_none());
        assert!(panel.one_time.is_open());

        let Some(EditorMode::Create(draft)) = &mut panel.one_time.mode else {
            panic!("missing editor")
        };
        assert_eq!(
            draft.brief_library.latest_name().as_deref(),
            Some("Second brief")
        );
        draft.objective.text = "Updated after saving".into();
        panel.save_editor_brief(&Editor::Create);
        http.accept()
            .await
            .reply(
                200,
                json!({"settings":{"missionModels":[concurrent, added]}}),
            )
            .await;
        settle(&mut panel).await;
        let Some(Mode::Save(save)) = &mut panel.briefs.mode else {
            panic!("missing save editor")
        };
        save.name.text = "Saved  brief".into();
        assert_eq!(
            panel.briefs.save_state().unwrap_err(),
            "missions.models.ambiguousName"
        );
        let Some(Mode::Save(save)) = &mut panel.briefs.mode else {
            panic!("missing save editor")
        };
        save.name.text = "Second brief".into();
        panel.briefs.submit(&panel.backend, &panel.wake);
        assert_eq!(panel.briefs.confirming(), Some("Second brief"));
        panel.briefs.submit(&panel.backend, &panel.wake);
        let write = http.accept().await;
        let updated = write.body["patch"]["settings"]["missionModels"][1].clone();
        assert_eq!(updated["id"], added["id"]);
        assert_eq!(updated["objective"], "Updated after saving");
        panel.one_time.close();
        panel.open_create_mission();
        write
            .reply(
                200,
                json!({"settings":{"missionModels":[concurrent, updated]}}),
            )
            .await;
        settle(&mut panel).await;
        assert!(panel.briefs.mode.is_none());
        let Some(EditorMode::Create(fresh)) = &panel.one_time.mode else {
            panic!("missing new editor")
        };
        assert!(fresh.brief_library.latest_name().is_none());
    });
}

#[test]
fn selected_mission_saves_recorded_fields_and_reconciles_a_lost_acknowledgement() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
    let http = Http::new().await;
    let mut panel = panel(&http);
    let objective = "Full recorded objective";
    let notes = "  recorded notes\n";
    let order = content_digest("[]");
    let collection = json!({"array":true,"digest":order,"characters":2,"total":0});
    let header = |revision, objective: &str| json!({
        "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
            "title":"Selected Mission","excerpt":"Short excerpt","template":"debug","status":"active","coordinatorSessionId":"session",
            "profiles":{"coordinator":{"agent":"build"}},"taskMode":"independent",
            "revision":revision,"createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{
                "objective":{"characters":objective.len(),"digest":content_digest(objective)},
                "notes":{"characters":notes.len(),"digest":content_digest(notes)}}},
        "collections":{"actors":collection,"history":collection,"reports":collection},
        "tasks":{"page":{"order":order,"offset":0,"end":0,"total":0,"counts":{},"reports":0},
            "pins":[],"reportPins":[],"version":order}
    });
    let summary = |id: &str| Summary {
        id: id.into(),
        parent_id: None,
        root_id: None,
        title: None,
        objective: "Short excerpt".into(),
        status: Status::Active,
        run_state: None,
        coordinator_session_id: "session".into(),
        actor_count: 1,
        updated_at: 1.0,
        revision: 4,
        finish_sequence: None,
        task_count: None,
    };
    panel.summaries = vec![summary("mission"), summary("other")];
    panel.selected = Some("mission".into());
    panel
        .detail
        .fixture_snapshot_and_lookup(
            serde_json::from_value::<MapHeader>(header(4, "Old objective")).unwrap(),
            "task".into(), "task-key".into(),
        );
    panel.save_selected_brief("mission");

    http.accept().await.reply(200, json!({"settings":{"locale":"en"}})).await;
    let stale = http.accept().await;
    assert!(stale.header.contains(&format!("digest={}", content_digest("Old objective"))));
    stale.reply(200, json!({"available":true,"version":1,"projectID":"project","missionID":"mission",
        "revision":5,"refused":"content-changed"})).await;
    let refresh = http.accept().await;
    assert_eq!(refresh.body, json!({"source":"mission","missionID":"mission","header":true}));
    let row = header(5, objective).to_string();
    refresh.reply(200, json!({"available":true,"version":1,"source":"mission","projectID":"project",
        "missionID":"mission","header":true,"revision":5,"discardedEvents":0,"controlUnavailable":false,
        "notificationUnavailable":false,"cleanupUnavailable":false,
        "page":{"digest":content_digest(&format!("[{row}]")),"total":1,
            "pieces":[{"index":0,"offset":0,"characters":row.encode_utf16().count(),"text":row}]}})).await;
    for _ in 0..2 {
        let request = http.accept().await;
        let (field, text) = if request.header.contains("field=objective") {
            ("objective", objective)
        } else {
            assert!(request.header.contains("field=notes"));
            ("notes", notes)
        };
        assert!(
            request
                .header
                .contains(&format!("digest={}", content_digest(text)))
        );
        request.reply(200, json!({"available":true,"version":1,"projectID":"project",
            "missionID":"mission","revision":5,"content":{"kind":"mission","field":field,
                "digest":content_digest(text),"offset":0,"characters":text.len(),"text":text,"next":null}})).await;
    }
    settle(&mut panel).await;
    panel.briefs.submit(&panel.backend, &panel.wake);
    let write = http.accept().await;
    assert_eq!(
        write.body["expected"],
        json!([{"key":"missionModels","present":false}])
    );
    let records = write.body["patch"]["settings"]["missionModels"].clone();
    assert_eq!(records[0]["name"], "Selected Mission");
    assert_eq!(records[0]["objective"], objective);
    assert_eq!(records[0]["notes"], notes);
    assert_eq!(records[0]["template"], "debug");
    assert_eq!(records[0]["taskMode"], "independent");
    assert_eq!(records[0]["profiles"]["coordinator"]["agent"], "build");
    write
        .reply(503, json!({"error":"lost acknowledgement"}))
        .await;
    let lookup = http.accept().await;
    assert!(lookup.header.starts_with("GET /api/storage/config/ui "));
    lookup
        .reply(
            200,
            json!({"settings":{"missionModels":records,"locale":"en"}}),
        )
        .await;
    settle(&mut panel).await;
    assert!(panel.briefs.mode.is_none());
    panel.save_selected_brief("mission");
    let read = http.accept().await;
    panel.select("other");
    let _ = read.try_reply(200, json!({"settings":{"missionModels":records}})).await;
    assert!(panel.briefs.mode.is_none());
    assert!(!panel.briefs.ready_to_save());
    });
}

#[test]
fn remote_brief_save_inherits_host_records_but_compares_the_remote_field() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let host = Http::new().await;
        let remote = Http::new().await;
        let mut panel = panel(&remote);
        panel.bind_brief_host(Some(&host.backend));
        panel.open_create_mission();
        panel.choose_brief(Editor::Create);
        remote
            .accept()
            .await
            .reply(200, json!({"settings":{}}))
            .await;
        host.accept()
            .await
            .reply(200, json!({"settings":{"missionModels":[brief()]}}))
            .await;
        settle(&mut panel).await;
        panel.apply_brief(ID);
        panel.save_editor_brief(&Editor::Create);
        remote
            .accept()
            .await
            .reply(200, json!({"settings":{}}))
            .await;
        host.accept()
            .await
            .reply(200, json!({"settings":{"missionModels":[brief()]}}))
            .await;
        settle(&mut panel).await;
        let Some(Mode::Save(save)) = &mut panel.briefs.mode else {
            panic!("missing save editor")
        };
        save.name.text = "Remote brief".into();
        panel.briefs.submit(&panel.backend, &panel.wake);
        let mut newer = brief();
        newer["id"] = json!("d90cdc93-8a11-4ee3-a402-69ce1063d530");
        newer["name"] = json!("Concurrent host record");
        let host_doc = json!({"settings":{"missionModels":[brief(), newer]}});
        host.accept().await.reply(200, host_doc.clone()).await;
        settle(&mut panel).await;
        assert_eq!(panel.briefs.error, Some("missions.models.error"));
        remote.quiet().await;
        panel.briefs.load(&panel.backend, &panel.wake);
        remote
            .accept()
            .await
            .reply(200, json!({"settings":{}}))
            .await;
        host.accept().await.reply(200, host_doc.clone()).await;
        settle(&mut panel).await;
        panel.briefs.submit(&panel.backend, &panel.wake);
        host.accept().await.reply(200, host_doc).await;
        let request = remote.accept().await;
        assert_eq!(
            request.body["expected"],
            json!([{"key":"missionModels","present":false}])
        );
        let list = request.body["patch"]["settings"]["missionModels"].clone();
        assert_eq!(list[0], brief());
        assert_eq!(list[1], newer);
        assert_eq!(list[2]["name"], "Remote brief");
        request
            .reply(200, json!({"settings":{"missionModels":list}}))
            .await;
        settle(&mut panel).await;
        assert!(panel.briefs.mode.is_none());
    });
}
