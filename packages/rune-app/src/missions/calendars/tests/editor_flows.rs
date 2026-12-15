use super::{
    cron_shortcut::CronShortcut,
    editor::{self, CriterionDraft},
    *,
};
use crate::missions::one_time::Mode;

#[test]
fn create_form_shortcuts_and_controls_render_and_sync_cron() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("en", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Secondary form actions have visible bordered/filled styling (not transparent ghost).
    for key in [
        "mission-brief-choose",
        "mission-create-schedule",
        "mission-brief-save-as",
        "mission-one-time-cancel",
    ] {
        let el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing form button {key}"));
        assert!(
            el.fill.a > 0.0,
            "expected visible resting fill on form button {key}"
        );
    }

    // "Start automatically" checkbox renders its label inline inside the checkbox row.
    let start_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-one-time-start"))
        .expect("start checkbox");
    assert!(
        start_el.rect[2] > 100.0,
        "expected labeled setting_row checkbox rather than isolated square cell, width={}",
        start_el.rect[2]
    );

    // Opening Schedule defaults to Every day (0 9 * * *) and syncs shortcuts both ways.
    rt.update(|state, _| state.0.schedule_new_mission());
    rt.frame(0.02);
    assert!(
        rt.find("mission-calendar-criterion-shortcut-0-trigger")
            .is_some()
    );
    assert!(rt.find("mission-calendar-criterion-time-0").is_some());
    assert!(rt.find("mission-calendar-criterion-primary-0").is_some());

    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        assert_eq!(row.cron_shortcut(), CronShortcut::Daily);
        row.select_cron_shortcut(CronShortcut::Hours);
        assert_eq!(row.primary.text, "0 */4 * * *");
        row.set_shortcut_hours(6);
        assert_eq!(row.primary.text, "0 */6 * * *");
        row.select_cron_shortcut(CronShortcut::Weekly);
        assert_eq!(row.primary.text, "0 9 * * 1,2,3,4,5");
        row.toggle_shortcut_weekday(5);
        assert_eq!(row.primary.text, "0 9 * * 1,2,3,4,5,6");
        row.select_cron_shortcut(CronShortcut::Monthly);
        assert_eq!(row.primary.text, "0 9 1 * *");
        row.shortcut_month_day = TextEdit::new("15");
        row.apply_shortcut_month_day();
        assert_eq!(row.primary.text, "0 9 15 * *");
        row.shortcut_time = TextEdit::new("14:30");
        row.apply_shortcut_time();
        assert_eq!(row.primary.text, "30 14 15 * *");
        row.primary = TextEdit::new("0 8 * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Daily);
        assert_eq!(row.shortcut_time.text, "08:00");
        row.primary = TextEdit::new("*/15 * * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Minutes);
        row.set_shortcut_minutes(5);
        assert_eq!(row.primary.text, "*/5 * * * *");
        row.primary = TextEdit::new("*/7 * * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Custom);
    });
}

#[test]
fn once_shortcut_round_trips_an_at_launch_criterion() {
    let once = json!({"kind": "at", "at": "2026-12-24T09:30", "zone": "Europe/Paris"});
    let cal = decode_calendar(calendar_json(
        "cal_once",
        "Once",
        false,
        Some("msn_once"),
        Some(json!({"when": [once]})),
        None,
    ));
    let mut ed = CalendarEditor::from_view(&cal);
    let row = &ed.schedule.criteria[0];
    assert_eq!(row.cron_shortcut(), CronShortcut::Once);
    assert_eq!(
        (
            row.shortcut_date.text.as_str(),
            row.shortcut_time.text.as_str()
        ),
        ("2026-12-24", "09:30")
    );
    // Unchanged, the stored launch is not resent.
    assert!(ed.build_request().unwrap().configuration.launch.is_none());

    ed.schedule.criteria[0].shortcut_time = TextEdit::new("10:15");
    let req = ed.build_request().unwrap();
    assert_eq!(
        req.configuration.launch.unwrap().when,
        vec![LaunchCriterion::At {
            at: "2026-12-24T10:15".into(),
            zone: "Europe/Paris".into()
        }]
    );

    ed.schedule.criteria[0].shortcut_date = TextEdit::new("2026-02-30");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.date"
    );
}

