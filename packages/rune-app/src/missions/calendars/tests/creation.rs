use super::*;
use crate::files::test_http::{Http, wait};
use codenomad_client::{missions::calendar_id_valid, settings::missions::MissionModelRef};

#[test]
fn create_programming_from_add_reuses_the_draft_after_a_lost_save() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = test_panel(&http.backend.base);
        let (wake, ready) = bounded(16);
        panel.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        let mut rt = Runtime::new(
            (panel, TextEdit::new("")),
            |state, _| {
                crate::strings::with_locale("en", || {
                    panel_view(&state.0, |state: &mut (Panel, TextEdit)| {
                        (Some(&mut state.0), &mut state.1)
                    })
                })
            },
            (420.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (x, y) = rt.find("missions-create").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let prefs = http.accept().await;
        assert!(prefs.header.starts_with("GET /api/storage/config/ui "));
        prefs.reply(200, json!({"settings":{}})).await;

        let (x, y) = rt.find("mission-create-schedule").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let panel = &mut rt.state.0;
        panel.one_time.create_draft_mut().unwrap().objective = TextEdit::new("Check the queue.");
        assert!(panel.calendars.entries.is_empty());
        let draft = panel.one_time.create_draft_mut().unwrap();
        let id = draft.calendar.as_ref().unwrap().calendar_id.clone();
        assert!(calendar_id_valid(&id));
        draft.start_on_creation = false;
        panel.submit_one_time();
        assert_eq!(
            panel.one_time.create_draft_mut().unwrap().validation_error,
            Some("missions.recurrence.profilesRequired")
        );
        // The refusal opens the profiles, which reads the catalog in three parallel requests.
        let mut catalog = ["agent", "model", "provider"]
            .map(|kind| format!("GET /workspaces/ws_1/instance/api/{kind} "))
            .to_vec();
        while !catalog.is_empty() {
            let req = http.accept().await;
            let index = catalog
                .iter()
                .position(|route| req.header.starts_with(route))
                .unwrap_or_else(|| panic!("unexpected request: {}", req.header));
            catalog.swap_remove(index);
            req.reply(200, json!({"location":{"directory":"/repo"},"data":[]}))
                .await;
        }
        wait(async {
            while panel.one_time.catalog_loading {
                ready.recv().await.unwrap();
                panel.poll();
            }
        })
        .await;
        let draft = panel.one_time.create_draft_mut().unwrap();
        for (role, agent) in [("coordinator", "build"), ("specialist", "general")] {
            draft.set_role_agent(role, Some(agent.into()));
            draft.set_role_model(
                role,
                Some(MissionModelRef {
                    provider_id: "anthropic".into(),
                    id: "sonnet".into(),
                    variant: None,
                }),
            );
        }
        let schedule = panel.calendar_criteria_mut().unwrap();
        schedule.criteria[0].primary = TextEdit::new("15 8 * * 1");
        schedule.criteria[0].secondary = TextEdit::new("UTC");
        schedule.add_criterion();
        schedule.criteria[1].switch_kind(CriterionKind::FilesChanged, "UTC");
        schedule.criteria[1].primary = TextEdit::new("src/lib.rs\nCargo.toml");
        panel.coordinator_choice().unwrap().use_existing(true);
        panel.submit_one_time();
        assert_eq!(
            panel.one_time.create_draft_mut().unwrap().validation_error,
            Some("missions.scheduling.coordinatorUnavailable")
        );
        panel.load_calendar_coordinators();
        let projects = http.accept().await;
        assert!(projects.header.starts_with("GET /api/workspaces "));
        projects
            .reply(200, json!([{"id":"ws_1","location":{"directory":"/repo"}}]))
            .await;
        let sessions = http.accept().await;
        assert!(
            sessions
                .header
                .starts_with("GET /workspaces/ws_1/instance/api/session?")
        );
        assert!(sessions.header.contains("parentID=null"));
        sessions
            .reply(
                200,
                json!({"data":[
                    {"id":"ses_coord","title":"Existing root","location":{"directory":"/repo"}},
                    {"id":"ses_child","parentID":"ses_coord","title":"Child","location":{"directory":"/repo"}}
                ]}),
            )
            .await;
        wait(async {
            while panel.coordinator_choice().unwrap().busy() {
                ready.recv().await.unwrap();
                panel.poll();
            }
        })
        .await;
        assert_eq!(panel.coordinator_choice().unwrap().rows.len(), 1);
        panel.coordinator_choice().unwrap().select("ses_coord");

        panel.submit_one_time();
        let route = format!("PUT /api/workspaces/ws_1/missions/calendars/{id} ");
        let req = http.accept().await;
        assert!(req.header.starts_with(&route), "{}", req.header);
        assert_eq!(req.body["paused"], true);
        assert_eq!(req.body["configuration"]["title"], "Check the queue");
        assert_eq!(
            req.body["configuration"]["coordinatorSessionID"],
            "ses_coord"
        );
        assert_eq!(
            req.body["configuration"]["profiles"]["roles"]["specialist"]["agent"],
            "general"
        );
        assert_eq!(
            req.body["configuration"]["launch"]["when"],
            json!([
                {"kind":"cron","expression":"15 8 * * 1","zone":"UTC"},
                {"kind":"files-changed","paths":["src/lib.rs","Cargo.toml"]}
            ])
        );
        let body = req.body.clone();
        drop(req);
        let list_route = "GET /api/workspaces/ws_1/missions/calendars ";
        let recovery = http.accept().await;
        assert!(recovery.header.starts_with(list_route));
        recovery.reply(200, json!({"calendars":[]})).await;
        wait(async {
            while panel.calendars.busy_mutation() {
                ready.recv().await.unwrap();
                panel.poll();
            }
        })
        .await;
        assert!(panel.one_time.is_open());
        panel.submit_one_time();
        let before_retry = http.accept().await;
        assert!(before_retry.header.starts_with(list_route));
        before_retry.reply(200, json!({"calendars":[]})).await;
        let again = http.accept().await;
        assert!(again.header.starts_with(&route));
        assert_eq!(again.body, body);
        drop(again);
        let recovery = http.accept().await;
        assert!(recovery.header.starts_with(list_route));
        let mut saved = calendar_json(
            &id,
            "Check the queue",
            true,
            Some("msn_prepared"),
            Some(body["configuration"]["launch"].clone()),
            None,
        );
        saved["mission"] = body["configuration"].clone();
        saved["launch"]["when"][1]["paths"] = json!(["Cargo.toml", "src/lib.rs"]);
        saved["rules"][0]["trigger"]["cron"] = json!("15 8 * * 1");
        saved["paused"] = json!(false);
        recovery
            .reply(200, json!({"calendars":[saved.clone()]}))
            .await;
        let pause = http.accept().await;
        assert!(pause.header.starts_with(&format!(
            "POST /api/workspaces/ws_1/missions/calendars/{id}/pause "
        )));
        assert!(panel.one_time.is_open());
        saved["paused"] = json!(true);
        pause.reply(200, json!({"calendars":[saved]})).await;
        wait(async {
            while panel.one_time.is_open() {
                ready.recv().await.unwrap();
                panel.poll();
            }
        })
        .await;
        assert_eq!(panel.selected.as_deref(), Some("msn_prepared"));
        http.quiet().await;
    });
}

