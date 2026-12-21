use super::{
    collect_names, collect_values, find_input, find_node, has_state, press_key, render_form,
    state_with_form, tap,
};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

#[test]
fn duplicate_empty_and_blank_label_options_stay_consistent_across_seed_render_and_validation() {
    crate::strings::with_locale("en", || {
        let form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-norm".into(),
            title: "Normalization".into(),
            fields: vec![
                json!({
                    "key": "choice",
                    "title": "Choice",
                    "type": "string",
                    "options": [
                        {"value": "", "label": "Empty"},
                        {"value": "prod", "label": "Production"},
                        {"value": "prod", "label": "Production duplicate"},
                        {"value": "internal_choice_key", "label": "   "},
                        {"value": "internal_unlabeled_key"}
                    ]
                }),
                json!({
                    "key": "tags",
                    "title": "Tags",
                    "type": "multiselect",
                    "default": ["", "alpha", "stale_removed"],
                    "options": [
                        {"value": "", "label": "Empty"},
                        {"value": "alpha", "label": "Alpha"},
                        {"value": "alpha", "label": "Alpha duplicate"}
                    ]
                }),
                json!({
                    "key": "constrained_empty",
                    "title": "Constrained",
                    "type": "string",
                    "options": []
                }),
            ],
        };
        let (mut state, _rx) = state_with_form(form);
        // Simulate a stale retained empty selection before re-seeding on refresh.
        {
            let a = state.agent.as_mut().unwrap();
            a.drafts
                .get_mut(&("form-norm".into(), "tags".into()))
                .unwrap()
                .selected
                .insert("".into());
            agent_forms::seed(&a.forms, &mut a.drafts);
        }
        let mut rt = Runtime::new(state, render_form, (420.0, 960.0), Env::new(false, 1.0));
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let mut names = Vec::new();
        collect_names(&tree, &mut names);
        for leaked in ["internal_choice_key", "internal_unlabeled_key"] {
            assert!(
                !names.iter().any(|n| n.contains(leaked)),
                "raw option value {leaked} leaked into accessible names: {names:?}"
            );
            assert!(
                !rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref().is_some_and(|t| t.contains(leaked))),
                "raw option value {leaked} leaked into visible text"
            );
        }

        // Closed choice renders no textarea at all, only radios + optional Clear control.
        assert!(
            find_node(&tree, "field-choice").is_none()
                && find_node(&tree, "custom-choice").is_none(),
            "closed string choice must not render a textarea"
        );
        assert!(
            find_node(&tree, "field-constrained_empty").is_none()
                && find_node(&tree, "custom-constrained_empty").is_none(),
            "closed string with empty/normalized-away options must not render a textarea"
        );

        let radio_group = find_node(&tree, &agent_forms::field_group_key("choice")).unwrap();
        let radios = radio_group["children"].as_array().unwrap();
        // Optional declared empty option preserved, duplicate "prod" collapsed -> 4 distinct radios.
        assert_eq!(radios.len(), 4, "{radios:?}");
        assert_eq!(radios[0]["name"], "Empty");
        assert!(has_state(&radios[0], "unchecked"));
        assert_eq!(radios[1]["name"], "Production");
        assert!(has_state(&radios[1], "unchecked"));
        assert_eq!(radios[2]["name"], "Your answer 3");
        assert_eq!(radios[3]["name"], "Your answer 4");

        // Tapping the blank-label option stores its raw protocol value in Draft::choice,
        // submits it, and NEVER leaks it into visible text, accessible names, or accessible values.
        let raw_opt_key = agent_forms::string_option_key("choice", "internal_choice_key");
        tap(&mut rt, &raw_opt_key);
        assert_eq!(
            rt.state.agent.as_ref().unwrap().drafts[&("form-norm".into(), "choice".into())]
                .choice
                .as_deref(),
            Some("internal_choice_key")
        );
        let post_tree = rt.accessibility_json();
        let mut post_names = Vec::new();
        let mut post_values = Vec::new();
        collect_names(&post_tree, &mut post_names);
        collect_values(&post_tree, &mut post_values);
        for leaked in ["internal_choice_key", "internal_unlabeled_key"] {
            assert!(
                !post_names.iter().any(|n| n.contains(leaked)),
                "raw option value {leaked} leaked into accessible names after selection: {post_names:?}"
            );
            assert!(
                !post_values.iter().any(|v| v.contains(leaked)),
                "raw option value {leaked} leaked into accessible values after selection: {post_values:?}"
            );
            assert!(
                !rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref().is_some_and(|t| t.contains(leaked))),
                "raw option value {leaked} leaked into visible text after selection"
            );
        }

        // Multiselect preserves declared "" and sanitizes out undeclared "stale_removed".
        let a = rt.state.agent.as_ref().unwrap();
        let answer = agent_forms::answer(&a.forms[0], &a.drafts).expect("sanitized draft submits");
        assert_eq!(answer["choice"], json!("internal_choice_key"));
        assert_eq!(answer["tags"], json!(["", "alpha"]));

        // Optional closed choice renders no Clear button and clearing its draft omits it.
        let clear_key = agent_forms::clear_option_key("choice");
        assert!(
            find_node(&post_tree, &clear_key).is_none(),
            "optional choice must not render a Clear button"
        );
        rt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-norm".into(), "choice".into()))
                .unwrap()
                .clear_choice();
        });
        let a = rt.state.agent.as_ref().unwrap();
        let cleared_answer =
            agent_forms::answer(&a.forms[0], &a.drafts).expect("cleared optional submits");
        assert!(
            cleared_answer.get("choice").is_none(),
            "clearing an optional closed choice must omit it from the submitted answer"
        );

        // Non-custom string whose raw options normalized away OR explicit empty `options: []`
        // must never accept arbitrary free text.
        rt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-norm".into(), "constrained_empty".into()))
                .unwrap()
                .edit = rune::edit::TextEdit::new("arbitrary free text");
        });
        let a = rt.state.agent.as_ref().unwrap();
        assert!(
            agent_forms::answer(&a.forms[0], &a.drafts).is_err(),
            "non-custom string with raw options must never accept arbitrary free text"
        );

        let empty_closed = json!({
            "key": "closed_empty",
            "title": "Closed empty",
            "type": "string",
            "custom": false,
            "options": []
        });
        let arbitrary_draft = agent_forms::Draft {
            edit: rune::edit::TextEdit::new("not allowed"),
            ..Default::default()
        };
        assert!(
            agent_forms::value(&empty_closed, &arbitrary_draft).is_err(),
            "explicit empty options array on closed string must reject arbitrary text"
        );
        let arbitrary_choice = agent_forms::Draft {
            choice: Some("not allowed".into()),
            ..Default::default()
        };
        assert!(
            agent_forms::value(&empty_closed, &arbitrary_choice).is_err(),
            "explicit empty options array on closed string must reject arbitrary choice"
        );

        // Malformed option shapes (missing, null, or non-array options) must be rejected by
        // both supported() and value().
        for malformed in [
            json!({"key": "bad_multi_missing", "type": "multiselect"}),
            json!({"key": "bad_multi_null", "type": "multiselect", "options": null}),
            json!({"key": "bad_multi_str", "type": "multiselect", "options": "nope"}),
            json!({"key": "bad_str_null", "type": "string", "options": null}),
            json!({"key": "bad_str_obj", "type": "string", "options": {"a": 1}}),
        ] {
            let bad_form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-bad-opt".into(),
                title: "Bad".into(),
                fields: vec![malformed.clone()],
            };
            assert!(
                !agent_forms::supported(&bad_form),
                "malformed options shape must be unsupported: {malformed}"
            );
            assert!(
                agent_forms::value(&malformed, &agent_forms::Draft::default()).is_err(),
                "malformed options shape must fail validation: {malformed}"
            );
        }

        // Refresh adding closed options to an existing free-text field reconciles retained
        // draft.edit so incompatible free text is dropped and matching text becomes a choice.
        let mut transition_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-kind-transition".into(),
            title: "Kind transition".into(),
            fields: vec![
                json!({"key": "dropped_edit", "title": "Drop", "type": "string"}),
                json!({"key": "promoted_edit", "title": "Promote", "type": "string"}),
            ],
        };
        let mut transition_drafts = agent_forms::Drafts::default();
        agent_forms::seed(&[transition_form.clone()], &mut transition_drafts);
        transition_drafts
            .get_mut(&("form-kind-transition".into(), "dropped_edit".into()))
            .unwrap()
            .choose("incompatible free text");
        transition_drafts
            .get_mut(&("form-kind-transition".into(), "promoted_edit".into()))
            .unwrap()
            .choose("opt_b");
        transition_form.fields[0]["options"] = json!([{"value": "opt_a", "label": "Opt A"}]);
        transition_form.fields[1]["options"] = json!([{"value": "opt_b", "label": "Opt B"}]);
        agent_forms::seed(&[transition_form.clone()], &mut transition_drafts);
        assert_eq!(
            transition_drafts[&("form-kind-transition".into(), "dropped_edit".into())]
                .edit
                .text,
            ""
        );
        assert_eq!(
            transition_drafts[&("form-kind-transition".into(), "promoted_edit".into())]
                .choice
                .as_deref(),
            Some("opt_b")
        );
        let transitioned_ans = agent_forms::answer(&transition_form, &transition_drafts)
            .expect("reconciled closed choices must submit cleanly");
        assert!(transitioned_ans.get("dropped_edit").is_none());
        assert_eq!(transitioned_ans["promoted_edit"], json!("opt_b"));
        transition_drafts
            .get_mut(&("form-kind-transition".into(), "dropped_edit".into()))
            .unwrap()
            .choose_option("opt_a");
        let after_pick = agent_forms::answer(&transition_form, &transition_drafts)
            .expect("picking a radio after transition must submit cleanly");
        assert_eq!(after_pick["dropped_edit"], json!("opt_a"));

        // Custom multiselect preserves structured hidden defaults verbatim (including embedded
        // newlines), keeps custom defaults on option refresh, and promotes custom entries into
        // checked options when a refresh declares them so they disappear from the custom editor
        // and can be unchecked cleanly.
        let custom_multi_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-custom-multi".into(),
            title: "Custom tags".into(),
            fields: vec![
                json!({
                    "key": "hidden_tags",
                    "type": "multiselect",
                    "custom": true,
                    "hidden": true,
                    "required": true,
                    "options": [],
                    "default": ["", "team\nlocal"]
                }),
                json!({
                    "key": "mixed_tags",
                    "title": "Mixed",
                    "type": "multiselect",
                    "custom": true,
                    "options": [{"value": "opt_a", "label": "Opt A"}],
                    "default": ["opt_a", "team-local", "custom-keep"]
                }),
            ],
        };
        let (state, _rx) = state_with_form(custom_multi_form);
        let mut custom_rt = Runtime::new(state, render_form, (420.0, 680.0), Env::new(false, 1.0));
        custom_rt.frame(0.0);
        {
            let a = custom_rt.state.agent.as_ref().unwrap();
            let ans = agent_forms::answer(&a.forms[0], &a.drafts)
                .expect("custom multiselect defaults must submit cleanly");
            assert_eq!(
                ans["hidden_tags"],
                json!(["", "team\nlocal"]),
                "hidden structured custom default must round-trip verbatim without dropping items or splitting on newline"
            );
            assert_eq!(
                ans["mixed_tags"],
                json!(["opt_a", "team-local", "custom-keep"])
            );
        }

        // Refresh removes opt_a and promotes team-local into a labeled option.
        custom_rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[1]["options"] = json!([
                {"value": "opt_b", "label": "Opt B"},
                {"value": "team-local", "label": "Team Local"}
            ]);
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        custom_rt.frame(1.0 / 60.0);
        custom_rt.frame(1.0);
        let promoted_tree = custom_rt.accessibility_json();
        let promoted_key = agent_forms::multi_option_key("mixed_tags", "team-local");
        let promoted_box = find_node(&promoted_tree, &promoted_key).expect("promoted checkbox");
        assert_eq!(promoted_box["name"], "Team Local");
        assert!(has_state(promoted_box, "checked"));
        let custom_input = find_input(&promoted_tree, "custom-mixed_tags");
        assert_eq!(
            custom_input["value"], "custom-keep",
            "promoted option must leave the custom editor and preserve unrelated custom entries"
        );
        // Toggling Team Local off removes it completely from the submitted answer.
        let promoted_pos = custom_rt.find(&promoted_key);
        tap(&mut custom_rt, &promoted_key);
        let after_tap_tree = custom_rt.accessibility_json();
        let after_tap_box = find_node(&after_tap_tree, &promoted_key).expect("checkbox after tap");
        let a = custom_rt.state.agent.as_ref().unwrap();
        let d = &a.drafts[&("form-custom-multi".into(), "mixed_tags".into())];
        assert!(
            has_state(after_tap_box, "unchecked"),
            "promoted checkbox must uncheck on tap (pos={promoted_pos:?}, selected={:?}, preserved_custom={:?}, custom={:?}, box={after_tap_box})",
            d.selected,
            d.preserved_custom,
            d.custom.text
        );
        let refreshed_ans = agent_forms::answer(&a.forms[0], &a.drafts)
            .expect("custom default survives option refresh and uncheck");
        assert_eq!(refreshed_ans["hidden_tags"], json!(["", "team\nlocal"]));
        assert_eq!(refreshed_ans["mixed_tags"], json!(["custom-keep"]));
    });
}

