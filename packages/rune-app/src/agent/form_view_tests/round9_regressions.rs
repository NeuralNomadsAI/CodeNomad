use super::{
    find_input, find_node, focused_key, has_state, press_key, render_form, state_with_form,
};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Key, Runtime};
use serde_json::json;

pub(super) fn check_round9_regressions() {
    // 8. Round-9 regressions: hidden option provenance into custom editor, active hidden invalid
    // form alert without leaking secrets, trailing-newline preservation on line promotion, and
    // Clear returning focus to the cleared field's first radio without selecting it.
    crate::strings::with_locale("en", || {
        // 8a. Hidden string option value must NOT leak into custom editor when revealed with new options.
        let hidden_opt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r9-hidden-opt".into(),
            title: "Hidden option provenance".into(),
            fields: vec![json!({
                "key": "hidden_opt",
                "title": "Target",
                "type": "string",
                "hidden": true,
                "default": "internal_prod",
                "options": [{"value": "internal_prod", "label": "Production"}]
            })],
        };
        let (state, _rx) = state_with_form(hidden_opt_form);
        let mut hopt = Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
        hopt.frame(0.0);
        hopt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[0] = json!({
                "key": "hidden_opt",
                "title": "Target",
                "type": "string",
                "custom": true,
                "default": "internal_prod",
                "options": [{"value": "other", "label": "Other"}]
            });
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        hopt.frame(1.0 / 60.0);
        let hopt_tree = hopt.accessibility_json();
        assert_eq!(
            find_input(&hopt_tree, "custom-hidden_opt")["value"]
                .as_str()
                .unwrap_or(""),
            "",
            "prior hidden option value must not appear in custom textarea on reveal"
        );
        assert!(
            !hopt.elements().iter().any(|e| e
                .text
                .as_deref()
                .is_some_and(|t| t.contains("internal_prod"))),
            "prior hidden option value must not appear visibly"
        );

        // 8b. Active hidden required field without default surfaces form-level alert without
        // exposing hidden keys or values.
        let hidden_invalid_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r9-hidden-invalid".into(),
            title: "Hidden blocker".into(),
            fields: vec![
                json!({
                    "key": "visible_note",
                    "title": "Note",
                    "type": "string",
                    "default": "ok"
                }),
                json!({
                    "key": "internal_secret_field",
                    "title": "Secret",
                    "type": "string",
                    "hidden": true,
                    "required": true
                }),
            ],
        };
        let (state, _rx) = state_with_form(hidden_invalid_form);
        let mut hinv = Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
        hinv.frame(0.0);
        let hinv_tree = hinv.accessibility_json();
        assert!(has_state(
            find_node(&hinv_tree, "answer-question").unwrap(),
            "disabled"
        ));
        let alert = find_node(&hinv_tree, "form-unsupported")
            .expect("active invalid hidden field must surface localized form-level alert");
        assert_eq!(alert["role"], "alert");
        assert_eq!(alert["name"], "Unsupported form");
        assert!(
            !hinv.elements().iter().any(|e| e
                .text
                .as_deref()
                .is_some_and(|t| t.contains("internal_secret_field"))),
            "hidden field key must never appear visibly"
        );

        // 8c. Promoting a multiselect line preserves trailing newline and caret on empty last line.
        let trailing_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r9-trailing".into(),
            title: "Trailing newline".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": []
            })],
        };
        let mut tdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&trailing_form), &mut tdrafts);
        {
            let d = tdrafts
                .get_mut(&("form-r9-trailing".into(), "tags".into()))
                .unwrap();
            d.custom_editor().text = "target\nkeep\n".into();
            d.custom.anchor = 12;
            d.custom.focus = 12;
        }
        let mut refreshed = trailing_form.clone();
        refreshed.fields[0] = json!({
            "key": "tags",
            "title": "Tags",
            "type": "multiselect",
            "custom": true,
            "options": [{"value": "target", "label": "Target"}]
        });
        agent_forms::seed(std::slice::from_ref(&refreshed), &mut tdrafts);
        {
            let d = tdrafts
                .get_mut(&("form-r9-trailing".into(), "tags".into()))
                .unwrap();
            assert!(d.selected.contains("target"));
            assert_eq!(d.custom.text, "keep\n");
            assert_eq!((d.custom.anchor, d.custom.focus), (5, 5));
            d.custom.text.insert_str(d.custom.focus, "new");
            assert_eq!(d.custom.text, "keep\nnew");
        }

        // 8d. Activating Clear on a mid-form optional choice returns focus to that field's first
        // radio without selecting it, so the next Tab continues forward instead of restarting.
        let clear_nav_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r9-clear-nav".into(),
            title: "Clear focus continuity".into(),
            fields: vec![
                json!({
                    "key": "first_bool",
                    "title": "First",
                    "type": "boolean",
                    "default": true
                }),
                json!({
                    "key": "mid_choice",
                    "title": "Middle choice",
                    "type": "string",
                    "default": "b",
                    "options": [
                        {"value": "a", "label": "Alpha"},
                        {"value": "b", "label": "Beta"}
                    ]
                }),
                json!({
                    "key": "last_tags",
                    "title": "Last tags",
                    "type": "multiselect",
                    "options": [{"value": "z", "label": "Zeta"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(clear_nav_form);
        let mut crt = Runtime::new(state, render_form, (420.0, 820.0), Env::new(false, 1.0));
        crt.frame(0.0);
        let mid_a = agent_forms::string_option_key("mid_choice", "a");
        let mid_clear = agent_forms::clear_option_key("mid_choice");
        let last_z = agent_forms::multi_option_key("last_tags", "z");
        let clear_nav_tree = crt.accessibility_json();
        assert!(
            find_node(&clear_nav_tree, &mid_clear).is_none(),
            "optional radio must not add an extra Clear tab stop"
        );
        crt.update(|_, tx| tx.focus(mid_a.clone(), true));
        crt.frame(1.0 / 60.0);
        assert_eq!(focused_key(&mut crt).as_deref(), Some(mid_a.as_str()));
        press_key(&mut crt, Key::Tab);
        assert_eq!(
            focused_key(&mut crt).as_deref(),
            Some(last_z.as_str()),
            "Tab from radio group must advance forward to the next field without revisiting earlier fields"
        );

        // 9a. Hidden multiselect wire provenance must never leak into either a visible free-text
        // editor or a visible custom multiselect editor on reveal.
        for reveal_field in [
            json!({
                "key": "secret_m",
                "title": "Secret",
                "type": "string",
                "default": "internal-id"
            }),
            json!({
                "key": "secret_m",
                "title": "Secret",
                "type": "multiselect",
                "custom": true,
                "options": [],
                "default": ["internal-id"]
            }),
        ] {
            let hm_form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-r10-multi-prov".into(),
                title: "Multiselect wire provenance".into(),
                fields: vec![json!({
                    "key": "secret_m",
                    "title": "Secret",
                    "type": "multiselect",
                    "hidden": true,
                    "options": [{"value": "internal-id", "label": "Internal"}],
                    "default": ["internal-id"]
                })],
            };
            let (state, _rx) = state_with_form(hm_form);
            let mut hrt = Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
            hrt.frame(0.0);
            hrt.update(|s, _| {
                let a = s.agent.as_mut().unwrap();
                a.forms[0].fields[0] = reveal_field.clone();
                agent_forms::seed(&a.forms, &mut a.drafts);
            });
            hrt.frame(1.0 / 60.0);
            let htree = hrt.accessibility_json();
            let input_key = if reveal_field["type"] == "string" {
                "field-secret_m"
            } else {
                "custom-secret_m"
            };
            assert_eq!(
                find_input(&htree, input_key)["value"]
                    .as_str()
                    .unwrap_or(""),
                "",
                "hidden multiselect wire value must not leak into {input_key}"
            );
            assert!(
                !hrt.elements()
                    .iter()
                    .any(|e| e.text.as_deref().is_some_and(|t| t.contains("internal-id"))),
                "hidden multiselect wire value must not appear visibly"
            );
        }

        // 9b. Untouched visible required free-text field becoming hidden with a valid default
        // adopts that hidden default and enables Answer cleanly.
        let vis_to_hidden = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r10-hide".into(),
            title: "Visibility transition".into(),
            fields: vec![json!({
                "key": "token",
                "title": "Token",
                "type": "string",
                "required": true
            })],
        };
        let (state, _rx) = state_with_form(vis_to_hidden);
        let mut vrt = Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
        vrt.frame(0.0);
        // Tab into untouched required editor without typing -> must stay clean and not mark dirty.
        press_key(&mut vrt, Key::Tab);
        let focused_tree = vrt.accessibility_json();
        assert!(
            !has_state(find_input(&focused_tree, "field-token"), "invalid"),
            "tabbing into untouched required textbox must not mark it invalid"
        );
        assert!(
            find_node(&focused_tree, "error:5:token").is_none(),
            "tabbing into untouched required textbox must not emit an assertive alert"
        );
        // Refresh the same untouched field as hidden with default "fixed" -> Answer enables with "fixed".
        vrt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms[0].fields[0] = json!({
                "key": "token",
                "title": "Token",
                "type": "string",
                "hidden": true,
                "required": true,
                "default": "fixed"
            });
            agent_forms::seed(&a.forms, &mut a.drafts);
        });
        vrt.frame(2.0 / 60.0);
        let hidden_tree = vrt.accessibility_json();
        assert!(find_node(&hidden_tree, "form-unsupported").is_none());
        assert!(!has_state(
            find_node(&hidden_tree, "answer-question").unwrap(),
            "disabled"
        ));
        {
            let a = vrt.state.agent.as_ref().unwrap();
            assert_eq!(
                agent_forms::answer(&a.forms[0], &a.drafts).unwrap()["token"],
                json!("fixed")
            );
        }

        // 9c. Invalid hidden non-custom multiselect default (["allowed", "unknown"]) is rejected
        // instead of silently stripped, disabling Answer and surfacing the hidden-field alert.
        let invalid_hidden_multi = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r10-bad-hidden-multi".into(),
            title: "Invalid hidden default".into(),
            fields: vec![json!({
                "key": "hidden_tags",
                "title": "Tags",
                "type": "multiselect",
                "hidden": true,
                "required": true,
                "options": [{"value": "allowed", "label": "Allowed"}],
                "default": ["allowed", "unknown"]
            })],
        };
        let (state, _rx) = state_with_form(invalid_hidden_multi);
        let mut bmrt = Runtime::new(state, render_form, (420.0, 480.0), Env::new(false, 1.0));
        bmrt.frame(0.0);
        {
            let a = bmrt.state.agent.as_ref().unwrap();
            assert!(
                agent_forms::answer(&a.forms[0], &a.drafts).is_err(),
                "disallowed entry in hidden multiselect default must be rejected"
            );
        }
        let bm_tree = bmrt.accessibility_json();
        assert!(has_state(
            find_node(&bm_tree, "answer-question").unwrap(),
            "disabled"
        ));
        assert_eq!(
            find_node(&bm_tree, "form-unsupported").unwrap()["name"],
            "Unsupported form"
        );

        // 9d. Refresh adding a custom multiselect entry to `options` while disabling `custom`
        // promotes the newly declared option first instead of discarding it.
        let promo_disable_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r10-promo-disable".into(),
            title: "Promote on custom=false".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": []
            })],
        };
        let mut pdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&promo_disable_form), &mut pdrafts);
        pdrafts
            .get_mut(&("form-r10-promo-disable".into(), "tags".into()))
            .unwrap()
            .custom_editor()
            .text = "target\nleftover".into();
        let mut promo_closed = promo_disable_form.clone();
        promo_closed.fields[0] = json!({
            "key": "tags",
            "title": "Tags",
            "type": "multiselect",
            "custom": false,
            "options": [{"value": "target", "label": "Target"}]
        });
        agent_forms::seed(std::slice::from_ref(&promo_closed), &mut pdrafts);
        assert_eq!(
            agent_forms::answer(&promo_closed, &pdrafts).unwrap()["tags"],
            json!(["target"])
        );

        // 9e. Browser web-mirror / aria-activedescendant focus proxy for two required Yes/No
        // fields exposes each field's distinct question title and requiredness on the focused
        // radio itself without setting invalid aria-required on individual radios.
        let two_bools_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r10-web-radios".into(),
            title: "Confirmations".into(),
            fields: vec![
                json!({
                    "key": "proceed",
                    "title": "Proceed now?",
                    "type": "boolean",
                    "required": true
                }),
                json!({
                    "key": "notify",
                    "title": "Notify team?",
                    "type": "boolean",
                    "required": true
                }),
            ],
        };
        let (state, _rx) = state_with_form(two_bools_form);
        let mut wrt = Runtime::new(state, render_form, (420.0, 640.0), Env::new(false, 1.0));
        wrt.frame(0.0);
        let web_items: Vec<serde_json::Value> = serde_json::from_str(&wrt.a11y_json()).unwrap();
        let radios: Vec<&serde_json::Value> = web_items
            .iter()
            .filter(|item| item["o"] == "radio")
            .collect();
        assert_eq!(radios.len(), 4);
        assert!(
            radios.iter().all(|r| r.get("rq").is_none()),
            "individual radios in web mirror must not set aria-required: {radios:?}"
        );
        let group_of =
            |r: &serde_json::Value| r["a"].as_u64().and_then(|idx| web_items.get(idx as usize));
        assert!(
            radios.iter().any(|r| {
                r["t"] == "Yes"
                    && r["d"]
                        .as_str()
                        .is_some_and(|d| d.contains("Question Required"))
                    && group_of(r).is_some_and(|g| {
                        g["o"] == "radiogroup" && g["t"] == "Proceed now?" && g["rq"] == json!(true)
                    })
            }),
            "first Yes radio web mirror must link to its radiogroup title and expose requiredness: {web_items:?}"
        );
        assert!(
            radios.iter().any(|r| {
                r["t"] == "Yes"
                    && r["d"]
                        .as_str()
                        .is_some_and(|d| d.contains("Question Required"))
                    && group_of(r).is_some_and(|g| {
                        g["o"] == "radiogroup" && g["t"] == "Notify team?" && g["rq"] == json!(true)
                    })
            }),
            "second Yes radio web mirror must link to its radiogroup title and expose requiredness: {web_items:?}"
        );
    });
}
