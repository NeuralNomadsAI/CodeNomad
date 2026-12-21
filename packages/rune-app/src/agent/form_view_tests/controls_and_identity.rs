use super::{
    collect_names, find_input, find_node, focused_key, has_state, press_key, render_form,
    state_with_form, tap,
};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Key, Runtime};
use serde_json::json;

#[test]
fn unmarked_form_deduplicates_header_uses_compact_clear_and_single_line_custom_input() {
    let form = Form {
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: crate::agent_api::FormOwner::Session,
        id: "form-single-choice".into(),
        title: "Questions".into(),
        fields: vec![json!({
            "key": "choice",
            "title": "Essai de formulaire",
            "description": "Choisis une option pour verifier la mise en page.",
            "type": "string",
            "required": false,
            "default": "a",
            "custom": true,
            "options": [
                {"value": "a", "label": "Option A"},
                {"value": "b", "label": "Option B"}
            ]
        })],
    };
    let (state, _rx) = state_with_form(form);
    let mut rt = Runtime::new(state, render_form, (420.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    assert!(
        find_node(&tree, "form-eyebrow").is_none(),
        "session question form must omit redundant Question eyebrow"
    );
    let elements = rt.elements();
    let texts: Vec<&str> = elements.iter().filter_map(|e| e.text.as_deref()).collect();
    assert!(
        !texts.contains(&"Questions"),
        "generic 'Questions' title must not stack above single field title: {texts:?}"
    );
    assert_eq!(
        texts
            .iter()
            .filter(|&&t| t == "Essai de formulaire")
            .count(),
        1,
        "single field title must appear once as header: {texts:?}"
    );
    let clear_key = agent_forms::clear_option_key("choice");
    assert!(
        elements
            .iter()
            .all(|e| e.key.as_deref() != Some(clear_key.as_str())),
        "optional radio question must not render a Clear button"
    );
    let custom_key = agent_forms::custom_editor_key("choice");
    let (ix, iy) = rt.find(&custom_key).expect("custom input must mount");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.0);
    rt.paste("alpha\nbeta\r\ngamma");
    rt.frame(0.0);
    let pasted_text = rt
        .state
        .agent
        .as_ref()
        .and_then(|a| {
            a.drafts
                .get(&("form-single-choice".to_owned(), "choice".to_owned()))
        })
        .map(|d| d.custom.text.clone())
        .unwrap_or_default();
    assert_eq!(
        pasted_text, "alpha beta gamma",
        "unmarked Form without FormKind::Question keeps single-line custom input that flattens pasted newlines"
    );
}

#[test]
fn question_form_exposes_native_radio_checkbox_states_localized_names_and_mutation_lock() {
    for (locale, yes_label, no_label, fallback_answer, other_values) in [
        ("en", "Yes", "No", "Your answer", "Other values"),
        ("fr", "Oui", "Non", "Votre réponse", "Autres valeurs"),
    ] {
        crate::strings::with_locale(locale, || {
            let form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-m12".into(),
                title: "Deployment check".into(),
                fields: vec![
                    json!({
                        "key": "raw_confirm_key",
                        "title": "Proceed now?",
                        "type": "boolean",
                        "default": false
                    }),
                    json!({
                        "key": "raw_env_key",
                        "title": "Environment",
                        "description": "Pick deployment target",
                        "type": "string",
                        "custom": true,
                        "options": [
                            {"value": "staging", "label": "Staging", "description": "Pre-production"},
                            {"value": "prod", "label": "Production"}
                        ]
                    }),
                    json!({
                        "key": "raw_scopes_key",
                        "title": "Scopes",
                        "type": "multiselect",
                        "custom": true,
                        "options": [
                            {"value": "api", "label": "API"},
                            {"value": "web", "label": "Web"}
                        ]
                    }),
                    json!({
                        "key": "raw_untitled_key",
                        "type": "string"
                    }),
                ],
            };
            let (state, forms_rx) = state_with_form(form);
            let mut rt = Runtime::new(state, render_form, (480.0, 1400.0), Env::new(true, 1.0));
            rt.frame(0.0);

            let tree = rt.accessibility_json();
            let mut names = Vec::new();
            collect_names(&tree, &mut names);
            for name in &names {
                assert!(
                    !name.contains('●')
                        && !name.contains('○')
                        && !name.contains('☑')
                        && !name.contains('☐'),
                    "simulated glyph leaked into accessible name: {name}"
                );
                for raw_key in [
                    "raw_confirm_key",
                    "raw_env_key",
                    "raw_scopes_key",
                    "raw_untitled_key",
                ] {
                    assert_ne!(name, raw_key, "raw technical key leaked as accessible name");
                }
            }

            // Visible field description is rendered for sighted users as well as a11y metadata.
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some("Pick deployment target")),
                "field description must be rendered visibly"
            );

            // Boolean radios expose native radio-button role + checked/unchecked states.
            let bool_yes = find_node(&tree, "bool-raw_confirm_key-true").unwrap();
            let bool_no = find_node(&tree, "bool-raw_confirm_key-false").unwrap();
            assert_eq!(bool_yes["role"], "radio-button");
            assert_eq!(bool_yes["name"], yes_label);
            assert_eq!(bool_yes["position"], 1);
            assert!(has_state(bool_yes, "unchecked"), "{bool_yes}");
            assert_eq!(bool_no["role"], "radio-button");
            assert_eq!(bool_no["name"], no_label);
            assert_eq!(bool_no["position"], 2);
            assert!(has_state(bool_no, "checked"), "{bool_no}");

            tap(&mut rt, "bool-raw_confirm_key-true");
            let tree = rt.accessibility_json();
            assert!(has_state(
                find_node(&tree, "bool-raw_confirm_key-true").unwrap(),
                "checked"
            ));
            assert!(has_state(
                find_node(&tree, "bool-raw_confirm_key-false").unwrap(),
                "unchecked"
            ));

            // String options expose native radio-button role + selection state + description.
            let staging_key = agent_forms::string_option_key("raw_env_key", "staging");
            let prod_key = agent_forms::string_option_key("raw_env_key", "prod");
            let opt_staging = find_node(&tree, &staging_key).unwrap();
            let opt_prod = find_node(&tree, &prod_key).unwrap();
            let env_group = find_node(&tree, &agent_forms::field_group_key("raw_env_key")).unwrap();
            assert_eq!(env_group["role"], "radio-group");
            assert_eq!(env_group["name"], "Environment");
            assert_eq!(env_group["description"], "Pick deployment target");
            assert_eq!(opt_staging["role"], "radio-button");
            assert_eq!(opt_staging["name"], "Staging");
            assert_eq!(
                opt_staging["description"],
                "Pre-production · Environment · Pick deployment target"
            );
            assert!(has_state(opt_staging, "unchecked"), "{opt_staging}");
            assert!(has_state(opt_prod, "unchecked"), "{opt_prod}");

            tap(&mut rt, &prod_key);
            let tree = rt.accessibility_json();
            assert!(has_state(
                find_node(&tree, &staging_key).unwrap(),
                "unchecked"
            ));
            assert!(has_state(find_node(&tree, &prod_key).unwrap(), "checked"));

            // Multiselect options expose native check-box role + checked/unchecked states.
            let api_key = agent_forms::multi_option_key("raw_scopes_key", "api");
            let web_key = agent_forms::multi_option_key("raw_scopes_key", "web");
            let multi_api = find_node(&tree, &api_key).unwrap();
            let multi_web = find_node(&tree, &web_key).unwrap();
            assert_eq!(multi_api["role"], "check-box");
            assert_eq!(multi_api["name"], "API");
            assert!(has_state(multi_api, "unchecked"), "{multi_api}");
            assert_eq!(multi_web["role"], "check-box");
            assert!(has_state(multi_web, "unchecked"), "{multi_web}");

            tap(&mut rt, &api_key);
            tap(&mut rt, &web_key);
            let tree = rt.accessibility_json();
            assert!(has_state(find_node(&tree, &api_key).unwrap(), "checked"));
            assert!(has_state(find_node(&tree, &web_key).unwrap(), "checked"));

            // Keyboard activation toggles checkboxes and moves/selects radios.
            rt.update(|_, tx| tx.focus(api_key.clone(), true));
            rt.frame(1.0 / 60.0);
            press_key(&mut rt, Key::Text(" ".into()));
            let tree = rt.accessibility_json();
            assert!(has_state(find_node(&tree, &api_key).unwrap(), "unchecked"));

            rt.update(|_, tx| tx.focus(prod_key.clone(), true));
            rt.frame(1.0 / 60.0);
            press_key(&mut rt, Key::Up);
            press_key(&mut rt, Key::Text(" ".into()));
            let tree = rt.accessibility_json();
            assert!(has_state(
                find_node(&tree, &staging_key).unwrap(),
                "checked"
            ));

            // Text fields carry human/localized accessible names, never raw keys, and selecting a
            // radio never copies its raw wire value into the custom text input.
            let env_custom = find_input(&tree, "custom-raw_env_key");
            assert_eq!(env_custom["name"], format!("Environment · {other_values}"));
            assert_eq!(env_custom["description"], "Pick deployment target");
            assert_eq!(
                env_custom["value"].as_str().unwrap_or(""),
                "",
                "selecting a radio must not populate the custom editor with its raw wire value"
            );
            assert!(
                find_node(&tree, "field-raw_env_key").is_none(),
                "option-backed string field must not render a duplicate field editor"
            );
            let scopes_custom = find_input(&tree, "custom-raw_scopes_key");
            assert_eq!(scopes_custom["name"], format!("Scopes · {other_values}"));
            let untitled_input = find_input(&tree, "field-raw_untitled_key");
            assert_eq!(untitled_input["name"], fallback_answer);

            // Real in-flight form submission locks options and text inputs even while model `busy` is false.
            assert!(!rt.state.agent.as_ref().unwrap().busy);
            assert!(!rt.state.agent.as_ref().unwrap().forms_locked());
            tap(&mut rt, "answer-question");
            assert!(
                matches!(
                    forms_rx.try_recv(),
                    Ok(crate::agent::PendingJob::Act(
                        crate::agent_api::Action::Answer(..),
                        _
                    ))
                ),
                "tapping answer-question must dispatch Action::Answer"
            );
            assert!(rt.state.agent.as_ref().unwrap().forms_mutating());
            assert!(!rt.state.agent.as_ref().unwrap().busy);
            let tree = rt.accessibility_json();
            assert!(has_state(
                find_node(&tree, "bool-raw_confirm_key-false").unwrap(),
                "disabled"
            ));
            assert!(has_state(
                find_node(&tree, &staging_key).unwrap(),
                "disabled"
            ));
            assert!(has_state(find_node(&tree, &api_key).unwrap(), "disabled"));
            assert!(has_state(
                find_input(&tree, "custom-raw_env_key"),
                "disabled"
            ));
            assert!(has_state(
                find_input(&tree, "custom-raw_scopes_key"),
                "disabled"
            ));
            tap(&mut rt, "bool-raw_confirm_key-false");
            tap(&mut rt, &api_key);
            assert_eq!(
                rt.state.agent.as_ref().unwrap().drafts
                    [&("form-m12".into(), "raw_confirm_key".into())]
                    .edit
                    .text,
                "true"
            );
            assert!(
                !rt.state.agent.as_ref().unwrap().drafts
                    [&("form-m12".into(), "raw_scopes_key".into())]
                    .selected
                    .contains("api")
            );
            // Screen editor callback also refuses draft mutations while locked.
            rt.update(|s, _| {
                let scope = s.input_scope.clone();
                let edit = s.editor(
                    &scope,
                    crate::screen::Editor::Form(("form-m12".into(), "raw_untitled_key".into())),
                );
                edit.text.push_str("late edit");
            });
            assert_eq!(
                rt.state.agent.as_ref().unwrap().drafts
                    [&("form-m12".into(), "raw_untitled_key".into())]
                    .edit
                    .text,
                ""
            );

            // Reconciliation after the POST finishes keeps Answer/Cancel gated on fresh request
            // authority while leaving the draft fields editable.
            rt.update(|s, _| {
                let a = s.agent.as_mut().unwrap();
                a.forms_lane.busy = false;
                a.forms_lane.reconciling = true;
            });
            rt.frame(1.0 / 60.0);
            let tree = rt.accessibility_json();
            assert!(has_state(
                find_node(&tree, "answer-question").unwrap(),
                "disabled"
            ));
            assert!(has_state(
                find_node(&tree, "cancel-question").unwrap(),
                "disabled"
            ));
            assert!(!has_state(
                find_node(&tree, "bool-raw_confirm_key-false").unwrap(),
                "disabled"
            ));
            assert!(!has_state(
                find_input(&tree, "field-raw_untitled_key"),
                "disabled"
            ));
        });
    }
}

