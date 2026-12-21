use super::{
    find_input, find_node, focused_key, has_state, press_key, render_form, state_with_form, tap,
};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Key, Runtime};
use serde_json::json;

#[test]
fn reduced_tab_order_identical_refresh_provenance_removable_multiline_impossible_bounds_and_required_groups()
 {
    crate::strings::with_locale("en", || {
        // 1. Reduced Tab order (macOS Full Keyboard Access off) still visits radios & checkboxes,
        // and required choice groups expose requiredness both visibly (*) and accessibly ("required").
        let form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r6-a11y".into(),
            title: "Choices".into(),
            fields: vec![
                json!({
                    "key": "req_radio",
                    "title": "Required target",
                    "type": "string",
                    "required": true,
                    "options": [
                        {"value": "a", "label": "Alpha"},
                        {"value": "b", "label": "Beta"}
                    ]
                }),
                json!({
                    "key": "opt_radio",
                    "title": "Optional target",
                    "type": "string",
                    "options": [{"value": "c", "label": "Gamma"}]
                }),
                json!({
                    "key": "req_multi",
                    "title": "Required tags",
                    "type": "multiselect",
                    "required": true,
                    "options": [{"value": "x", "label": "Tag X"}]
                }),
                json!({
                    "key": "opt_multi",
                    "title": "Optional tags",
                    "type": "multiselect",
                    "options": [{"value": "y", "label": "Tag Y"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(form);
        let mut rt = Runtime::new(state, render_form, (420.0, 960.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.set_full_keyboard_access(false);
        let tree = rt.accessibility_json();
        assert!(has_state(
            find_node(&tree, &agent_forms::field_group_key("req_radio")).unwrap(),
            "required"
        ));
        assert!(!has_state(
            find_node(&tree, &agent_forms::field_group_key("opt_radio")).unwrap(),
            "required"
        ));
        let req_multi_group = find_node(&tree, &agent_forms::field_group_key("req_multi")).unwrap();
        assert!(
            !has_state(req_multi_group, "required"),
            "role=group must not rely on invalid aria-required"
        );
        assert!(
            req_multi_group["description"]
                .as_str()
                .is_some_and(|d| d.contains("Question Required")),
            "required checkbox group must convey requiredness via accessible description: {req_multi_group}"
        );
        let req_multi_box =
            find_node(&tree, &agent_forms::multi_option_key("req_multi", "x")).unwrap();
        assert!(!has_state(req_multi_box, "required"));
        assert!(
            req_multi_box["description"]
                .as_str()
                .is_some_and(|d| d.contains("Question Required")),
            "keyboard-focused checkbox in required group must inherit localized requiredness hint"
        );
        let opt_multi_group = find_node(&tree, &agent_forms::field_group_key("opt_multi")).unwrap();
        assert!(!has_state(opt_multi_group, "required"));
        assert!(opt_multi_group["description"].is_null());
        let required_markers = rt
            .elements()
            .into_iter()
            .filter(|e| {
                e.key.as_deref() == Some("required-marker") && e.text.as_deref() == Some("*")
            })
            .count();
        assert_eq!(
            required_markers, 2,
            "exactly the two required choice fields must display a visible required marker"
        );

        let alpha_key = agent_forms::string_option_key("req_radio", "a");
        let beta_key = agent_forms::string_option_key("req_radio", "b");
        let gamma_key = agent_forms::string_option_key("opt_radio", "c");
        let tag_x_key = agent_forms::multi_option_key("req_multi", "x");
        press_key(&mut rt, Key::Tab);
        assert_eq!(focused_key(&mut rt).as_deref(), Some(alpha_key.as_str()));
        press_key(&mut rt, Key::Down);
        assert_eq!(focused_key(&mut rt).as_deref(), Some(beta_key.as_str()));
        press_key(&mut rt, Key::Tab);
        assert_eq!(focused_key(&mut rt).as_deref(), Some(gamma_key.as_str()));
        press_key(&mut rt, Key::Tab);
        assert_eq!(focused_key(&mut rt).as_deref(), Some(tag_x_key.as_str()));
        press_key(&mut rt, Key::Enter);
        let after_enter = rt.accessibility_json();
        assert!(has_state(
            find_node(&after_enter, &tag_x_key).unwrap(),
            "checked"
        ));

        // 2. Identical refresh must NOT silently select an already-declared unchecked option when
        // its wire value appears in custom text (for both multiselect and string-with-options).
        let id_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r6-ident".into(),
            title: "Identical refresh".into(),
            fields: vec![
                json!({
                    "key": "multi_env",
                    "title": "Environments",
                    "type": "multiselect",
                    "custom": true,
                    "options": [{"value": "prod", "label": "Production"}]
                }),
                json!({
                    "key": "radio_env",
                    "title": "Primary",
                    "type": "string",
                    "custom": true,
                    "options": [{"value": "prod", "label": "Production"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(id_form);
        let mut id_rt = Runtime::new(state, render_form, (420.0, 760.0), Env::new(false, 1.0));
        id_rt.frame(0.0);
        id_rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            let md = a
                .drafts
                .get_mut(&("form-r6-ident".into(), "multi_env".into()))
                .unwrap();
            md.custom_editor().text = "prod".into();
            md.custom.anchor = 0;
            md.custom.focus = 4;
            let rd = a
                .drafts
                .get_mut(&("form-r6-ident".into(), "radio_env".into()))
                .unwrap();
            rd.custom_editor().text = "prod".into();
            rd.custom.anchor = 1;
            rd.custom.focus = 3;
        });
        id_rt.frame(1.0 / 60.0);
        // Apply identical snapshot refresh.
        id_rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        id_rt.frame(2.0 / 60.0);
        {
            let a = id_rt.state.agent.as_ref().unwrap();
            let md = &a.drafts[&("form-r6-ident".into(), "multi_env".into())];
            assert!(!md.selected.contains("prod"));
            assert_eq!(md.custom.text, "prod");
            assert_eq!((md.custom.anchor, md.custom.focus), (0, 4));
            assert_eq!(
                agent_forms::validate(&a.forms[0].fields[0], md),
                Ok(Some(json!(["prod"])))
            );
            let rd = &a.drafts[&("form-r6-ident".into(), "radio_env".into())];
            assert_eq!(rd.choice, None);
            assert_eq!(rd.custom.text, "prod");
            assert_eq!((rd.custom.anchor, rd.custom.focus), (1, 3));
            // Typing a declared string option's value into custom resolves cleanly (matching Solid)
            // without disturbing the editor caret on identical snapshot refresh.
            assert_eq!(
                agent_forms::validate(&a.forms[0].fields[1], rd),
                Ok(Some(json!("prod")))
            );
            let ans = agent_forms::answer(&a.forms[0], &a.drafts)
                .expect("exact declared custom values must submit cleanly");
            assert_eq!(ans["multi_env"], json!(["prod"]));
            assert_eq!(ans["radio_env"], json!("prod"));
        }
        let id_tree = id_rt.accessibility_json();
        assert!(!has_state(
            find_input(&id_tree, "custom-multi_env"),
            "invalid"
        ));
        assert!(!has_state(
            find_input(&id_tree, "custom-radio_env"),
            "invalid"
        ));
        assert!(has_state(
            find_node(
                &id_tree,
                &agent_forms::string_option_key("radio_env", "prod")
            )
            .unwrap(),
            "checked"
        ));
        assert!(!has_state(
            find_node(&id_tree, "answer-question").unwrap(),
            "disabled"
        ));
        // Clearing "prod" from multi_env custom and selecting the declared radio resolves both conflicts.
        id_rt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-r6-ident".into(), "multi_env".into()))
                .unwrap()
                .custom_editor()
                .text
                .clear();
        });
        id_rt.frame(3.0 / 60.0);
        let radio_prod_key = agent_forms::string_option_key("radio_env", "prod");
        tap(&mut id_rt, &radio_prod_key);
        let id_resolved = id_rt.accessibility_json();
        assert!(has_state(
            find_node(&id_resolved, &radio_prod_key).unwrap(),
            "checked"
        ));
        assert!(!has_state(
            find_input(&id_resolved, "custom-multi_env"),
            "invalid"
        ));
        assert!(find_node(&id_resolved, "error:9:multi_env").is_none());
        assert!(!has_state(
            find_input(&id_resolved, "custom-radio_env"),
            "invalid"
        ));
        assert!(find_node(&id_resolved, "error:9:radio_env").is_none());
        assert!(!has_state(
            find_node(&id_resolved, "answer-question").unwrap(),
            "disabled"
        ));
        {
            let a = id_rt.state.agent.as_ref().unwrap();
            let ans = agent_forms::answer(&a.forms[0], &a.drafts).expect("resolved answers");
            assert_eq!(ans["multi_env"], json!([]));
            assert_eq!(ans["radio_env"], json!("prod"));
        }

        // 3. Removing options from a closed string whose default matched an option wire value
        // must NOT leak that wire value into the replacement textbox across repeated reseeds,
        // while a hidden required string keeps submitting its internal default.
        let prov_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r6-prov".into(),
            title: "Default provenance".into(),
            fields: vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "default": "internal_prod",
                    "options": [{"value": "internal_prod", "label": "Production"}]
                }),
                json!({
                    "key": "hidden_env",
                    "title": "Hidden Environment",
                    "type": "string",
                    "hidden": true,
                    "required": true,
                    "default": "secret_tier",
                    "options": [{"value": "secret_tier", "label": "Secret Tier"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(prov_form);
        let mut prt = Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
        prt.frame(0.0);
        prt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields = vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "default": "internal_prod"
                }),
                json!({
                    "key": "hidden_env",
                    "title": "Hidden Environment",
                    "type": "string",
                    "hidden": true,
                    "required": true,
                    "default": "secret_tier"
                }),
            ];
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        prt.frame(1.0 / 60.0);
        let ptree = prt.accessibility_json();
        assert_eq!(
            find_input(&ptree, "field-env")["value"]
                .as_str()
                .unwrap_or(""),
            "",
            "prior choice wire default must not appear in free-text input after options are removed"
        );
        assert!(
            !prt.elements().iter().any(|e| e
                .text
                .as_deref()
                .is_some_and(|t| t.contains("internal_prod") || t.contains("secret_tier"))),
            "prior choice wire defaults must not appear visibly"
        );
        assert!(
            !has_state(find_node(&ptree, "answer-question").unwrap(), "disabled"),
            "hidden required string must keep submitting its preserved default"
        );
        {
            let a = prt.state.agent.as_ref().unwrap();
            let ans = agent_forms::answer(&a.forms[0], &a.drafts).expect("hidden default submits");
            assert_eq!(ans["hidden_env"], json!("secret_tier"));
            assert!(ans.get("env").is_none());
        }
        // Repeated reseed (closed with another option -> free with original wire value) must
        // retain lifetime provenance and never leak internal_prod; unhiding hidden_env must
        // also never copy secret_tier into the newly visible textbox.
        prt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[0] = json!({
                "key": "env",
                "title": "Environment",
                "type": "string",
                "default": "other_opt",
                "options": [{"value": "other_opt", "label": "Other"}]
            });
            agent_forms::seed(&a.forms, &mut a.drafts);
            a.forms[0].fields = vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "default": "internal_prod"
                }),
                json!({
                    "key": "hidden_env",
                    "title": "Hidden Environment",
                    "type": "string",
                    "hidden": false,
                    "required": true,
                    "default": "secret_tier"
                }),
            ];
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        prt.frame(2.0 / 60.0);
        let ptree2 = prt.accessibility_json();
        assert_eq!(
            find_input(&ptree2, "field-env")["value"]
                .as_str()
                .unwrap_or(""),
            "",
            "repeated reseed must retain prior choice provenance for the lifetime of the field"
        );
        assert_eq!(
            find_input(&ptree2, "field-hidden_env")["value"]
                .as_str()
                .unwrap_or(""),
            "",
            "unhiding a field must never leak its prior choice wire value into the visible textbox"
        );

        // 4. Visible multiline multiselect default with maxItems:1 uses stable value-based keys,
        // participates in focused_control_key lookup, and preserves focus across promotion.
        let max1_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r6-max1".into(),
            title: "Single slot".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "maxItems": 1,
                "options": [{"value": "prod", "label": "Production"}],
                "default": ["team\nlocal"]
            })],
        };
        let (state, _rx) = state_with_form(max1_form);
        let mut m1 = Runtime::new(state, render_form, (420.0, 640.0), Env::new(false, 1.0));
        m1.frame(0.0);
        let custom_box_key = agent_forms::multi_option_key("tags", "team\nlocal");
        let prod_box_key = agent_forms::multi_option_key("tags", "prod");
        assert_eq!(
            crate::agent::focused_control_key(&m1.state, Some(&custom_box_key)),
            Some((
                custom_box_key.clone(),
                Some("pending-content-form-r6-max1".into())
            )),
            "focused_control_key must recognize preserved multiline custom checkboxes"
        );
        let m1_tree = m1.accessibility_json();
        let custom_box =
            find_node(&m1_tree, &custom_box_key).expect("visible structured default checkbox");
        assert_eq!(custom_box["role"], "check-box");
        assert_eq!(custom_box["name"], "team\nlocal");
        assert!(has_state(custom_box, "checked"));
        assert!(!has_state(
            find_node(&m1_tree, "answer-question").unwrap(),
            "disabled"
        ));
        // Checking Production while multiline default is still checked exceeds maxItems:1.
        tap(&mut m1, &prod_box_key);
        assert!(has_state(
            find_node(&m1.accessibility_json(), "answer-question").unwrap(),
            "disabled"
        ));
        // Unchecking the structured multiline default frees the slot and enables Answer with ["prod"].
        tap(&mut m1, &custom_box_key);
        let after_remove = m1.accessibility_json();
        assert!(has_state(
            find_node(&after_remove, &custom_box_key).unwrap(),
            "unchecked"
        ));
        assert!(!has_state(
            find_node(&after_remove, "answer-question").unwrap(),
            "disabled"
        ));
        let a = m1.state.agent.as_ref().unwrap();
        assert_eq!(
            agent_forms::answer(&a.forms[0], &a.drafts).unwrap()["tags"],
            json!(["prod"])
        );

        // Two preserved multiline defaults: promoting the focused first one to a declared option
        // keeps keyboard focus on that exact option rather than shifting to the second one.
        let promo_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r7-promo".into(),
            title: "Stable preserved focus".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": [],
                "default": ["first\nval", "second\nval"]
            })],
        };
        let (state, _rx) = state_with_form(promo_form);
        let mut pr = Runtime::new(state, render_form, (420.0, 640.0), Env::new(false, 1.0));
        pr.frame(0.0);
        let first_key = agent_forms::multi_option_key("tags", "first\nval");
        let second_key = agent_forms::multi_option_key("tags", "second\nval");
        pr.update(|_, tx| tx.focus(first_key.clone(), true));
        pr.frame(1.0 / 60.0);
        assert_eq!(focused_key(&mut pr).as_deref(), Some(first_key.as_str()));
        pr.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[0] = json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": [{"value": "first\nval", "label": "First promoted"}],
                "default": ["first\nval", "second\nval"]
            });
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        pr.frame(2.0 / 60.0);
        assert_eq!(
            focused_key(&mut pr).as_deref(),
            Some(first_key.as_str()),
            "promoting a preserved multiline default must keep focus on the same value"
        );
        press_key(&mut pr, Key::Text(" ".into()));
        let pr_tree = pr.accessibility_json();
        assert!(has_state(
            find_node(&pr_tree, &first_key).unwrap(),
            "unchecked"
        ));
        assert!(has_state(
            find_node(&pr_tree, &second_key).unwrap(),
            "checked"
        ));

        // 5. Impossible or malformed bounds (minItems:2, maxItems:1; fractional maxItems:0.5;
        // or required closed string exceeding 20,000 UTF-16 code units) are flagged unsupported,
        // fail value() directly, and surface the localized error.
        let oversized = "x".repeat(20_001);
        for impossible_field in [
            json!({
                "key": "bad_minmax",
                "title": "Contradictory",
                "type": "multiselect",
                "minItems": 2,
                "maxItems": 1,
                "options": [
                    {"value": "a", "label": "A"},
                    {"value": "b", "label": "B"}
                ]
            }),
            json!({
                "key": "fractional_max",
                "title": "Fractional maxItems",
                "type": "multiselect",
                "maxItems": 0.5,
                "options": [{"value": "a", "label": "A"}]
            }),
            json!({
                "key": "oversized_closed",
                "title": "Too long",
                "type": "string",
                "required": true,
                "options": [{"value": oversized, "label": "Giant"}]
            }),
        ] {
            let imp_form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-r6-impossible".into(),
                title: "Impossible".into(),
                fields: vec![impossible_field.clone()],
            };
            assert!(
                agent_forms::field_unanswerable(&impossible_field),
                "impossible constraints must be flagged unanswerable"
            );
            assert!(
                !agent_forms::supported(&imp_form),
                "form with unconditional impossible field must be unsupported"
            );
            let mut drafts = agent_forms::Drafts::new();
            agent_forms::seed(std::slice::from_ref(&imp_form), &mut drafts);
            let k = impossible_field["key"].as_str().unwrap().to_string();
            assert!(
                agent_forms::value(
                    &impossible_field,
                    &drafts[&("form-r6-impossible".into(), k)]
                )
                .is_err(),
                "value() must reject impossible or malformed bounds directly"
            );
            let (state, _rx) = state_with_form(imp_form);
            let mut irt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
            irt.frame(0.0);
            let itree = irt.accessibility_json();
            assert_eq!(
                find_node(&itree, "form-unsupported").unwrap()["name"],
                "Unsupported form"
            );
            assert!(has_state(
                find_node(&itree, "answer-question").unwrap(),
                "disabled"
            ));
        }

        super::hidden_provenance_and_limits::check_requiredness_and_hidden_defaults();
    });

    super::hidden_provenance_and_limits::check_localized_field_limits();
    super::round9_regressions::check_round9_regressions();
}