fn creation_request(
    title: &str,
    start_on_creation: bool,
    extra_cron: (&str, &str),
) -> CalendarSaveRequest {
    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    panel.schedule_new_mission();
    let draft = panel.one_time.create_draft_mut().unwrap();
    draft.title = TextEdit::new(title);
    draft.objective = TextEdit::new("Review open PRs");
    draft.start_on_creation = start_on_creation;
    for (role, agent) in [("coordinator", "build"), ("specialist", "general")] {
        draft.set_role_agent(role, Some(agent.into()));
        draft.set_role_model(
            role,
            Some(MissionModelRef {
                provider_id: "anthropic".into(),
                id: "sonnet".into(),
                variant: None,
            }),
        );
    }
    let cal = draft.calendar.as_mut().unwrap();
    cal.schedule.criteria[0].secondary = TextEdit::new("UTC");
    cal.schedule.add_criterion();
    cal.schedule.criteria[1].primary = TextEdit::new(extra_cron.0);
    cal.schedule.criteria[1].secondary = TextEdit::new(extra_cron.1);
    draft
        .calendar
        .as_ref()
        .unwrap()
        .build_request(draft)
        .unwrap()
}

#[test]
fn dated_creation_accepts_the_exact_at_rule_returned_by_the_server() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut request = creation_request("Once", false, ("0 11 * * *", "UTC"));
        let at = "2099-12-24T09:30";
        let zone = "Europe/Paris";
        request.configuration.launch.as_mut().unwrap().when = vec![LaunchCriterion::At {
            at: at.into(),
            zone: zone.into(),
        }];
        let backend = http.backend.clone();
        let operation =
            tokio::spawn(
                async move { save_new_calendar(&backend, "cal_once", &request, false).await },
            );
        let put = http.accept().await;
        assert!(
            put.header
                .starts_with("PUT /api/workspaces/owned/missions/calendars/cal_once ")
        );
        assert_eq!(put.body["paused"], true);
        let mut saved = calendar_json(
            "cal_once",
            "Once",
            true,
            Some("msn_once"),
            Some(put.body["configuration"]["launch"].clone()),
            None,
        );
        saved["mission"] = put.body["configuration"].clone();
        saved["rules"][0]["trigger"] = json!({"type":"at","at":at,"tz":zone});
        saved["rules"][0]["tz"] = json!(zone);
        put.reply(200, json!({"calendars":[saved]})).await;
        let outcome = wait(operation).await.unwrap();
        assert!(matches!(outcome, Ok(CalendarOutcome::Ok(_))), "{outcome:?}");
        http.quiet().await;
    });
}

