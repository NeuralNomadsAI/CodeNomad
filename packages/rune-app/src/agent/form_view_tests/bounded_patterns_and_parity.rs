use super::{collect_values, find_node, has_state, render_form, state_with_form, tap};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn bounded_patterns_opencode_parity_inactive_constraints_hidden_roundtrip_opaque_paths_and_custom_labels()
 {
    crate::strings::with_locale("en", || {
        // 1. Nested empty-repeat pattern completes cleanly in bounded time without freezing.
        let dos_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r12-dos".into(),
            title: "Bounded pattern".into(),
            fields: vec![json!({
                "key": "re",
                "title": "Pattern",
                "type": "string",
                "pattern": "(?:(?:(?:(?:a{0}){256}){256}){256}){256}"
            })],
        };
        assert!(
            agent_forms::supported(&dos_form),
            "valid nested empty-repeat pattern must complete in bounded time without freezing"
        );

        // 2. OpenCode string constraint parity: unanchored pattern (`abc` matches `xabcx`),
        // email (`a@b` rejected, `dev@example.com` accepted), and date-time
        // (`2026-11-26T25:00` rejected, `2026-11-26T14:30` and `2026-11-26T14:30:00+02:00` accepted).
        let parity_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r12-parity".into(),
            title: "Parity".into(),
            fields: vec![
                json!({"key": "sub", "title": "Sub", "type": "string", "required": true, "pattern": "abc"}),
                json!({"key": "mail", "title": "Mail", "type": "string", "format": "email"}),
                json!({"key": "dt", "title": "When", "type": "string", "format": "date-time"}),
            ],
        };
        let mut drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&parity_form), &mut drafts);
        drafts
            .get_mut(&("form-r12-parity".into(), "sub".into()))
            .unwrap()
            .editor()
            .text = "xabcx".into();
        drafts
            .get_mut(&("form-r12-parity".into(), "mail".into()))
            .unwrap()
            .editor()
            .text = "a@b".into();
        assert!(
            agent_forms::answer(&parity_form, &drafts).is_err(),
            "single-label email a@b must be rejected"
        );
        drafts
            .get_mut(&("form-r12-parity".into(), "mail".into()))
            .unwrap()
            .editor()
            .text = "dev@example.com".into();
        drafts
            .get_mut(&("form-r12-parity".into(), "dt".into()))
            .unwrap()
            .editor()
            .text = "2026-11-26T25:00".into();
        assert!(
            agent_forms::answer(&parity_form, &drafts).is_err(),
            "out-of-range hour in date-time must be rejected"
        );
        drafts
            .get_mut(&("form-r12-parity".into(), "dt".into()))
            .unwrap()
            .editor()
            .text = "2026-11-26T14:30:00+02:00".into();
        let parity_ans = agent_forms::answer(&parity_form, &drafts)
            .expect("unanchored pattern xabcx, valid email, and RFC 3339 date-time must pass");
        assert_eq!(parity_ans["sub"], json!("xabcx"));
        assert_eq!(parity_ans["mail"], json!("dev@example.com"));
        assert_eq!(parity_ans["dt"], json!("2026-11-26T14:30:00+02:00"));

        // 3. Inactive conditional field with invalid pattern `[` does not disable the form while
        // its condition is false, and fails closed once activated.
        let cond_bad_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r12-cond-bad".into(),
            title: "Conditional invalid".into(),
            fields: vec![
                json!({"key": "enable", "title": "Enable", "type": "boolean", "default": false}),
                json!({
                    "key": "extra",
                    "title": "Extra",
                    "type": "string",
                    "required": true,
                    "pattern": "[",
                    "when": [{"key": "enable", "op": "eq", "value": true}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(cond_bad_form);
        let mut cbrt = Runtime::new(state, render_form, (420.0, 560.0), Env::new(false, 1.0));
        cbrt.frame(0.0);
        let cb_tree = cbrt.accessibility_json();
        assert!(
            find_node(&cb_tree, "form-unsupported").is_none(),
            "inactive conditional field with bad pattern must not show unsupported banner"
        );
        assert!(
            !has_state(find_node(&cb_tree, "answer-question").unwrap(), "disabled"),
            "Answer must stay enabled while invalid conditional field is inactive"
        );
        assert_eq!(
            agent_forms::answer(
                &cbrt.state.agent.as_ref().unwrap().forms[0],
                &cbrt.state.agent.as_ref().unwrap().drafts
            )
            .unwrap(),
            json!({"enable": false})
        );
        tap(&mut cbrt, "bool-enable-true");
        let cb_active = cbrt.accessibility_json();
        assert_eq!(
            find_node(&cb_active, "form-unsupported").unwrap()["name"],
            "Unsupported form"
        );
        assert!(has_state(
            find_node(&cb_active, "answer-question").unwrap(),
            "disabled"
        ));
        assert!(
            agent_forms::answer(
                &cbrt.state.agent.as_ref().unwrap().forms[0],
                &cbrt.state.agent.as_ref().unwrap().drafts
            )
            .is_err()
        );

        // 4. Hidden optional empty string default `""` round-trips and activates dependent `when`,
        // and hidden multiselect `["b", "a", "b"]` preserves exact order and multiplicity for
        // `minItems: 3`.
        let hidden_rt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r12-hidden-rt".into(),
            title: "Hidden roundtrip".into(),
            fields: vec![
                json!({"key": "empty_h", "type": "string", "hidden": true, "default": ""}),
                json!({
                    "key": "dep",
                    "title": "Dependent",
                    "type": "string",
                    "default": "activated",
                    "when": [{"key": "empty_h", "op": "eq", "value": ""}]
                }),
                json!({
                    "key": "ordered_h",
                    "type": "multiselect",
                    "hidden": true,
                    "minItems": 3,
                    "options": [
                        {"value": "a", "label": "A"},
                        {"value": "b", "label": "B"}
                    ],
                    "default": ["b", "a", "b"]
                }),
            ],
        };
        let (state, _rx) = state_with_form(hidden_rt_form);
        let mut hrt = Runtime::new(state, render_form, (420.0, 560.0), Env::new(false, 1.0));
        hrt.frame(0.0);
        let htree = hrt.accessibility_json();
        assert!(
            find_node(&htree, "field-dep").is_some(),
            "hidden empty default must activate dependent when.eq '' field"
        );
        assert!(
            !has_state(find_node(&htree, "answer-question").unwrap(), "disabled"),
            "hidden multiselect ['b','a','b'] must satisfy minItems=3"
        );
        let hans = agent_forms::answer(
            &hrt.state.agent.as_ref().unwrap().forms[0],
            &hrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("hidden empty string and ordered duplicate multiselect must submit cleanly");
        assert_eq!(hans["empty_h"], json!(""));
        assert_eq!(hans["dep"], json!("activated"));
        assert_eq!(hans["ordered_h"], json!(["b", "a", "b"]));

        // 5. Wire option values never appear in `_a11yPath` / web mirror JSON, and a 65th declared
        // option value used as default on a `custom: true` field never hydrates into the custom box.
        let mut sixty_five: Vec<serde_json::Value> = (0..64)
            .map(|i| json!({"value": format!("opt_{i}"), "label": format!("Option {i}")}))
            .collect();
        sixty_five.push(json!({"value": "internal_prod", "label": "Internal Prod 65"}));
        let opaque_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r12-opaque".into(),
            title: "Opaque paths".into(),
            fields: vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "options": [{"value": "internal_secret_val", "label": "Production"}]
                }),
                json!({
                    "key": "overflow",
                    "title": "Overflow",
                    "type": "string",
                    "custom": true,
                    "default": "internal_prod",
                    "options": sixty_five
                }),
            ],
        };
        let (state, _rx) = state_with_form(opaque_form);
        let mut ort = Runtime::new(state, render_form, (420.0, 760.0), Env::new(false, 1.0));
        ort.frame(0.0);
        let web_raw = ort.a11y_json();
        assert!(
            !web_raw.contains("internal_secret_val") && !web_raw.contains("internal_prod"),
            "wire option values must never enter browser mirror paths or values: {web_raw}"
        );
        let otree = ort.accessibility_json();
        let mut ovals = Vec::new();
        collect_values(&otree, &mut ovals);
        assert!(
            !ovals.iter().any(|v| v.contains("internal_prod"))
                && !ort.elements().iter().any(|e| e
                    .text
                    .as_deref()
                    .is_some_and(|t| t.contains("internal_prod"))),
            "65th declared option default must never appear in custom textbox: {ovals:?}"
        );

        // 6 & 7. Custom editors under choices render visible localized labels (including the
        // discoverable comma separator for multiselect), accept comma-separated custom entries,
        // and preserve comma-containing defaults verbatim.
        let custom_label_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r12-custom-labels".into(),
            title: "Custom labels".into(),
            fields: vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "custom": true,
                    "options": [{"value": "prod", "label": "Production"}]
                }),
                json!({
                    "key": "tags",
                    "title": "Tags",
                    "type": "multiselect",
                    "custom": true,
                    "options": [{"value": "api", "label": "API"}],
                    "default": ["with, comma"]
                }),
            ],
        };
        for (locale, expected_other, expected_multi_hint) in [
            ("en", "Other values", "Other values, separated by commas"),
            (
                "fr",
                "Autres valeurs",
                "Autres valeurs, séparées par des virgules",
            ),
        ] {
            crate::strings::with_locale(locale, || {
                let (state, _rx) = state_with_form(custom_label_form.clone());
                let mut lrt =
                    Runtime::new(state, render_form, (420.0, 820.0), Env::new(false, 1.0));
                lrt.frame(0.0);
                let texts: Vec<String> =
                    lrt.elements().into_iter().filter_map(|e| e.text).collect();
                assert!(
                    !texts.iter().any(|t| t == expected_other),
                    "{locale}: string custom editor must not render a separate '{expected_other}' label above the field: {texts:?}"
                );
                assert!(
                    !texts.iter().any(|t| t == expected_multi_hint),
                    "{locale}: multiselect custom editor must use placeholder inside the field instead of a separate label above: {texts:?}"
                );
                lrt.update(|s, _| {
                    s.agent
                        .as_mut()
                        .unwrap()
                        .drafts
                        .get_mut(&("form-r12-custom-labels".into(), "tags".into()))
                        .unwrap()
                        .custom_editor()
                        .text = "alpha, beta".into();
                });
                let ans = agent_forms::answer(
                    &lrt.state.agent.as_ref().unwrap().forms[0],
                    &lrt.state.agent.as_ref().unwrap().drafts,
                )
                .expect("comma-separated custom multiselect entries must submit");
                assert_eq!(ans["tags"], json!(["with, comma", "alpha", "beta"]));
            });
        }

        // Round-13 regressions:
        // (a) ECMAScript UTF-16 pattern semantics: `^.$` rejects `🦀` (2 UTF-16 units) while `^..$`
        //     and `^🦀$` accept it.
        // (b) Internationalized email (`élodie@example.com`) accepted, invalid IPv6 URI
        //     (`https://[bad]`) rejected, valid IPv6 URI (`https://[::1]:8080/x`) accepted.
        // (c) Large character class under bounded repeat hits byte/AST/class budgets immediately.
        // (d) Required hidden custom multiselect with `default: [""]` submits `[""]` cleanly.
        // (e) Literal commas in custom multiselect with `maxItems: 1` via quoting (`"Doe, Jane"`)
        //     or backslash escaping (`Doe\, Jane`) submit as a single item and promote cleanly.
        let r13_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r13".into(),
            title: "Round 13 parity".into(),
            fields: vec![
                json!({"key": "one_unit", "title": "One unit", "type": "string", "required": true, "pattern": "^.$"}),
                json!({"key": "two_units", "title": "Two units", "type": "string", "required": true, "pattern": "^..$"}),
                json!({"key": "mail", "title": "Mail", "type": "string", "required": true, "format": "email"}),
                json!({"key": "url", "title": "URL", "type": "string", "required": true, "format": "uri"}),
                json!({
                    "key": "hidden_empty_custom",
                    "type": "multiselect",
                    "hidden": true,
                    "required": true,
                    "custom": true,
                    "options": [],
                    "default": [""]
                }),
                json!({
                    "key": "single_custom",
                    "title": "Name",
                    "type": "multiselect",
                    "custom": true,
                    "maxItems": 1,
                    "options": []
                }),
            ],
        };
        let mut r13_drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&r13_form), &mut r13_drafts);
        // `^.$` must reject 🦀 (surrogate pair = 2 UTF-16 code units).
        r13_drafts
            .get_mut(&("form-r13".into(), "one_unit".into()))
            .unwrap()
            .editor()
            .text = "🦀".into();
        r13_drafts
            .get_mut(&("form-r13".into(), "two_units".into()))
            .unwrap()
            .editor()
            .text = "🦀".into();
        r13_drafts
            .get_mut(&("form-r13".into(), "mail".into()))
            .unwrap()
            .editor()
            .text = "élodie@example.com".into();
        r13_drafts
            .get_mut(&("form-r13".into(), "url".into()))
            .unwrap()
            .editor()
            .text = "https://[bad]".into();
        r13_drafts
            .get_mut(&("form-r13".into(), "single_custom".into()))
            .unwrap()
            .custom_editor()
            .text = "\"prod\"".into();
        assert!(
            agent_forms::validate(
                &r13_form.fields[0],
                &r13_drafts[&("form-r13".into(), "one_unit".into())]
            )
            .is_err(),
            "^.$ must reject 🦀 under ECMAScript UTF-16 semantics"
        );
        assert!(
            agent_forms::validate(
                &r13_form.fields[1],
                &r13_drafts[&("form-r13".into(), "two_units".into())]
            )
            .is_ok(),
            "^..$ must accept 🦀 under ECMAScript UTF-16 semantics"
        );
        assert!(
            agent_forms::validate(
                &r13_form.fields[2],
                &r13_drafts[&("form-r13".into(), "mail".into())]
            )
            .is_ok(),
            "internationalized email élodie@example.com must be accepted"
        );
        assert!(
            agent_forms::validate(
                &r13_form.fields[3],
                &r13_drafts[&("form-r13".into(), "url".into())]
            )
            .is_err(),
            "invalid IPv6 URI https://[bad] must be rejected"
        );
        r13_drafts
            .get_mut(&("form-r13".into(), "one_unit".into()))
            .unwrap()
            .editor()
            .text = "a".into();
        r13_drafts
            .get_mut(&("form-r13".into(), "url".into()))
            .unwrap()
            .editor()
            .text = "https://[::1]:8080/ok".into();
        let r13_ans = agent_forms::answer(&r13_form, &r13_drafts)
            .expect("literal quotes, hidden [''], UTF-16 parity, unicode email, and valid IPv6 URL must submit");
        assert_eq!(r13_ans["hidden_empty_custom"], json!([""]));
        assert_eq!(r13_ans["single_custom"], json!(["\"prod\""]));
        // Ordinary unquoted backslashes (e.g. Windows UNC paths) remain literal.
        r13_drafts
            .get_mut(&("form-r13".into(), "single_custom".into()))
            .unwrap()
            .custom_editor()
            .text = r"\\serveur\partage".into();
        let r13_unc = agent_forms::answer(&r13_form, &r13_drafts)
            .expect("UNC path with leading double backslash must submit verbatim");
        assert_eq!(r13_unc["single_custom"], json!([r"\\serveur\partage"]));
        // Oversized character class under bounded repeat defers cleanly in bounded time.
        let huge_class = format!("[{}]{{256}}", "a".repeat(2500));
        let huge_class_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r13-class-dos".into(),
            title: "Huge class".into(),
            fields: vec![json!({
                "key": "re",
                "title": "Regex",
                "type": "string",
                "pattern": huge_class
            })],
        };
        assert!(agent_forms::supported(&huge_class_form));
        let dense_class = format!("[{}]{{256}}", "a".repeat(1200));
        let dense_class_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r13-class-ast".into(),
            title: "Dense class".into(),
            fields: vec![json!({
                "key": "re",
                "title": "Regex",
                "type": "string",
                "pattern": dense_class
            })],
        };
        assert!(agent_forms::supported(&dense_class_form));

        // Round 14 regressions:
        // 1. Valid ECMAScript lookahead defers to OpenCode instead of disabling Answer, while
        // genuinely malformed lookahead syntax still fails closed.
        let lookahead_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r14-lookahead".into(),
            title: "Lookahead".into(),
            fields: vec![json!({
                "key": "tok",
                "title": "Token",
                "type": "string",
                "required": true,
                "pattern": "^[A-Z]+(?=:)",
                "default": "ABC:"
            })],
        };
        let (state, _rx) = state_with_form(lookahead_form);
        let mut lrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        lrt.frame(0.0);
        let ltree = lrt.accessibility_json();
        assert!(
            !has_state(find_node(&ltree, "answer-question").unwrap(), "disabled"),
            "lookahead pattern with matching default must keep Answer enabled"
        );
        let lans = agent_forms::answer(
            &lrt.state.agent.as_ref().unwrap().forms[0],
            &lrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("lookahead pattern must defer cleanly instead of blocking locally");
        assert_eq!(lans["tok"], json!("ABC:"));

        let bad_lookahead_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r14-bad-lookahead".into(),
            title: "Bad lookahead".into(),
            fields: vec![json!({
                "key": "tok",
                "title": "Token",
                "type": "string",
                "required": true,
                "pattern": "(?=unclosed"
            })],
        };
        assert!(
            !agent_forms::supported(&bad_lookahead_form),
            "unclosed lookahead is a genuine regex syntax error and must fail closed"
        );

        // 2. OpenCode format parity: `date-time` without seconds/zone (`2026-11-26T14:30`,
        // including on an active hidden field), single-char TLD email (`a@b.c`), and URI with
        // path space (`https://example.com/a b`) all pass, while invalid host/date-time fail.
        let fmt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r14-formats".into(),
            title: "Formats".into(),
            fields: vec![
                json!({
                    "key": "hidden_dt",
                    "type": "string",
                    "format": "date-time",
                    "hidden": true,
                    "required": true,
                    "default": "2026-11-26T14:30"
                }),
                json!({
                    "key": "mail",
                    "title": "Email",
                    "type": "string",
                    "format": "email",
                    "required": true,
                    "default": "a@b.c"
                }),
                json!({
                    "key": "url",
                    "title": "URL",
                    "type": "string",
                    "format": "uri",
                    "required": true,
                    "default": "https://example.com/a b"
                }),
            ],
        };
        let (state, _rx) = state_with_form(fmt_form);
        let mut frt = Runtime::new(state, render_form, (420.0, 560.0), Env::new(false, 1.0));
        frt.frame(0.0);
        let ftree = frt.accessibility_json();
        assert!(
            !has_state(find_node(&ftree, "answer-question").unwrap(), "disabled"),
            "hidden date-time 2026-11-26T14:30, email a@b.c, and URI with path space must enable Answer"
        );
        let fans = agent_forms::answer(
            &frt.state.agent.as_ref().unwrap().forms[0],
            &frt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("OpenCode-compatible date-time, email, and uri defaults must submit");
        assert_eq!(fans["hidden_dt"], json!("2026-11-26T14:30"));
        assert_eq!(fans["mail"], json!("a@b.c"));
        assert_eq!(fans["url"], json!("https://example.com/a b"));
        frt.state
            .agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("form-r14-formats".into(), "url".into()))
            .unwrap()
            .editor()
            .text = "https://bad host".into();
        assert!(
            agent_forms::answer(
                &frt.state.agent.as_ref().unwrap().forms[0],
                &frt.state.agent.as_ref().unwrap().drafts
            )
            .is_err(),
            "URI with space in host must still be rejected"
        );

        // 3. Optional hidden multiselect with absent default omits key and does not trigger
        // `when.neq`, whereas explicit `default: []` submits `[]` and triggers `when.neq`.
        let absent_hidden_ms = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r14-hidden-absent".into(),
            title: "Hidden absent".into(),
            fields: vec![
                json!({
                    "key": "tags",
                    "type": "multiselect",
                    "hidden": true,
                    "options": [{"value": "prod", "label": "Prod"}]
                }),
                json!({
                    "key": "reason",
                    "title": "Reason",
                    "type": "string",
                    "required": true,
                    "when": [{"key": "tags", "op": "neq", "value": "prod"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(absent_hidden_ms);
        let mut art = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        art.frame(0.0);
        let atree = art.accessibility_json();
        assert!(
            find_node(&atree, "field-reason").is_none(),
            "absent hidden multiselect default must not activate when.neq dependent field"
        );
        assert!(
            !has_state(find_node(&atree, "answer-question").unwrap(), "disabled"),
            "Answer must stay enabled when absent hidden multiselect leaves when.neq inactive"
        );
        let aans = agent_forms::answer(
            &art.state.agent.as_ref().unwrap().forms[0],
            &art.state.agent.as_ref().unwrap().drafts,
        )
        .expect("absent optional hidden multiselect must submit without tags key");
        assert_eq!(aans, json!({}));

        let explicit_empty_ms = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r14-hidden-empty".into(),
            title: "Hidden empty".into(),
            fields: vec![
                json!({
                    "key": "tags",
                    "type": "multiselect",
                    "hidden": true,
                    "default": [],
                    "options": [{"value": "prod", "label": "Prod"}]
                }),
                json!({
                    "key": "reason",
                    "title": "Reason",
                    "type": "string",
                    "required": true,
                    "default": "non-prod",
                    "when": [{"key": "tags", "op": "neq", "value": "prod"}]
                }),
            ],
        };
        let mut edrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&explicit_empty_ms), &mut edrafts);
        let eans = agent_forms::answer(&explicit_empty_ms, &edrafts).expect(
            "explicit empty hidden multiselect default [] must activate when.neq and submit",
        );
        assert_eq!(eans, json!({"tags": [], "reason": "non-prod"}));

        // 4. Custom multiselect entries preserve literal double quotes verbatim (e.g. `"prod"`
        // and `Acme "West"`), matching Solid's comma-separated split.
        let quote_ms_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r14-quotes".into(),
            title: "Literal quotes".into(),
            fields: vec![json!({
                "key": "orgs",
                "title": "Orgs",
                "type": "multiselect",
                "custom": true,
                "options": []
            })],
        };
        let mut qdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&quote_ms_form), &mut qdrafts);
        qdrafts
            .get_mut(&("form-r14-quotes".into(), "orgs".into()))
            .unwrap()
            .custom_editor()
            .text = "Acme \"West\", \"prod\"".into();
        let qans = agent_forms::answer(&quote_ms_form, &qdrafts)
            .expect("literal quotes in custom multiselect must submit verbatim");
        assert_eq!(qans["orgs"], json!(["Acme \"West\"", "\"prod\""]));
    });
}
