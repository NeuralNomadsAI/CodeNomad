use super::{find_input, find_node, form_work, has_state, render_form, state_with_form};
use crate::agent::string_constraints::{MAX_MATCH_STEPS, MAX_SINGLE_MATCH_STEPS};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn form_budget_oversized_defaults_opencode_formats_untouched_arrays_and_disjoint_keys() {
    crate::strings::with_locale("en", || {
        // Round 15 regressions:
        // 1. Worst-case long regex (`a{256}a{256}a{256}a{256}b`) on a 20,000-char default finishes
        // immediately within the match step budget without stalling the UI.
        let long_a = "a".repeat(20_000);
        let match_dos_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r15-match-dos".into(),
            title: "Bounded match".into(),
            fields: vec![json!({
                "key": "big",
                "title": "Big",
                "type": "string",
                "required": true,
                "pattern": "a{256}a{256}a{256}a{256}b",
                "default": long_a
            })],
        };
        form_work::BUILDS.take();
        form_work::REGEX_STEPS.take();
        let (state, _rx) = state_with_form(match_dos_form);
        let mut mrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        mrt.frame(0.0);
        let mtree = mrt.accessibility_json();
        // Each build evaluates the form twice (fields, actions), with one match per evaluation.
        let (builds, steps) = (form_work::BUILDS.take(), form_work::REGEX_STEPS.take());
        assert!(
            steps > 0 && steps <= builds * 2 * MAX_SINGLE_MATCH_STEPS,
            "bounded regex matcher must not stall on 20,000-char input: {steps} steps, {builds} builds"
        );
        assert!(
            !has_state(find_node(&mtree, "answer-question").unwrap(), "disabled"),
            "match-budget deferral must keep Answer enabled instead of blocking"
        );

        // 2. Quantified assertion group `(^)?ok` is valid ECMAScript and enables Answer for `ok`,
        // while bare `^?ok` stays a syntax error.
        let group_assert_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r15-group-assert".into(),
            title: "Group assertion".into(),
            fields: vec![json!({
                "key": "val",
                "title": "Val",
                "type": "string",
                "required": true,
                "pattern": "(^)?ok",
                "default": "ok"
            })],
        };
        let mut gadrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&group_assert_form), &mut gadrafts);
        assert_eq!(
            agent_forms::answer(&group_assert_form, &gadrafts).expect("(^)?ok must accept 'ok'")["val"],
            json!("ok")
        );
        let bare_assert_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r15-bare-assert".into(),
            title: "Bare assertion".into(),
            fields: vec![json!({
                "key": "val",
                "title": "Val",
                "type": "string",
                "required": true,
                "pattern": "^?ok"
            })],
        };
        assert!(!agent_forms::supported(&bare_assert_form));

        // 3. OpenCode 2.4.1 hidden format parity: `team..ops@example.com`, `" https://example.com "`,
        // and `2026-11-26T24:00:00Z` on required hidden fields all enable Answer and submit.
        let hidden_fmt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r15-hidden-formats".into(),
            title: "Hidden formats".into(),
            fields: vec![
                json!({
                    "key": "mail",
                    "type": "string",
                    "format": "email",
                    "hidden": true,
                    "required": true,
                    "default": "team..ops@example.com"
                }),
                json!({
                    "key": "uri",
                    "type": "string",
                    "format": "uri",
                    "hidden": true,
                    "required": true,
                    "default": " https://example.com "
                }),
                json!({
                    "key": "dt",
                    "type": "string",
                    "format": "date-time",
                    "hidden": true,
                    "required": true,
                    "default": "2026-11-26T24:00:00Z"
                }),
            ],
        };
        let (state, _rx) = state_with_form(hidden_fmt_form);
        let mut hfrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        hfrt.frame(0.0);
        let hftree = hfrt.accessibility_json();
        assert!(
            !has_state(find_node(&hftree, "answer-question").unwrap(), "disabled"),
            "OpenCode-accepted hidden email/uri/date-time defaults must enable Answer"
        );
        let hfans = agent_forms::answer(
            &hfrt.state.agent.as_ref().unwrap().forms[0],
            &hfrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("OpenCode-accepted hidden format defaults must submit");
        assert_eq!(hfans["mail"], json!("team..ops@example.com"));
        assert_eq!(hfans["uri"], json!(" https://example.com "));
        assert_eq!(hfans["dt"], json!("2026-11-26T24:00:00Z"));

        // 4. Visible multiselect untouched parity: required custom `default: [""]` renders as a
        // checkable preserved item and submits `[""]`; optional untouched multiselect with no
        // default omits the key and does not trigger `when.neq`.
        let vis_ms_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r15-vis-ms".into(),
            title: "Visible multiselect".into(),
            fields: vec![
                json!({
                    "key": "empty_item",
                    "title": "Empty custom",
                    "type": "multiselect",
                    "required": true,
                    "custom": true,
                    "options": [],
                    "default": [""]
                }),
                json!({
                    "key": "tags",
                    "title": "Tags",
                    "type": "multiselect",
                    "options": [{"value": "prod", "label": "Prod"}]
                }),
                json!({
                    "key": "dep",
                    "title": "Dependent",
                    "type": "string",
                    "required": true,
                    "when": [{"key": "tags", "op": "neq", "value": "prod"}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(vis_ms_form);
        let mut vmrt = Runtime::new(state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        vmrt.frame(0.0);
        let vmtree = vmrt.accessibility_json();
        let empty_item_key = agent_forms::multi_option_key("empty_item", "");
        assert!(has_state(
            find_node(&vmtree, &empty_item_key).expect("empty custom default checkbox must render"),
            "checked"
        ));
        assert!(
            find_node(&vmtree, "field-dep").is_none(),
            "untouched optional multiselect with no default must not activate when.neq"
        );
        assert!(
            !has_state(find_node(&vmtree, "answer-question").unwrap(), "disabled"),
            "Answer must stay enabled with untouched default [''] and absent optional multiselect"
        );
        let vmans = agent_forms::answer(
            &vmrt.state.agent.as_ref().unwrap().forms[0],
            &vmrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("visible multiselect default [''] and omitted optional multiselect must submit");
        assert_eq!(vmans, json!({"empty_item": [""]}));

        // 5. Quoted custom multiselect entry after Unicode NBSP (`\u{00A0}`) stays one item under
        // `maxItems: 2`.
        let nbsp_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r15-nbsp".into(),
            title: "Unicode whitespace".into(),
            fields: vec![json!({
                "key": "names",
                "title": "Names",
                "type": "multiselect",
                "custom": true,
                "maxItems": 2,
                "options": []
            })],
        };
        let mut ndrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&nbsp_form), &mut ndrafts);
        ndrafts
            .get_mut(&("form-r15-nbsp".into(), "names".into()))
            .unwrap()
            .custom_editor()
            .text = "red,\u{00A0}\"blue\"".into();
        let nans = agent_forms::answer(&nbsp_form, &ndrafts)
            .expect("NBSP-trimmed literal quote entry must submit cleanly under maxItems=2");
        assert_eq!(nans["names"], json!(["red", "\"blue\""]));

        // Round 16 regressions:
        // 1. Form-level regex work budget prevents 32 required 64-option radio fields with heavy
        // patterns from stalling UI render/validation.
        let heavy_fields: Vec<serde_json::Value> = (0..32)
            .map(|fi| {
                let mut opts: Vec<serde_json::Value> = (0..63)
                    .map(|oi| {
                        let val = format!("{}_{fi}_{oi}", "a".repeat(500));
                        json!({"value": val, "label": format!("Opt {oi}")})
                    })
                    .collect();
                opts.push(json!({"value": format!("{}b", "a".repeat(256)), "label": "Match"}));
                json!({
                    "key": format!("f{fi}"),
                    "title": format!("Field {fi}"),
                    "type": "string",
                    "required": true,
                    "pattern": "a{256}b",
                    "options": opts
                })
            })
            .collect();
        let heavy_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r16-heavy".into(),
            title: "Heavy regex".into(),
            fields: heavy_fields,
        };
        form_work::BUILDS.take();
        form_work::REGEX_STEPS.take();
        let (state, _rx) = state_with_form(heavy_form);
        let mut hrt16 = Runtime::new(state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        hrt16.frame(0.0);
        let (builds, steps) = (form_work::BUILDS.take(), form_work::REGEX_STEPS.take());
        assert!(
            steps > 0 && steps <= builds * 2 * MAX_MATCH_STEPS,
            "32x64 regex option scan must share a form-level work budget: {steps} steps, {builds} builds"
        );

        // 2. Oversized custom multiselect default (100,000 comma items) does not materialize
        // unbounded checkbox rows and surfaces the form as unsupported.
        let huge_defaults: Vec<serde_json::Value> = (0..100_000)
            .map(|i| json!(format!("item{i:05},")))
            .collect();
        let huge_ms_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r16-huge-ms".into(),
            title: "Oversized default".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": [],
                "default": huge_defaults
            })],
        };
        form_work::DEFAULT_ITEMS.take();
        let (state, _rx) = state_with_form(huge_ms_form);
        let mut humrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        humrt.frame(0.0);
        let humtree = humrt.accessibility_json();
        assert_eq!(
            form_work::DEFAULT_ITEMS.take(),
            0,
            "oversized multiselect default must be rejected on its length, before any item is read"
        );
        assert!(
            humrt.state.agent.as_ref().unwrap().drafts[&("form-r16-huge-ms".into(), "tags".into())]
                .preserved_custom
                .is_empty(),
            "oversized multiselect default must not retain unbounded preserved checkboxes"
        );
        assert!(
            find_node(&humtree, &agent_forms::field_error_key("tags")).is_some(),
            "oversized visible multiselect default must surface field limit error while untouched"
        );
        assert!(has_state(
            find_node(&humtree, "answer-question").unwrap(),
            "disabled"
        ));

        // 3 & 4. Hidden date-time default `2026-11-26` and hidden email default `a@b..c` are
        // accepted (matching OpenCode); edited local date-time normalizes to UTC while untouched
        // protocol default is preserved verbatim.
        let dt_mail_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r16-dt-mail".into(),
            title: "Date and email".into(),
            fields: vec![
                json!({
                    "key": "hdt",
                    "type": "string",
                    "format": "date-time",
                    "hidden": true,
                    "required": true,
                    "default": "2026-11-26"
                }),
                json!({
                    "key": "hmail",
                    "type": "string",
                    "format": "email",
                    "hidden": true,
                    "required": true,
                    "default": "a@b..c"
                }),
                json!({
                    "key": "vdt",
                    "title": "Schedule",
                    "type": "string",
                    "format": "date-time",
                    "default": "2026-11-26T14:30"
                }),
            ],
        };
        let mut dm_drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&dt_mail_form), &mut dm_drafts);
        let untouched_dm = agent_forms::answer(&dt_mail_form, &dm_drafts)
            .expect("hidden date-only date-time, a@b..c email, and untouched default must pass");
        assert_eq!(untouched_dm["hdt"], json!("2026-11-26"));
        assert_eq!(untouched_dm["hmail"], json!("a@b..c"));
        assert_eq!(untouched_dm["vdt"], json!("2026-11-26T14:30"));
        dm_drafts
            .get_mut(&("form-r16-dt-mail".into(), "vdt".into()))
            .unwrap()
            .editor()
            .text = "2026-11-26T15:45".into();
        let edited_dm = agent_forms::answer(&dt_mail_form, &dm_drafts)
            .expect("edited local datetime must normalize to UTC and submit");
        let edited_vdt = edited_dm["vdt"].as_str().unwrap();
        assert!(
            edited_vdt.ends_with('Z') && edited_vdt.len() == 24,
            "edited local date-time must normalize to UTC RFC 3339, got {edited_vdt}"
        );

        // 5. Untouched visible optional string with explicit `default: ""` activates `when.eq ""`
        // and submits `""`.
        let empty_str_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r16-empty-str".into(),
            title: "Empty default".into(),
            fields: vec![
                json!({"key": "note", "title": "Note", "type": "string", "default": ""}),
                json!({
                    "key": "follow",
                    "title": "Follow-up",
                    "type": "string",
                    "required": true,
                    "default": "yes",
                    "when": [{"key": "note", "op": "eq", "value": ""}]
                }),
            ],
        };
        let (state, _rx) = state_with_form(empty_str_form);
        let mut esrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        esrt.frame(0.0);
        let estree = esrt.accessibility_json();
        assert!(
            find_node(&estree, &agent_forms::field_editor_key("follow")).is_some(),
            "untouched visible optional string default '' must activate when.eq '' dependent"
        );
        let esans = agent_forms::answer(
            &esrt.state.agent.as_ref().unwrap().forms[0],
            &esrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("untouched explicit empty string default and dependent must submit");
        assert_eq!(esans, json!({"note": "", "follow": "yes"}));

        // 6. Untouched visible multiselect preserves exact order `["beta", "alpha"]` and
        // duplicate multiplicity `["alpha", "alpha"]` for `minItems: 2`.
        let ordered_ms_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r16-ordered-ms".into(),
            title: "Ordered multiselect".into(),
            fields: vec![
                json!({
                    "key": "order",
                    "title": "Order",
                    "type": "multiselect",
                    "options": [
                        {"value": "alpha", "label": "Alpha"},
                        {"value": "beta", "label": "Beta"}
                    ],
                    "default": ["beta", "alpha"]
                }),
                json!({
                    "key": "dups",
                    "title": "Dups",
                    "type": "multiselect",
                    "minItems": 2,
                    "options": [{"value": "alpha", "label": "Alpha"}],
                    "default": ["alpha", "alpha"]
                }),
            ],
        };
        let (state, _rx) = state_with_form(ordered_ms_form);
        let mut omrt = Runtime::new(state, render_form, (420.0, 560.0), Env::new(false, 1.0));
        omrt.frame(0.0);
        let omtree = omrt.accessibility_json();
        assert!(
            find_node(&omtree, "form-unsupported").is_none(),
            "untouched ['alpha','alpha'] default must satisfy minItems=2 without unsupported banner"
        );
        let omans = agent_forms::answer(
            &omrt.state.agent.as_ref().unwrap().forms[0],
            &omrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("untouched ordered and duplicate multiselect defaults must submit verbatim");
        assert_eq!(omans["order"], json!(["beta", "alpha"]));
        assert_eq!(omans["dups"], json!(["alpha", "alpha"]));

        // 7. BOM / U+FEFF before entry in custom multiselect is trimmed while keeping literal quotes.
        let mut bom_drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&nbsp_form), &mut bom_drafts);
        bom_drafts
            .get_mut(&("form-r15-nbsp".into(), "names".into()))
            .unwrap()
            .custom_editor()
            .text = "red,\u{FEFF}\"blue\"".into();
        let bom_ans = agent_forms::answer(&nbsp_form, &bom_drafts)
            .expect("U+FEFF-trimmed literal quote entry must submit cleanly under maxItems=2");
        assert_eq!(bom_ans["names"], json!(["red", "\"blue\""]));

        // 8. Disjoint key namespaces: choice field `x` and free-text field `body:1:x` never
        // collide on sibling keys, and focus lookup returns the exact editor key.
        let disjoint_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r16-disjoint".into(),
            title: "Disjoint keys".into(),
            fields: vec![
                json!({
                    "key": "x",
                    "title": "Choice X",
                    "type": "string",
                    "options": [{"value": "a", "label": "A"}]
                }),
                json!({
                    "key": "body:1:x",
                    "title": "Free body",
                    "type": "string"
                }),
            ],
        };
        let (state, _rx) = state_with_form(disjoint_form);
        let mut drt = Runtime::new(state, render_form, (420.0, 560.0), Env::new(false, 1.0));
        drt.frame(0.0);
        let dtree = drt.accessibility_json();
        let editor_key = agent_forms::field_editor_key("body:1:x");
        let container_key = agent_forms::field_container_key("x");
        assert_ne!(editor_key, container_key);
        assert!(
            find_node(&dtree, &container_key).is_some(),
            "choice field container must keep its disjoint container key"
        );
        assert_eq!(
            find_input(&dtree, &editor_key)["role"],
            "multiline-text-input",
            "free-text editor must keep its exact editor key without colliding with choice container"
        );
        drt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-r16-disjoint".into(), "body:1:x".into()))
                .unwrap()
                .edit
                .focused = true;
        });
        assert_eq!(
            crate::agent::focused_control_key(&drt.state, Some(&editor_key))
                .map(|(k, _)| k)
                .as_deref(),
            Some(editor_key.as_str())
        );
    });
}

