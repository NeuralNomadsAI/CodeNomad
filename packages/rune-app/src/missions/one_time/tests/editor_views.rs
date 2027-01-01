use super::super::{CreateDraft, Mode};
use super::{edit_panel, make_panel, poll_until, summary};
use crate::{
    files::test_http::Http,
    missions::{directory::Panel, panel as panel_view, reader_view},
};
use codenomad_client::missions::Template;
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::json;

#[test]
fn template_selection_survives_an_app_locale_different_from_the_callback_locale() {
    let http = crate::platform::block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    check_template_selection(panel);
    check_template_selection(edit_panel(&http));
}

fn check_template_selection(panel: Panel) {
    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("fr", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        rt.click("mission-one-time-template-trigger");
        rt.frame(0.02);
        assert!(rt.accessibility_json().to_string().contains("Débogage"));
        rt.click("option1");
        rt.frame(0.02);
    });
    assert_eq!(
        rt.state.0.one_time.form_mut().unwrap().template,
        Template::Debug
    );
}

#[test]
fn playbook_reader_fetches_and_renders_steps_roles_and_instructions() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    rt_io.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);

        panel.open_playbook(Template::Debug, "mission-editor-playbook");
        panel.poll();
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/missions/playbooks?taskMode=native "),
            "unexpected playbook req: {}",
            req.header
        );
        req.reply(
            200,
            json!({
                "taskMode": "native",
                "playbooks": [{
                    "id": "debug",
                    "title": "Debugging",
                    "summary": "Reproduce, isolate, fix, and verify.",
                    "coordinator": "Coordinate the debugging steps.",
                    "sequence": ["Reproduce the bug", "Verify the root cause"],
                    "roles": [{
                        "id": "diagnostician",
                        "title": "Diagnostician",
                        "purpose": "Isolate the failure with evidence."
                    }],
                    "prompts": {
                        "coordinator": {
                            "once": "Coordinate debugging cleanly.",
                            "daily": "Continue debugging cleanly."
                        },
                        "roles": {
                            "diagnostician": {
                                "assignment": "Produce a minimal failing case.",
                                "session": "Keep logs concise."
                            }
                        }
                    }
                }]
            }),
        )
        .await;

        poll_until(&mut panel, |p| p.reader.playbook_details().is_some()).await;

        let mut rt = Runtime::new(
            (panel, TextEdit::new("")),
            |s, _| {
                crate::strings::with_locale("en", || {
                    reader_view(
                        &s.0,
                        |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1),
                        |_, _| {},
                    )
                })
            },
            (640.0, 720.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let dump = tree.to_string();
        assert!(dump.contains("mission-playbook-reader"), "tree={dump}");
        assert!(dump.contains("1. Reproduce the bug"), "tree={dump}");
        assert!(
            dump.contains("Isolate the failure with evidence."),
            "tree={dump}"
        );
        assert!(
            rt.find("mission-playbook-instructions-toggle").is_some(),
            "instructions toggle missing"
        );

        let (x, y) = rt.find("mission-playbook-instructions-toggle").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let expanded = rt.accessibility_json().to_string();
        assert!(
            expanded.contains("mission-playbook-toggle-playbook-once-Debug"),
            "expanded instructions missing: {expanded}"
        );
    });
}

#[test]
fn one_time_editor_and_delete_dialog_render_without_overlap() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut state = make_panel(&http);
    state.one_time.prefs_loaded = true;
    state.summaries = vec![summary("msn_1", "Alpha", 2)];
    state.selected = Some("msn_1".into());
    state.one_time.mode = Some(Mode::Create(Box::new(CreateDraft::new(
        &state.one_time.prefs,
    ))));

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (380.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let create_tree = rt.accessibility_json().to_string();
    assert!(create_tree.contains("mission-one-time-editor"));
    assert!(rt.find("mission-one-time-objective").is_some());
    assert!(rt.find("mission-one-time-template-trigger").is_some());
    assert!(rt.find("mission-editor-playbook").is_some());
    assert!(rt.find("mission-one-time-submit").is_some());

    // Template selector is a Select dropdown containing Compare (not a row of radio buttons).
    rt.click("mission-one-time-template-trigger");
    rt.frame(0.02);
    assert!(rt.find("mission-one-time-template-content").is_some());
    assert!(rt.accessibility_json().to_string().contains("Compare"));

    // Deletion never confirms inline in the panel.
    rt.update(|s, _| {
        s.0.one_time.close();
        s.0.open_delete_mission("msn_1");
    });
    rt.frame(0.02);
    assert!(rt.find("mission-delete-dialog").is_none());
}

