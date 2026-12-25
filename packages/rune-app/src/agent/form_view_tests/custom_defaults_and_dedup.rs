use super::{find_node, form_work, has_state, render_form, state_with_form, tap};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn empty_custom_default_blank_custom_empty_option_us_hyphen_date_and_single_pass_multiselect_render()
 {
    crate::strings::with_locale("en", || {
        // 1. Optional string field with `custom: true`, one non-empty option, and `default: ""`
        // preserves the untouched empty custom default, activates `when: eq ""`, and submits both.
        // Typing then clearing the custom editor drops back to absent (matching Solid).
        let empty_custom_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r21-empty-custom".into(),
            title: "Mode".into(),
            fields: vec![
                json!({
                    "key": "mode",
                    "title": "Mode",
                    "type": "string",
                    "custom": true,
                    "options": [{"value": "fast", "label": "Fast"}],
                    "default": ""
                }),
                json!({
                    "key": "followup",
                    "title": "Follow-up",
                    "type": "string",
                    "default": "details",
                    "when": [{"key": "mode", "op": "eq", "value": ""}]
                }),
            ],
        };
        let mut drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&empty_custom_form), &mut drafts);
        let untouched = agent_forms::answer(&empty_custom_form, &drafts)
            .expect("untouched explicit empty custom default must activate follow-up and submit");
        assert_eq!(untouched, json!({"mode": "", "followup": "details"}));
        drafts
            .get_mut(&("form-r21-empty-custom".into(), "mode".into()))
            .unwrap()
            .custom_editor()
            .text = "custom".into();
        let typed = agent_forms::answer(&empty_custom_form, &drafts).unwrap();
        assert_eq!(typed, json!({"mode": "custom"}));
        drafts
            .get_mut(&("form-r21-empty-custom".into(), "mode".into()))
            .unwrap()
            .custom_editor()
            .text
            .clear();
        let cleared = agent_forms::answer(&empty_custom_form, &drafts).unwrap();
        assert_eq!(cleared, json!({}));

        // 2. Blank custom input (`" "`) in a custom multiselect with a declared `""` option
        // ("None") never marks "None" checked and still lets the user toggle "None" on and off.
        let empty_opt_ms = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r21-blank-opt".into(),
            title: "Choices".into(),
            fields: vec![json!({
                "key": "picks",
                "title": "Picks",
                "type": "multiselect",
                "custom": true,
                "minItems": 1,
                "options": [{"value": "", "label": "None"}]
            })],
        };
        let (state, _rx) = state_with_form(empty_opt_ms);
        let mut brt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        brt.frame(0.0);
        brt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-r21-blank-opt".into(), "picks".into()))
                .unwrap()
                .custom_editor()
                .text = " ".into();
        });
        brt.frame(1.0 / 60.0);
        let none_key = agent_forms::multi_option_key("picks", "");
        let btree1 = brt.accessibility_json();
        assert!(
            has_state(find_node(&btree1, &none_key).unwrap(), "unchecked"),
            "blank custom input must not mark declared empty-value checkbox as checked"
        );
        assert!(has_state(
            find_node(&btree1, "answer-question").unwrap(),
            "disabled"
        ));
        // Clicking "None" explicitly selects `""`, satisfies `minItems: 1`, and submits `[""]`.
        tap(&mut brt, &none_key);
        let btree2 = brt.accessibility_json();
        assert!(has_state(find_node(&btree2, &none_key).unwrap(), "checked"));
        assert!(!has_state(
            find_node(&btree2, "answer-question").unwrap(),
            "disabled"
        ));
        let bans = agent_forms::answer(
            &brt.state.agent.as_ref().unwrap().forms[0],
            &brt.state.agent.as_ref().unwrap().drafts,
        )
        .expect("explicitly selecting declared empty-value checkbox must submit");
        assert_eq!(bans["picks"], json!([""]));

        // 3. Desktop accepts US hyphenated `date-time` default `11-26-2026 14:30:00` in a
        // required hidden field and submits it verbatim.
        let us_dt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r21-us-dt".into(),
            title: "US date".into(),
            fields: vec![json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "hidden": true,
                "required": true,
                "default": "11-26-2026 14:30:00"
            })],
        };
        let mut udrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&us_dt_form), &mut udrafts);
        let uans = agent_forms::answer(&us_dt_form, &udrafts)
            .expect("US hyphenated date-time default must pass on desktop");
        assert_eq!(uans["when"], json!("11-26-2026 14:30:00"));

        // 4. Pasting a huge comma-separated column (> 20,000 UTF-16 code units) into a 64-option
        // custom multiselect stays fast on render (O(1) size bailout, never reparsed 64 times).
        let opts_64: Vec<serde_json::Value> = (0..64)
            .map(|i| json!({"value": format!("opt_{i:02}"), "label": format!("Opt {i:02}")}))
            .collect();
        let big_paste_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r21-paste".into(),
            title: "Paste".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": opts_64
            })],
        };
        let (mut state, _rx) = state_with_form(big_paste_form);
        state
            .agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("form-r21-paste".into(), "tags".into()))
            .unwrap()
            .custom_editor()
            .text = (0..10_000)
            .map(|i| format!("row{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        form_work::CUSTOM_ENTRIES.take();
        let mut prt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        prt.frame(0.0);
        prt.frame(1.0 / 60.0);
        assert_eq!(
            form_work::CUSTOM_ENTRIES.take(),
            0,
            "oversized custom paste across 64 multiselect options must bail out before parsing"
        );
    });
}