#[test]
fn kind_changes_custom_option_authority_multiline_defaults_selection_and_unanswerable_errors() {
    crate::strings::with_locale("en", || {
        // 1. Selecting a radio and refreshing the field without options never copies the raw wire
        // value into the new textbox; incompatible kind transitions (e.g. hidden multiselect ->
        // required boolean with default: true) reseed cleanly instead of blocking submission.
        let form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-kind-reseed".into(),
            title: "Kind transitions".into(),
            fields: vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "options": [{"value": "internal_prod", "label": "Production"}]
                }),
                json!({
                    "key": "gate",
                    "type": "multiselect",
                    "hidden": true,
                    "options": [{"value": "x", "label": "X"}],
                    "default": ["x"]
                }),
            ],
        };
        let (state, _rx) = state_with_form(form);
        let mut rt = Runtime::new(state, render_form, (420.0, 640.0), Env::new(false, 1.0));
        rt.frame(0.0);
        tap(
            &mut rt,
            &agent_forms::string_option_key("env", "internal_prod"),
        );
        assert_eq!(
            rt.state.agent.as_ref().unwrap().drafts[&("form-kind-reseed".into(), "env".into())]
                .choice
                .as_deref(),
            Some("internal_prod")
        );

        rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields = vec![
                json!({"key": "env", "title": "Environment", "type": "string"}),
                json!({
                    "key": "gate",
                    "title": "Gate",
                    "type": "boolean",
                    "required": true,
                    "hidden": true,
                    "default": true
                }),
            ];
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0);
        let tree = rt.accessibility_json();
        let env_input = find_input(&tree, "field-env");
        assert_eq!(
            env_input["value"].as_str().unwrap_or(""),
            "",
            "dropping options must never copy a radio wire value into the textbox"
        );
        let mut visible_values = Vec::new();
        collect_values(&tree, &mut visible_values);
        assert!(
            !visible_values.iter().any(|v| v.contains("internal_prod"))
                && !rt.elements().iter().any(|e| e
                    .text
                    .as_deref()
                    .is_some_and(|t| t.contains("internal_prod"))),
            "wire choice ID leaked after removing options"
        );
        let a = rt.state.agent.as_ref().unwrap();
        let ans = agent_forms::answer(&a.forms[0], &a.drafts)
            .expect("reseeded required boolean default must submit cleanly");
        assert!(ans.get("env").is_none());
        assert_eq!(ans["gate"], json!(true));

        // 2. Declared multiselect options have one authoritative selection state: typing a
        // declared option's wire value into custom text cannot submit it while unchecked.
        // 3. Visible multiline custom default stays intact when appending a new line.
        // 4. Identical snapshot refresh keeps focus and partial selection inside custom editor.
        let multi_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-multi-edges".into(),
            title: "Multi edges".into(),
            fields: vec![
                json!({
                    "key": "targets",
                    "title": "Targets",
                    "type": "multiselect",
                    "custom": true,
                    "options": [{"value": "prod", "label": "Production"}],
                    "default": ["prod", "custom-keep"]
                }),
                json!({
                    "key": "multiline",
                    "title": "Multiline",
                    "type": "multiselect",
                    "custom": true,
                    "options": [],
                    "default": ["team\nlocal"]
                }),
            ],
        };
        let (state, _rx) = state_with_form(multi_form);
        let mut mrt = Runtime::new(state, render_form, (420.0, 760.0), Env::new(false, 1.0));
        mrt.frame(0.0);

        // Focus custom-targets via real pointer click, select "custom" (0..6) with Shift+Right,
        // then apply an identical snapshot refresh and verify both focus and selection survive.
        let targets_input_el = mrt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("input") && e.path.contains("custom-targets"))
            .expect("custom-targets inner input");
        let targets_input_path = targets_input_el.path.clone();
        let (ix, iy) = (
            targets_input_el.rect[0] + targets_input_el.rect[2] * 0.5,
            targets_input_el.rect[1] + targets_input_el.rect[3] * 0.5,
        );
        mrt.pointer_down(ix, iy);
        mrt.pointer_up(ix, iy);
        mrt.frame(1.0 / 60.0);
        assert!(
            mrt.elements()
                .into_iter()
                .any(|e| e.path == targets_input_path && e.focused),
            "clicking custom-targets must focus its inner editor"
        );
        press_key(&mut mrt, Key::Home);
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        for _ in 0..6 {
            let ev = KeyEvent {
                key: Key::Right,
                mods: shift,
            };
            mrt.key(ev.clone());
            mrt.key_up(ev);
            mrt.frame(1.0 / 60.0);
        }
        {
            let d = &mrt.state.agent.as_ref().unwrap().drafts
                [&("form-multi-edges".into(), "targets".into())];
            assert_eq!(
                (d.custom.anchor, d.custom.focus),
                (0, 6),
                "Shift+Right must select the first 6 bytes before refresh"
            );
        }
        mrt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        mrt.frame(2.0 / 60.0);
        assert!(
            mrt.elements()
                .into_iter()
                .any(|e| e.path == targets_input_path && e.focused),
            "identical snapshot refresh must preserve focus inside custom multiselect editor"
        );
        {
            let d = &mrt.state.agent.as_ref().unwrap().drafts
                [&("form-multi-edges".into(), "targets".into())];
            assert_eq!(
                (d.custom.anchor, d.custom.focus),
                (0, 6),
                "identical snapshot refresh must not collapse TextEdit selection"
            );
        }

        // Type "prod" in custom-targets while Production is checked, then uncheck Production.
        mrt.update(|s, _| {
            let d = s
                .agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-multi-edges".into(), "targets".into()))
                .unwrap();
            d.custom_editor().text = "prod\nextra-custom".into();
        });
        mrt.frame(1.0);
        let prod_box = agent_forms::multi_option_key("targets", "prod");
        tap(&mut mrt, &prod_box);
        let mtree = mrt.accessibility_json();
        assert!(has_state(
            find_node(&mtree, &prod_box).unwrap(),
            "unchecked"
        ));

        // Append "new" to visible multiline default field.
        mrt.update(|s, _| {
            let d = s
                .agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-multi-edges".into(), "multiline".into()))
                .unwrap();
            d.custom_editor().text.push_str("\nnew");
        });
        mrt.frame(2.0);
        // Unchecking Production after typing "prod\nextra-custom" removes "prod" from both the
        // checkbox selection and the custom input, submitting only `["extra-custom"]`.
        let a = mrt.state.agent.as_ref().unwrap();
        let mans = agent_forms::answer(&a.forms[0], &a.drafts).expect("valid multiselect answer");
        assert_eq!(mans["targets"], json!(["extra-custom"]));
        assert_eq!(
            mans["multiline"],
            json!(["team\nlocal", "new"]),
            "editing a visible multiline custom default must preserve the structured entry intact"
        );
    });

    // 5. Required closed choices with empty/normalized-away options surface an explicit localized
    // error, never fall back to free text, and disable Answer (both unconditional and conditional).
    for (locale, expected_error) in [
        ("en", "Unsupported form"),
        ("fr", "Formulaire non pris en charge"),
    ] {
        crate::strings::with_locale(locale, || {
            for broken_field in [
                json!({"key": "empty_closed", "title": "Pick", "type": "string", "required": true, "options": []}),
                json!({"key": "blank_closed", "title": "Pick", "type": "string", "required": true, "options": [{"value": "", "label": "Empty"}]}),
                json!({"key": "empty_multi", "title": "Tags", "type": "multiselect", "required": true, "options": []}),
            ] {
                let broken_form = Form {
                    tool: None,
                    kind: None,
                    infer_websearch: false,
                    owner: Default::default(),
                    id: "form-unanswerable".into(),
                    title: "Broken".into(),
                    fields: vec![broken_field.clone()],
                };
                assert!(
                    !agent_forms::supported(&broken_form),
                    "required closed choice with zero valid options must be unsupported: {broken_field}"
                );
                let (state, _rx) = state_with_form(broken_form);
                let mut urt =
                    Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
                urt.frame(0.0);
                let utree = urt.accessibility_json();
                let err_node =
                    find_node(&utree, "form-unsupported").expect("localized error banner");
                assert_eq!(err_node["role"], "alert");
                assert_eq!(err_node["name"], expected_error);
                assert!(has_state(
                    find_node(&utree, "answer-question").unwrap(),
                    "disabled"
                ));
                let key = broken_field["key"].as_str().unwrap();
                assert!(
                    find_node(&utree, &format!("field-{key}")).is_none()
                        && find_node(&utree, &format!("custom-{key}")).is_none(),
                    "closed choice must never fall back to a free-text editor"
                );
            }

            // Conditional unanswerable field stays valid while inactive and surfaces the error once active.
            let cond_form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-cond-unanswerable".into(),
                title: "Conditional".into(),
                fields: vec![
                    json!({
                        "key": "mode",
                        "title": "Mode",
                        "type": "string",
                        "default": "ok",
                        "options": [
                            {"value": "ok", "label": "Safe"},
                            {"value": "broken", "label": "Broken"}
                        ]
                    }),
                    json!({
                        "key": "dead_end",
                        "title": "Dead end",
                        "type": "string",
                        "required": true,
                        "options": [],
                        "when": [{"key": "mode", "op": "eq", "value": "broken"}]
                    }),
                ],
            };
            assert!(agent_forms::supported(&cond_form));
            let (state, _rx) = state_with_form(cond_form);
            let mut crt = Runtime::new(state, render_form, (420.0, 560.0), Env::new(false, 1.0));
            crt.frame(0.0);
            let inactive_tree = crt.accessibility_json();
            assert!(find_node(&inactive_tree, "form-unsupported").is_none());
            assert!(!has_state(
                find_node(&inactive_tree, "answer-question").unwrap(),
                "disabled"
            ));
            tap(&mut crt, &agent_forms::string_option_key("mode", "broken"));
            let active_tree = crt.accessibility_json();
            let err_node =
                find_node(&active_tree, "form-unsupported").expect("active unanswerable alert");
            assert_eq!(err_node["name"], expected_error);
            assert!(has_state(
                find_node(&active_tree, "answer-question").unwrap(),
                "disabled"
            ));
            assert!(find_node(&active_tree, "field-dead_end").is_none());
        });
    }
}