#[test]
fn choosing_advanced_cron_keeps_expression_and_switches_editor_mode() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    panel.schedule_new_mission();

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("en", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Default schedule starts in Daily mode with its time field visible.
    assert!(rt.find("mission-calendar-criterion-time-0").is_some());

    // Choosing Advanced (cron) keeps "0 9 * * *" and switches mode to Custom without Daily fields.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        assert_eq!(row.cron_shortcut(), CronShortcut::Daily);
        row.select_cron_shortcut(CronShortcut::Custom);
        assert_eq!(row.cron_shortcut(), CronShortcut::Custom);
        assert_eq!(row.primary.text, "0 9 * * *");
    });
    rt.frame(0.02);
    assert!(
        rt.find("mission-calendar-criterion-time-0").is_none(),
        "Advanced (cron) mode should hide the Daily time field"
    );
    assert!(rt.find("mission-calendar-criterion-primary-0").is_some());

    // Editing a matching cron while explicitly in Advanced keeps Advanced mode; loading an
    // expression still recognises its initial shortcut mode.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.primary = TextEdit::new("0 8 * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Custom);
        assert_eq!(row.shortcut_time.text, "08:00");

        let loaded_daily = CriterionDraft::from_criterion(
            &LaunchCriterion::Cron {
                expression: "0 8 * * *".into(),
                zone: "UTC".into(),
            },
            "UTC",
        )
        .unwrap();
        assert_eq!(loaded_daily.cron_shortcut(), CronShortcut::Daily);
        assert_eq!(loaded_daily.shortcut_time.text, "08:00");

        let loaded_minutes = CriterionDraft::from_criterion(
            &LaunchCriterion::Cron {
                expression: "*/15 * * * *".into(),
                zone: "UTC".into(),
            },
            "UTC",
        )
        .unwrap();
        assert_eq!(loaded_minutes.cron_shortcut(), CronShortcut::Minutes);
        assert_eq!(loaded_minutes.shortcut_minutes, 15);

        let loaded_custom = CriterionDraft::from_criterion(
            &LaunchCriterion::Cron {
                expression: "*/7 * * * *".into(),
                zone: "UTC".into(),
            },
            "UTC",
        )
        .unwrap();
        assert_eq!(loaded_custom.cron_shortcut(), CronShortcut::Custom);
    });
}