#[test]
fn loading_more_coordinators_keeps_the_first_page_selectable() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = test_panel(&http.backend.base);
        panel.one_time.prefs_loaded = true;
        panel.open_create_mission();
        panel.schedule_new_mission();
        panel.coordinator_choice().unwrap().use_existing(true);
        for id in ["ses_first", "ses_second"] {
            panel.load_calendar_coordinators();
            if id == "ses_first" {
                let projects = http.accept().await;
                assert!(projects.header.starts_with("GET /api/workspaces "));
                projects
                    .reply(200, json!([{"id":"ws_1","location":{"directory":"/repo"}}]))
                    .await;
            }
            let page = http.accept().await;
            assert!(
                page.header
                    .starts_with("GET /workspaces/ws_1/instance/api/session?")
            );
            if id == "ses_second" {
                assert!(page.header.contains("cursor=next"));
            }
            page.reply(
                200,
                json!({
                    "data":[{"id":id,"title":id,"location":{"directory":"/repo"}}],
                    "cursor":{"next":(id == "ses_first").then_some("next")}
                }),
            )
            .await;
            wait(async {
                while panel.coordinator_choice().unwrap().busy() {
                    panel.poll();
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert!(!panel.coordinator_choice().unwrap().failed);
        }
        let choice = panel.coordinator_choice().unwrap();
        assert!(!choice.has_more());
        choice.select("ses_second");
        assert_eq!(choice.selected_id(), Some("ses_second"));
        choice.select("ses_first");
        assert_eq!(choice.selected_id(), Some("ses_first"));
    });
}

#[test]
fn retry_repairs_a_partial_calendar_only_after_pausing_the_existing_rules() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let id = "cal_partial";
        let request = creation_request("Partial", false, ("0 9 * * *", "America/New_York"));
        let backend = http.backend.clone();
        let operation =
            tokio::spawn(async move { save_new_calendar(&backend, id, &request, true).await });
        let get = http.accept().await;
        assert!(
            get.header
                .starts_with("GET /api/workspaces/owned/missions/calendars ")
        );
        let mut partial = calendar_json(id, "Partial", false, Some("msn_prepared"), None, None);
        let mut duplicate = partial["rules"][0].clone();
        duplicate["automationID"] = json!("aut_duplicate");
        partial["rules"].as_array_mut().unwrap().push(duplicate);
        get.reply(200, json!({"calendars":[partial.clone()]})).await;
        let pause = http.accept().await;
        assert!(
            pause
                .header
                .starts_with("POST /api/workspaces/owned/missions/calendars/cal_partial/pause ")
        );
        http.quiet().await;
        partial["paused"] = json!(true);
        pause
            .reply(200, json!({"calendars":[partial.clone()]}))
            .await;
        let put = http.accept().await;
        assert!(
            put.header
                .starts_with("PUT /api/workspaces/owned/missions/calendars/cal_partial ")
        );
        assert_eq!(put.body["paused"], true);
        partial["rules"][1]["automationID"] = json!("aut_2");
        partial["rules"][1]["trigger"]["tz"] = json!("America/New_York");
        partial["rules"][1]["tz"] = json!("America/New_York");
        put.reply(200, json!({"calendars":[partial]})).await;
        let CalendarOutcome::Ok(list) = wait(operation).await.unwrap().unwrap() else {
            panic!("expected repair acknowledgement");
        };
        assert_eq!(list[0].rules.len(), 2);
        assert!(list[0].paused);
    });
}

#[test]
fn retry_of_automatic_creation_confirms_resume_even_with_an_active_rule() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let id = "cal_automatic";
        let mut saved = calendar_json(id, "Automatic", false, Some("msn_prepared"), None, None);
        let mut second_rule = saved["rules"][0].clone();
        second_rule["automationID"] = json!("aut_2");
        second_rule["trigger"]["cron"] = json!("0 11 * * *");
        saved["rules"].as_array_mut().unwrap().push(second_rule);
        let request = creation_request("Automatic", true, ("0 11 * * *", "UTC"));
        for acknowledged in [false, true] {
            let backend = http.backend.clone();
            let request = request.clone();
            let operation =
                tokio::spawn(async move { save_new_calendar(&backend, id, &request, true).await });
            let read = http.accept().await;
            assert!(
                read.header
                    .starts_with("GET /api/workspaces/owned/missions/calendars ")
            );
            read.reply(200, json!({"calendars":[saved.clone()]})).await;
            let resume = http.accept().await;
            assert!(resume.header.starts_with(
                "POST /api/workspaces/owned/missions/calendars/cal_automatic/resume "
            ));
            if acknowledged {
                resume
                    .reply(200, json!({"calendars":[saved.clone()]}))
                    .await;
            } else {
                drop(resume);
            }
            assert_eq!(wait(operation).await.unwrap().is_ok(), acknowledged);
        }
        http.quiet().await;
    });
}