#[test]
fn checkbox_custom_dedup_unpadded_local_dt_normalization_literal_quotes_optional_bad_pattern_and_bounded_option_descriptions()
 {
    crate::strings::with_locale("en", || {
        // 1. Checking Production (`prod`) and entering `prod` in Other values preserves
        // Solid/OpenCode multiplicity (`["prod", "prod"]`), satisfying `minItems: 2`.
        let multi_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r22-dedup".into(),
            title: "Deploy".into(),
            fields: vec![json!({
                "key": "targets",
                "title": "Targets",
                "type": "multiselect",
                "custom": true,
                "minItems": 2,
                "options": [{"value": "prod", "label": "Production"}]
            })],
        };
        let mut drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&multi_form), &mut drafts);
        let td = drafts
            .get_mut(&("form-r22-dedup".into(), "targets".into()))
            .unwrap();
        td.toggle("prod");
        td.custom_editor().text = "prod".into();
        let ans = agent_forms::answer(&multi_form, &drafts)
            .expect("checked prod + custom 'prod' must preserve Solid/OpenCode multiplicity");
        assert_eq!(ans["targets"], json!(["prod", "prod"]));

        // 2. Unpadded local date-time `2026-11-26 4:30` normalizes to UTC `2026-11-26T09:30:00.000Z`
        // under US Eastern time (-05:00) instead of falling back to the raw timezone-less string.
        let est_clock = |utc_secs: i64| -> Option<(i32, i32, i32, i32, i32, i32)> {
            let local = utc_secs - 5 * 3600;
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
                "2026-11-26 4:30",
                est_clock
            )
            .as_deref(),
            Some("2026-11-26T09:30:00.000Z")
        );

        // 3. Literal quotes like `"prod"` entered into custom multiselect stay `"prod"` verbatim.
        let literal_quote_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r22-quotes".into(),
            title: "Quotes".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "custom": true,
                "options": []
            })],
        };
        let mut qdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&literal_quote_form), &mut qdrafts);
        qdrafts
            .get_mut(&("form-r22-quotes".into(), "tags".into()))
            .unwrap()
            .custom_editor()
            .text = "\"prod\"".into();
        let qans = agent_forms::answer(&literal_quote_form, &qdrafts).unwrap();
        assert_eq!(qans["tags"], json!(["\"prod\""]));

        // 4. An unused optional field with malformed pattern `[unclosed` does not block submitting
        // a sibling required field, while typing into the optional field still rejects the value.
        let opt_bad_pat_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r22-opt-pat".into(),
            title: "Profile".into(),
            fields: vec![
                json!({"key": "name", "title": "Name", "type": "string", "required": true}),
                json!({"key": "note", "title": "Note", "type": "string", "pattern": "[unclosed"}),
            ],
        };
        assert!(agent_forms::supported(&opt_bad_pat_form));
        let mut pdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&opt_bad_pat_form), &mut pdrafts);
        pdrafts
            .get_mut(&("form-r22-opt-pat".into(), "name".into()))
            .unwrap()
            .editor()
            .text = "Alice".into();
        let pans = agent_forms::answer(&opt_bad_pat_form, &pdrafts)
            .expect("untouched optional field with malformed pattern must not block required Name");
        assert_eq!(pans, json!({"name": "Alice"}));
        pdrafts
            .get_mut(&("form-r22-opt-pat".into(), "note".into()))
            .unwrap()
            .editor()
            .text = "typed".into();
        assert!(
            agent_forms::answer(&opt_bad_pat_form, &pdrafts).is_err(),
            "supplying text into a field with malformed pattern must fail closed"
        );

        // 5. Ten options each with a 100 KiB description bound both initial visual layout and
        // accessibility strings, exposing an incremental reveal button per truncated option.
        let huge_opt_desc = "E".repeat(100_000);
        let opts_10: Vec<serde_json::Value> = (0..10)
            .map(|i| {
                json!({
                    "value": format!("opt_{i}"),
                    "label": format!("Option {i}"),
                    "description": huge_opt_desc
                })
            })
            .collect();
        let big_opt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r22-opt-desc".into(),
            title: "Large options".into(),
            fields: vec![json!({
                "key": "choice",
                "title": "Choice",
                "type": "string",
                "options": opts_10
            })],
        };
        let (state, _rx) = state_with_form(big_opt_form);
        let mut brt = Runtime::new(state, render_form, (420.0, 2600.0), Env::new(false, 1.0));
        brt.frame(0.0);
        let laid_out: usize = brt
            .elements()
            .into_iter()
            .filter_map(|e| e.text.map(|t| t.len()))
            .sum();
        assert!(
            laid_out < 10_000,
            "10x100KiB option descriptions must lay out bounded previews only (got {laid_out} bytes)"
        );
        let btree = brt.accessibility_json();
        let opt0_key = agent_forms::string_option_key("choice", "opt_0");
        let opt0_node = find_node(&btree, &opt0_key).unwrap();
        assert!(
            opt0_node["description"]
                .as_str()
                .is_some_and(|d| d.len() < 400),
            "option accessibility description must stay bounded (< 400 bytes), never 100 KiB"
        );
        let initial_desc_len: usize = brt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("description"))
            .filter_map(|e| e.text.map(|t| t.len()))
            .sum();
        assert!(
            initial_desc_len < 4_000,
            "initial visual option descriptions across 10 options must be bounded (< 4 KiB, got {initial_desc_len})"
        );
        // Activating the separate reveal button expands opt_0 by one bounded step without
        // expanding sibling options or bloating opt_0's accessibility string.
        let reveal0 = agent_forms::option_desc_reveal_key("choice", "opt_0");
        let reveal0_node = find_node(&btree, &reveal0).unwrap();
        assert!(
            reveal0_node["name"]
                .as_str()
                .is_some_and(|n| n.contains("Option 0")),
            "reveal button must identify its option in accessible name"
        );
        tap(&mut brt, &reveal0);
        let after_desc_len: usize = brt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("description"))
            .filter_map(|e| e.text.map(|t| t.len()))
            .sum();
        assert!(
            after_desc_len > initial_desc_len + 1_500 && after_desc_len < 6_000,
            "revealing one step must expand opt_0 by ~2,000 chars only (got {after_desc_len})"
        );
        let btree_after = brt.accessibility_json();
        let opt0_after = find_node(&btree_after, &opt0_key).unwrap();
        assert!(
            opt0_after["description"]
                .as_str()
                .is_some_and(|d| d.len() > 2_000 && d.len() < 3_000),
            "option accessibility description must expose the newly revealed 2,000-char chunk while staying bounded (never 100 KiB)"
        );
    });
}