#[test]
fn option_keys_do_not_alias_and_keep_value_identity_across_reorders_and_replacements() {
    crate::strings::with_locale("en", || {
        let form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-alias".into(),
            title: "Hyphen check".into(),
            fields: vec![
                json!({
                    "key": "a-b",
                    "title": "First",
                    "type": "string",
                    "options": [
                        {"value": "c", "label": "Alpha C"},
                        {"value": "d", "label": "Alpha D"}
                    ]
                }),
                json!({
                    "key": "a",
                    "title": "Second",
                    "type": "string",
                    "options": [{"value": "b-c", "label": "Beta BC"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(form);
        let mut rt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        rt.frame(0.0);

        let first_c = agent_forms::string_option_key("a-b", "c");
        let first_d = agent_forms::string_option_key("a-b", "d");
        let second_bc = agent_forms::string_option_key("a", "b-c");
        assert_ne!(first_c, second_bc);

        let tree = rt.accessibility_json();
        assert_eq!(find_node(&tree, &first_c).unwrap()["name"], "Alpha C");
        assert_eq!(find_node(&tree, &second_bc).unwrap()["name"], "Beta BC");
        assert_eq!(
            crate::agent::focused_control_key(&rt.state, Some(&first_c)),
            Some((first_c.clone(), Some("pending-content-form-alias".into())))
        );
        assert_eq!(
            crate::agent::focused_control_key(&rt.state, Some(&second_bc)),
            Some((second_bc.clone(), Some("pending-content-form-alias".into())))
        );

        // Focus "c", then reorder options [c, d] -> [d, c] under the same form ID.
        rt.update(|_, tx| tx.focus(first_c.clone(), true));
        rt.frame(1.0 / 60.0);
        rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[0]["options"] = json!([
                {"value": "d", "label": "Alpha D"},
                {"value": "c", "label": "Alpha C"}
            ]);
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        rt.frame(1.0 / 60.0);
        press_key(&mut rt, Key::Text(" ".into()));
        // Space activates the originally focused option ("c"), NOT the new occupant at index 0 ("d").
        assert_eq!(
            rt.state.agent.as_ref().unwrap().drafts[&("form-alias".into(), "a-b".into())]
                .choice
                .as_deref(),
            Some("c")
        );

        // Replacing "c" with "e" under the same form ID moves focus to the non-answer header
        // anchor (NOT surviving option "d" or replacement "e"), and prunes the removed choice.
        rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[0]["options"] = json!([
                {"value": "e", "label": "Alpha E"},
                {"value": "d", "label": "Alpha D"}
            ]);
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(
            focused_key(&mut rt).as_deref(),
            Some(rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR),
            "removing a focused choice must move focus to a non-answer target, never to a surviving option"
        );
        assert_eq!(
            crate::agent::focused_control_key(&rt.state, Some(&first_c)),
            None
        );
        assert_eq!(
            crate::agent::focused_control_key(&rt.state, Some(&first_d)),
            Some((first_d.clone(), Some("pending-content-form-alias".into())))
        );
        press_key(&mut rt, Key::Text(" ".into()));
        assert_eq!(
            rt.state.agent.as_ref().unwrap().drafts[&("form-alias".into(), "a-b".into())]
                .choice
                .as_deref(),
            None,
            "Space after removing the focused option must not select surviving option d or replacement e"
        );
    });
}

#[test]
fn multiple_untitled_fields_render_distinct_visible_localized_captions_and_descriptions() {
    for (locale, answer_word, other_values) in [
        ("en", "Your answer", "Other values"),
        ("fr", "Votre réponse", "Autres valeurs"),
    ] {
        crate::strings::with_locale(locale, || {
            let form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-untitled".into(),
                title: "Confirm rollout".into(),
                fields: vec![
                    json!({
                        "key": "raw_first",
                        "type": "string",
                        "description": "First helper text",
                        "custom": true,
                        "options": [{"value": "x", "label": "Option X"}]
                    }),
                    json!({
                        "key": "raw_second",
                        "type": "multiselect",
                        "description": "Second helper text",
                        "custom": true,
                        "options": [{"value": "y", "label": "Option Y"}]
                    }),
                ],
            };
            let (state, _rx) = state_with_form(form);
            let mut rt = Runtime::new(state, render_form, (420.0, 680.0), Env::new(false, 1.0));
            rt.frame(0.0);

            let first_caption = format!("{answer_word} 1");
            let second_caption = format!("{answer_word} 2");
            let els = rt.elements();
            assert!(
                els.iter()
                    .any(|e| e.text.as_deref() == Some(first_caption.as_str())),
                "first untitled field must render a visible caption"
            );
            assert!(
                els.iter()
                    .any(|e| e.text.as_deref() == Some(second_caption.as_str())),
                "second untitled field must render a visible caption"
            );
            assert!(
                els.iter()
                    .any(|e| e.text.as_deref() == Some("First helper text")),
                "first field description must be visible"
            );
            assert!(
                els.iter()
                    .any(|e| e.text.as_deref() == Some("Second helper text")),
                "second field description must be visible"
            );

            let tree = rt.accessibility_json();
            assert_eq!(
                find_node(&tree, &agent_forms::field_group_key("raw_first")).unwrap()["name"],
                first_caption
            );
            assert_eq!(
                find_node(&tree, &agent_forms::field_group_key("raw_second")).unwrap()["name"],
                second_caption
            );
            assert_eq!(
                find_input(&tree, "custom-raw_first")["name"],
                format!("{first_caption} · {other_values}")
            );
            assert_eq!(
                find_input(&tree, "custom-raw_second")["name"],
                format!("{second_caption} · {other_values}")
            );
        });
    }
}