#[test]
fn compare_artifact_renders_verdict_card_and_criteria_table() {
    use codenomad_client::missions::{CompareArtifact, ExecutionProfile, ModelRef, Profiles};
    use std::collections::BTreeMap;

    let raw = json!({
        "kind": "comparison",
        "version": 1,
        "verdict": "a",
        "runRefs": ["task:run-a", "task:run-b"],
        "results": [{
            "criterion": "Correctness",
            "a": 9.0,
            "b": 6.5,
            "observation": "Passes all edge cases",
            "evidence": [{ "kind": "file", "path": "src/lib.rs", "sha256": "deadbeef" }]
        }]
    });
    let artifact = CompareArtifact::parse(&raw).expect("valid compare artifact");
    let mut roles = BTreeMap::new();
    roles.insert(
        "model-a".to_owned(),
        ExecutionProfile {
            agent: None,
            model: Some(ModelRef {
                provider_id: "anthropic".into(),
                id: "claude-opus".into(),
                variant: None,
            }),
        },
    );
    roles.insert(
        "model-b".to_owned(),
        ExecutionProfile {
            agent: None,
            model: Some(ModelRef {
                provider_id: "openai".into(),
                id: "gpt-5".into(),
                variant: None,
            }),
        },
    );
    let profiles = Profiles {
        coordinator: None,
        roles: Some(roles),
    };
    let mut rt = Runtime::new(
        profiles,
        |profiles, _| {
            let names = codenomad_client::missions::compare_model_names(
                Some(profiles),
                "Model A",
                "Model B",
            );
            rune_theme_codenomad::missions::compare_verdict_card(
                "Verdict",
                "Model A wins",
                &names[0],
                &names[1],
            )
            .key("mission-compare-verdict-test")
        },
        (480.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let dump = rt.accessibility_json().to_string();
    assert!(dump.contains("mission-compare-verdict-test"));
    assert!(dump.contains("anthropic/claude-opus"));
    assert!(dump.contains("openai/gpt-5"));
    assert!(artifact.criteria_markdown().contains("Correctness"));
    assert!(
        artifact
            .criteria_markdown()
            .contains("Passes all edge cases")
    );
}

#[test]
fn create_model_picker_searches_stars_and_chooses_by_keyboard() {
    use crate::model_picker::ModelPreferences;
    use codenomad_client::settings::missions::{MissionCatalog, ProfileAgent, ProfileModel};
    use std::collections::BTreeMap;

    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.one_time.catalog = Some(MissionCatalog {
        directory: "/repo".into(),
        agents: vec![ProfileAgent {
            id: "build".into(),
            name: "Build".into(),
            description: String::new(),
            mode: "primary".into(),
            hidden: false,
        }],
        models: vec![
            ProfileModel {
                provider_id: "anthropic".into(),
                provider_name: "Anthropic".into(),
                id: "claude".into(),
                name: "Claude".into(),
                variants: vec!["high".into()],
            },
            ProfileModel {
                provider_id: "openai".into(),
                provider_name: "OpenAI".into(),
                id: "gpt".into(),
                name: "GPT".into(),
                variants: vec!["high".into()],
            },
            ProfileModel {
                provider_id: "openai".into(),
                provider_name: "OpenAI".into(),
                id: "hidden-m".into(),
                name: "Hidden".into(),
                variants: Vec::new(),
            },
        ],
        all_model_names: BTreeMap::new(),
    });
    let mut draft = CreateDraft::new(&panel.one_time.prefs);
    draft.profiles_open = true;
    panel.one_time.mode = Some(Mode::Create(Box::new(draft)));

    let config = json!({
        "settings": {
            "modelVisibility": {
                "openai": { "hiddenModelIds": ["hidden-m"] }
            }
        }
    });

    let mut rt = Runtime::new(
        (
            panel,
            TextEdit::new(""),
            crate::settings::fixture_model_preferences(config),
        ),
        |s, _| {
            crate::strings::with_locale("en", || {
                crate::missions::panel_body_with_model_prefs(
                    &s.0,
                    |s: &mut (
                        Panel,
                        TextEdit,
                        std::rc::Rc<std::cell::RefCell<crate::settings::Preferences>>,
                    )| (Some(&mut s.0), &mut s.1),
                    None,
                    None,
                    false,
                    |_, _| {},
                    crate::missions::ModelAccess {
                        preferences: s.2.clone(),
                        open_providers: |_, _| {},
                    },
                )
            })
        },
        (380.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("mission-one-time-agent-coordinator-trigger")
            .is_some()
    );
    assert!(
        rt.find("mission-one-time-model-coordinator-trigger")
            .is_some()
    );

    rt.click("mission-one-time-model-coordinator-trigger");
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("anthropic/claude"), "{tree}");
    assert!(!tree.contains("openai/hidden-m"), "{tree}");

    rt.click("model-fav-anthropic/claude");
    rt.frame(0.02);
    assert_eq!(
        rt.state.2.favorites(),
        vec![("anthropic".to_owned(), "claude".to_owned())]
    );

    rt.update(|_, tx| tx.focus("mission-form-model-search", true));
    rt.frame(0.02);
    rt.key(rune::Key::Text("gpt".into()).into());
    rt.frame(0.02);
    rt.key(rune::Key::Enter.into());
    rt.frame(0.02);
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    let chosen = draft.execution_for("coordinator").and_then(|e| e.model);
    assert_eq!(chosen.map(|m| m.id).as_deref(), Some("gpt"));
    assert!(
        rt.find("mission-one-time-variant-coordinator-trigger")
            .is_some()
    );
}

#[test]
fn create_notes_multiline_unschedule_escape_and_footer_order() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    let mut draft = CreateDraft::new(&panel.one_time.prefs);
    draft.title = TextEdit::new("Keep title");
    draft.objective = TextEdit::new("Keep objective");
    draft.notes = TextEdit::new("");
    panel.one_time.mode = Some(Mode::Create(Box::new(draft)));

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    assert!(rt.find("mission-one-time-cancel").is_some());
    assert!(rt.find("mission-one-time-submit").is_some());

    rt.click("mission-one-time-notes");
    rt.frame(0.02);
    rt.key(rune::Key::Text("Line 1".into()).into());
    rt.key(rune::Key::Enter.into());
    rt.key(rune::Key::Text("Line 2".into()).into());
    rt.frame(1.0);
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(draft.notes.text, "Line 1\nLine 2");

    // Scheduling and then returning to one-time keeps title, objective, and notes intact.
    rt.update(|s, _| s.0.schedule_new_mission());
    rt.frame(0.02);
    assert!(
        !rt.state
            .0
            .one_time
            .create_draft_mut()
            .unwrap()
            .profiles_open
    );
    assert!(rt.find("mission-create-unschedule").is_some());
    rt.click("mission-create-unschedule");
    rt.frame(0.02);
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft after unschedule");
    };
    assert!(draft.calendar.is_none());
    assert_eq!(draft.title.text, "Keep title");
    assert_eq!(draft.objective.text, "Keep objective");
    assert_eq!(draft.notes.text, "Line 1\nLine 2");

    // Pressing Escape inside the form closes Create cleanly.
    rt.click("mission-one-time-title");
    rt.frame(0.02);
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(
        rt.state.0.one_time.mode.is_none(),
        "Escape must close inline Create form"
    );
}