#[test]
fn title_only_edit_of_unprojectable_and_projectable_calendars_sends_no_launch() {
    // 1. Server omits `launch` when a stored schedule cannot be projected (e.g. `every: "2 hours"`
    // without event conditions): Rune retains it read-only and sends no `launch` on title-only save.
    let mut unprojectable = calendar_json(
        "cal_every_2h",
        "Every two hours",
        false,
        Some("msn_every"),
        None,
        None,
    );
    unprojectable["rules"] = json!([{
        "automationID": "aut_every_2h",
        "trigger": { "type": "every", "every": "2 hours" },
        "tz": "UTC",
        "runCount": 0
    }]);
    let view = decode_calendar(unprojectable);
    assert!(view.launch.is_none());
    assert!(editor::is_retained_policy(&view));

    let mut editor = CalendarEditor::from_view(&view);
    assert!(
        editor.schedule.retained_opaque,
        "missing launch projection must stay retained rather than fabricating a default cron"
    );
    assert!(editor.schedule.criteria.is_empty());

    editor.title = TextEdit::new("Renamed interval");
    let req = editor.build_request().unwrap();
    assert_eq!(req.configuration.title.as_deref(), Some("Renamed interval"));
    assert!(req.configuration.objective.is_none());
    assert!(req.configuration.notes.is_none());
    assert!(req.configuration.template.is_none());
    assert!(req.configuration.launch.is_none());
    assert!(req.configuration.profiles.is_none());
    let wire = serde_json::to_value(&req).unwrap();
    assert!(
        wire["configuration"].get("launch").is_none(),
        "title-only save must omit launch from the serialized request"
    );
    assert!(
        wire["configuration"].get("objective").is_none(),
        "title-only save must omit untouched objective"
    );
    assert!(
        wire["configuration"].get("template").is_none(),
        "title-only save must omit untouched template"
    );
    assert!(
        wire["configuration"].get("profiles").is_none(),
        "untouched profiles must be omitted from the serialized request"
    );

    // Explicitly replacing the stored policy sends `launch` even when profiles were untouched.
    editor.schedule.replace_retained();
    assert!(!editor.schedule.retained_opaque);
    let replaced = editor.build_request().unwrap();
    assert!(replaced.configuration.launch.is_some());

    // 2. Projectable cron calendar: switching to Advanced (cron) without changing the expression,
    // or making a whitespace-only cron edit, still omits `launch` so concurrent schedule edits
    // made elsewhere are never overwritten.
    let cron_view = decode_calendar(calendar_json(
        "cal_daily",
        "Daily check",
        false,
        Some("msn_daily"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    ));
    let mut cron_editor = CalendarEditor::from_view(&cron_view);
    assert!(!cron_editor.schedule.retained_opaque);
    cron_editor.schedule.criteria[0].select_cron_shortcut(CronShortcut::Custom);
    cron_editor.schedule.criteria[0].primary = TextEdit::new("0  9 * * *");
    cron_editor.title = TextEdit::new("Daily check (renamed)");
    let cron_req = cron_editor.build_request().unwrap();
    assert!(
        cron_req.configuration.launch.is_none(),
        "choosing Advanced or changing only cron whitespace must not send launch"
    );

    // 3. A v3 programmed Mission with only a coordinator model override (or no profiles) saves
    // cleanly when profiles are untouched, on both title-only and schedule-only edits.
    let mut partial_profiles = calendar_json(
        "cal_partial_prof",
        "Coordinator override only",
        false,
        Some("msn_part"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    partial_profiles["mission"]["profiles"] = json!({
        "coordinator": {
            "model": { "providerID": "openai", "id": "gpt-5" }
        }
    });
    let partial_view = decode_calendar(partial_profiles);
    let mut partial_ed = CalendarEditor::from_view(&partial_view);
    partial_ed.title = TextEdit::new("Renamed override mission");
    let partial_title_req = partial_ed.build_request().unwrap();
    assert!(partial_title_req.configuration.launch.is_none());
    assert!(partial_title_req.configuration.profiles.is_none());

    partial_ed.schedule.criteria[0].primary = TextEdit::new("0 10 * * *");
    let partial_sched_req = partial_ed.build_request().unwrap();
    assert!(partial_sched_req.configuration.launch.is_some());
    assert!(partial_sched_req.configuration.profiles.is_none());

    let mut no_profiles = calendar_json(
        "cal_no_prof",
        "No profiles",
        false,
        Some("msn_noprof"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    no_profiles["mission"]
        .as_object_mut()
        .unwrap()
        .remove("profiles");
    let no_prof_view = decode_calendar(no_profiles);
    let mut no_prof_ed = CalendarEditor::from_view(&no_prof_view);
    no_prof_ed.title = TextEdit::new("Renamed no-profile mission");
    let no_prof_req = no_prof_ed.build_request().unwrap();
    assert!(no_prof_req.configuration.launch.is_none());
    assert!(no_prof_req.configuration.profiles.is_none());

    // Changing only the template (e.g. via a saved configuration without profiles) is allowed
    // when profiles are unchanged and omitted.
    no_prof_ed.template = codenomad_client::missions::Template::Debug;
    let template_only_req = no_prof_ed.build_request().unwrap();
    assert_eq!(
        template_only_req.configuration.template,
        Some(codenomad_client::missions::Template::Debug)
    );
    assert!(template_only_req.configuration.profiles.is_none());
    assert!(template_only_req.configuration.launch.is_none());
}

#[test]
fn shortcut_picker_selects_by_index_across_non_default_locale() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    panel.schedule_new_mission();

    // Render in French while the global/callback locale outside `with_locale` stays English.
    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("fr", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Open the shortcut picker and click option 1 ("Toutes les N heures" -> CronShortcut::Hours).
    let (tx, ty) = rt
        .find("mission-calendar-criterion-shortcut-0-trigger")
        .expect("shortcut trigger");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);

    let (ox, oy) = rt.find("option1").expect("hours shortcut option");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);

    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    let row = &draft.calendar.as_ref().unwrap().schedule.criteria[0];
    assert_eq!(row.cron_shortcut(), CronShortcut::Hours);
    assert_eq!(row.primary.text, "0 */4 * * *");
}

#[test]
fn unvalidatable_projected_criteria_stay_retained_for_metadata_saves() {
    // Mixed-case forge host `GitHub.com` is rejected by Rune's client validation (`Url::parse`
    // lowercases hosts), so loading treats the policy as retained and title-only saves succeed.
    let view = decode_calendar(calendar_json(
        "cal_mixed_host",
        "Mixed host watcher",
        false,
        Some("msn_mh"),
        Some(json!({
            "when": [{
                "kind": "repository-activity",
                "provider": "github",
                "host": "GitHub.com",
                "repository": "org/repo",
                "event": "pull-request-created"
            }]
        })),
        None,
    ));
    assert!(editor::is_retained_policy(&view));

    let mut editor = CalendarEditor::from_view(&view);
    assert!(editor.schedule.retained_opaque);
    assert!(editor.schedule.criteria.is_empty());

    editor.title = TextEdit::new("Renamed mixed host watcher");
    let req = editor.build_request().unwrap();
    assert_eq!(
        req.configuration.title.as_deref(),
        Some("Renamed mixed host watcher")
    );
    assert!(req.configuration.launch.is_none());
}

#[test]
fn schedule_only_edit_omits_unchanged_metadata_fields() {
    let mut cal_json = calendar_json(
        "cal_meta_diff",
        "Morning review",
        false,
        Some("msn_md"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    cal_json["mission"]["notes"] = json!("Keep notes");
    let view = decode_calendar(cal_json);
    let mut editor = CalendarEditor::from_view(&view);

    // No edits at all -> empty patch.
    let noop = editor.build_request().unwrap();
    assert!(noop.configuration.is_empty_patch());

    // Schedule-only edit sends only `launch`, omitting title, objective, notes, template, and profiles.
    editor.schedule.criteria[0].primary = TextEdit::new("0 10 * * *");
    let sched_only = editor.build_request().unwrap();
    assert!(!sched_only.configuration.is_empty_patch());
    assert!(sched_only.configuration.launch.is_some());
    assert!(sched_only.configuration.title.is_none());
    assert!(sched_only.configuration.objective.is_none());
    assert!(sched_only.configuration.notes.is_none());
    assert!(sched_only.configuration.template.is_none());
    assert!(sched_only.configuration.profiles.is_none());
    let wire = serde_json::to_value(&sched_only).unwrap();
    let cfg = wire["configuration"].as_object().unwrap();
    assert_eq!(cfg.len(), 1);
    assert!(cfg.contains_key("launch"));

    // Clearing previously non-empty notes sends `notes: ""` without touching other unchanged fields.
    editor.schedule.criteria[0].primary = TextEdit::new("0 9 * * *");
    editor.notes = TextEdit::new("");
    let clear_notes = editor.build_request().unwrap();
    assert_eq!(clear_notes.configuration.notes.as_deref(), Some(""));
    assert!(clear_notes.configuration.title.is_none());
    assert!(clear_notes.configuration.objective.is_none());
    assert!(clear_notes.configuration.template.is_none());
    assert!(clear_notes.configuration.launch.is_none());

    // Updating profiles on a Debug calendar without changing its playbook omits `template`,
    // validates roles against Debug in Rune, and passes client save validation.
    use codenomad_client::missions::{ExecutionProfile, ModelRef, Profiles, Template};
    let make_exec = |model: &str| ExecutionProfile {
        agent: Some("build".into()),
        model: Some(ModelRef {
            provider_id: "anthropic".into(),
            id: model.into(),
            variant: None,
        }),
    };
    let debug_profiles = |model: &str| {
        let p = make_exec(model);
        Profiles {
            coordinator: Some(p.clone()),
            roles: Some(
                Template::Debug
                    .allowed_roles()
                    .iter()
                    .map(|r| ((*r).to_owned(), p.clone()))
                    .collect(),
            ),
        }
    };
    let mut debug_json = calendar_json(
        "cal_debug_prof",
        "Debug mission",
        false,
        Some("msn_dbg"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    debug_json["mission"]["template"] = json!("debug");
    debug_json["mission"]["profiles"] = serde_json::to_value(debug_profiles("sonnet")).unwrap();
    let debug_view = decode_calendar(debug_json);
    let mut debug_ed = CalendarEditor::from_view(&debug_view);
    debug_ed.profiles = Some(debug_profiles("opus"));
    let debug_req = debug_ed.build_request().unwrap();
    assert!(debug_req.configuration.template.is_none());
    assert!(debug_req.configuration.profiles.is_some());

    // Supplying Custom-only roles for a Debug calendar is still rejected locally by Rune.
    debug_ed.profiles = Some(Profiles {
        coordinator: Some(make_exec("opus")),
        roles: Some(std::collections::BTreeMap::from([(
            "specialist".into(),
            make_exec("opus"),
        )])),
    });
    assert_eq!(
        debug_ed.build_request().unwrap_err(),
        "missions.recurrence.profilesRequired"
    );
}

#[test]
fn editor_validation_targets_zone_and_source_and_files_changed_is_multiline() {
    let cal = decode_calendar(calendar_json(
        "cal_val",
        "Daily check",
        false,
        Some("msn_val"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    ));
    let mut ed = CalendarEditor::from_view(&cal);

    // Invalid Cron timezone reports error.zone, not error.cron.
    ed.schedule.criteria[0].secondary = TextEdit::new("Europe / Paris");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.zone"
    );

    // Invalid GitHub repo with a valid author reports error.source, not error.author.
    ed.schedule.criteria[0].switch_kind(CriterionKind::GithubPullRequest, "UTC");
    ed.schedule.criteria[0].primary = TextEdit::new("not-a-repo");
    ed.schedule.criteria[0].secondary = TextEdit::new("alice");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.source"
    );
    ed.schedule.criteria[0].primary = TextEdit::new("org/repo");
    ed.schedule.criteria[0].secondary = TextEdit::new("bad author!");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.author"
    );

    // Invalid forge host on RepositoryActivity with valid author reports error.source.
    ed.schedule.criteria[0].switch_kind(CriterionKind::RepositoryActivity, "UTC");
    ed.schedule.criteria[0].host = TextEdit::new("bad host");
    ed.schedule.criteria[0].primary = TextEdit::new("org/repo");
    ed.schedule.criteria[0].author = TextEdit::new("alice");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.source"
    );

    // Render calendar editor with FilesChanged + RepositoryActivity: verify multiline FilesChanged,
    // Host label, framed header close button, footer order, empty-objective Save disable, and Escape.
    let mut panel = test_panel("http://127.0.0.1:1/");
    let cal_ui = decode_calendar(calendar_json(
        "cal_ui",
        "Watch files",
        false,
        Some("msn_ui"),
        Some(json!({
            "when": [
                {"kind": "files-changed", "paths": ["Cargo.toml"]},
                {
                    "kind": "repository-activity",
                    "provider": "gitlab",
                    "host": "gitlab.com",
                    "repository": "group/proj",
                    "event": "pull-request-created"
                }
            ]
        })),
        None,
    ));
    panel.summaries = vec![summary("msn_ui", Status::Active, Some(RunState::Prepared))];
    panel.calendars.entries = vec![cal_ui];
    panel.select("msn_ui");
    panel.open_calendar_editor("cal_ui");

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (420.0, 1200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("mission-calendar-close").is_some());
    let els = rt.elements();
    let cancel_rect = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-cancel"))
        .expect("cancel button")
        .rect;
    let save_rect = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-save"))
        .expect("save button")
        .rect;
    assert!(
        cancel_rect[0] < save_rect[0],
        "Cancel must appear before Save: cancel={cancel_rect:?} save={save_rect:?}"
    );
    let tree = rt.accessibility_json();
    let host_node = find_node(&tree, "mission-calendar-criterion-host-1").expect("host field");
    let input = find_node(host_node, "input").expect("editable host");
    assert_eq!(input["name"], "Host");

    // FilesChanged field accepts multiline input via Enter.
    rt.update(|s, _| {
        s.0.calendars.editor.as_mut().unwrap().schedule.criteria[0].primary = TextEdit::new("");
    });
    rt.frame(0.02);
    let (fx, fy) = rt.find("mission-calendar-criterion-primary-0").unwrap();
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.02);
    rt.key(rune::Key::Text("Cargo.toml".into()).into());
    rt.key(rune::Key::Enter.into());
    rt.key(rune::Key::Text("src/lib.rs".into()).into());
    rt.frame(0.02);
    assert_eq!(
        rt.state
            .0
            .calendars
            .editor
            .as_ref()
            .unwrap()
            .schedule
            .criteria[0]
            .primary
            .text,
        "Cargo.toml\nsrc/lib.rs"
    );

    // Clearing objective disables Save.
    rt.update(|s, _| {
        s.0.calendars.editor.as_mut().unwrap().objective = TextEdit::new("   ");
    });
    rt.frame(0.02);
    let empty_tree = rt.accessibility_json();
    let save_node = find_node(&empty_tree, "mission-calendar-save").expect("save button");
    assert!(
        save_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|st| st == "disabled")),
        "Save must be disabled when objective is empty: {save_node}"
    );

    // Pressing Escape inside the calendar editor closes it cleanly.
    let (tx, ty) = rt.find("mission-calendar-edit-title").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(
        rt.state.0.calendars.editor.is_none(),
        "Escape must close inline calendar editor"
    );
}