#[test]
fn reducible_overlimit_multiselect_ordered_edits_optional_hidden_min_items_dst_and_rfc2822_dates() {
    crate::strings::with_locale("en", || {
        // 1. 33 declared options all selected by default with `maxItems: 32` is NOT permanently
        // unanswerable: unchecking one option brings the count to 32 and enables Answer.
        let thirty_three_opts: Vec<serde_json::Value> = (0..33)
            .map(|i| json!({"value": format!("opt_{i:02}"), "label": format!("Option {i:02}")}))
            .collect();
        let thirty_three_defaults: Vec<serde_json::Value> =
            (0..33).map(|i| json!(format!("opt_{i:02}"))).collect();
        let over_limit_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r17-overlimit".into(),
            title: "Over limit".into(),
            fields: vec![json!({
                "key": "picks",
                "title": "Picks",
                "type": "multiselect",
                "maxItems": 32,
                "options": thirty_three_opts,
                "default": thirty_three_defaults
            })],
        };
        let (state, _rx) = state_with_form(over_limit_form);
        let mut olrt = Runtime::new(state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        olrt.frame(0.0);
        let oltree = olrt.accessibility_json();
        assert!(
            find_node(&oltree, "form-unsupported").is_none(),
            "33 selected declared options must be reducible rather than marked unsupported"
        );
        assert!(has_state(
            find_node(&oltree, "answer-question").unwrap(),
            "disabled"
        ));
        olrt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-r17-overlimit".into(), "picks".into()))
                .unwrap()
                .toggle("opt_00");
        });
        olrt.frame(1.0 / 60.0);
        let ol_after = olrt.accessibility_json();
        assert!(
            !has_state(find_node(&ol_after, "answer-question").unwrap(), "disabled"),
            "unchecking one option from 33 must enable Answer at 32 items"
        );
        let ol_ans = agent_forms::answer(
            &olrt.state.agent.as_ref().unwrap().forms[0],
            &olrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("32 remaining picks must submit cleanly");
        assert_eq!(ol_ans["picks"].as_array().unwrap().len(), 32);

        // 2. Editing a multiselect preserves order and duplicate multiplicity of untouched entries:
        // starting from `["b", "b"]` and checking `a` submits `["b", "b", "a"]`.
        let edit_order_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r17-order-edit".into(),
            title: "Order edit".into(),
            fields: vec![json!({
                "key": "items",
                "title": "Items",
                "type": "multiselect",
                "options": [
                    {"value": "a", "label": "A"},
                    {"value": "b", "label": "B"}
                ],
                "default": ["b", "b"]
            })],
        };
        let mut odrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&edit_order_form), &mut odrafts);
        odrafts
            .get_mut(&("form-r17-order-edit".into(), "items".into()))
            .unwrap()
            .toggle("a");
        let oans = agent_forms::answer(&edit_order_form, &odrafts)
            .expect("checking 'a' on default ['b', 'b'] must submit cleanly");
        assert_eq!(oans["items"], json!(["b", "b", "a"]));

        // 3. Optional hidden multiselect with `minItems: 1` and no default omits key and keeps
        // Answer enabled.
        let opt_hidden_min_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r17-hidden-min".into(),
            title: "Hidden minItems".into(),
            fields: vec![json!({
                "key": "tags",
                "type": "multiselect",
                "hidden": true,
                "minItems": 1,
                "options": [{"value": "prod", "label": "Prod"}]
            })],
        };
        let (state, _rx) = state_with_form(opt_hidden_min_form);
        let mut hmrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        hmrt.frame(0.0);
        let hmtree = hmrt.accessibility_json();
        assert!(
            find_node(&hmtree, "form-unsupported").is_none(),
            "optional absent hidden multiselect with minItems=1 must not block the form"
        );
        assert!(
            !has_state(find_node(&hmtree, "answer-question").unwrap(), "disabled"),
            "optional absent hidden multiselect with minItems=1 must keep Answer enabled"
        );
        let hmans = agent_forms::answer(
            &hmrt.state.agent.as_ref().unwrap().forms[0],
            &hmrt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("optional absent hidden multiselect with minItems=1 must submit empty object");
        assert_eq!(hmans, json!({}));

        // 4. Desktop DST disambiguation matches ECMAScript Date (`America/New_York`):
        // spring-forward gap `2026-03-08T02:30` -> `2026-03-08T07:30:00.000Z` (03:30 EDT),
        // fall-back overlap `2026-11-01T01:30` -> `2026-11-01T05:30:00.000Z` (earlier EDT instant).
        let ny_clock = |utc_secs: i64| -> Option<(i32, i32, i32, i32, i32, i32)> {
            // 2026 America/New_York DST:
            // starts 2026-03-08 07:00:00Z (1772953200), ends 2026-11-01 06:00:00Z (1793512800)
            let offset = if (1_772_953_200..1_793_512_800).contains(&utc_secs) {
                -4 * 3600
            } else {
                -5 * 3600
            };
            let local = utc_secs + offset;
            let days = local.div_euclid(86_400);
            let sod = local.rem_euclid(86_400);
            let z = days + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = mp + if mp < 10 { 3 } else { -9 };
            let y = y + i64::from(m <= 2);
            Some((
                y as i32,
                m as i32,
                d as i32,
                (sod / 3600) as i32,
                ((sod % 3600) / 60) as i32,
                (sod % 60) as i32,
            ))
        };
        assert_eq!(
            crate::agent::string_constraints::normalize_local_date_time_with_clock(
                "2026-03-08T02:30",
                ny_clock
            )
            .as_deref(),
            Some("2026-03-08T07:30:00.000Z")
        );
        assert_eq!(
            crate::agent::string_constraints::normalize_local_date_time_with_clock(
                "2026-11-01T01:30",
                ny_clock
            )
            .as_deref(),
            Some("2026-11-01T05:30:00.000Z")
        );

        // 5. Required hidden `date-time` field with RFC 2822 default `"Thu, 26 Nov 2026 14:30:00 GMT"`
        // passes on desktop and submits verbatim.
        let rfc2822_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r17-rfc2822".into(),
            title: "RFC 2822 date".into(),
            fields: vec![json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "hidden": true,
                "required": true,
                "default": "Thu, 26 Nov 2026 14:30:00 GMT"
            })],
        };
        let (state, _rx) = state_with_form(rfc2822_form);
        let mut r28rt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        r28rt.frame(0.0);
        let r28tree = r28rt.accessibility_json();
        assert!(
            !has_state(find_node(&r28tree, "answer-question").unwrap(), "disabled"),
            "RFC 2822 hidden date-time default must keep Answer enabled on desktop"
        );
        let r28ans = agent_forms::answer(
            &r28rt.state.agent.as_ref().unwrap().forms[0],
            &r28rt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("RFC 2822 hidden date-time default must submit verbatim");
        assert_eq!(r28ans["when"], json!("Thu, 26 Nov 2026 14:30:00 GMT"));
    });
}
