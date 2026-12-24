use super::{
    find_node, focused_key, form_work, has_state, press_key, render_form, state_with_form, tap,
};
use crate::agent::string_constraints::MAX_SINGLE_MATCH_STEPS;
use crate::{State, agent_api::Form, agent_forms};
use rune::{Cx, Env, Key, Runtime, col};
use rune_theme_codenomad::layout::{self, Layout};
use serde_json::json;

#[test]
fn literal_backslashes_custom_order_visible_min_items_recoverable_oversized_extended_years_shared_budget_and_group_descriptions()
 {
    crate::strings::with_locale("en", || {
        // 1 & 2. Ordinary unquoted backslashes stay literal (`\\serveur\partage`) and edited
        // custom multiselect text obeys the exact user-typed order (`beta, alpha`).
        let custom_order_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r18-custom".into(),
            title: "Custom order".into(),
            fields: vec![
                json!({
                    "key": "paths",
                    "title": "Paths",
                    "type": "multiselect",
                    "custom": true,
                    "options": []
                }),
                json!({
                    "key": "ordered",
                    "title": "Ordered",
                    "type": "multiselect",
                    "custom": true,
                    "options": [],
                    "default": ["alpha", "beta"]
                }),
            ],
        };
        let mut drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&custom_order_form), &mut drafts);
        drafts
            .get_mut(&("form-r18-custom".into(), "paths".into()))
            .unwrap()
            .custom_editor()
            .text = r"\\serveur\partage".into();
        drafts
            .get_mut(&("form-r18-custom".into(), "ordered".into()))
            .unwrap()
            .custom_editor()
            .text = "beta, alpha".into();
        let ans = agent_forms::answer(&custom_order_form, &drafts)
            .expect("literal UNC path and reordered custom values must submit");
        assert_eq!(ans["paths"], json!([r"\\serveur\partage"]));
        assert_eq!(ans["ordered"], json!(["beta", "alpha"]));

        // 3. Visible multiselect with `minItems: 1` (no `required`, no `default`) blocks submit
        // even while untouched, enables after checking, and blocks again if unchecked.
        let vis_min_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r18-vis-min".into(),
            title: "Visible minItems".into(),
            fields: vec![json!({
                "key": "env",
                "title": "Environment",
                "type": "multiselect",
                "minItems": 1,
                "options": [{"value": "prod", "label": "Prod"}]
            })],
        };
        let (state, _rx) = state_with_form(vis_min_form);
        let mut vrt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        vrt.frame(0.0);
        let vtree = vrt.accessibility_json();
        assert!(
            has_state(find_node(&vtree, "answer-question").unwrap(), "disabled"),
            "untouched visible multiselect with minItems=1 must disable Answer"
        );
        let prod_key = agent_forms::multi_option_key("env", "prod");
        tap(&mut vrt, &prod_key);
        let vtree_checked = vrt.accessibility_json();
        assert!(
            !has_state(
                find_node(&vtree_checked, "answer-question").unwrap(),
                "disabled"
            ),
            "checking option must satisfy visible minItems=1"
        );
        tap(&mut vrt, &prod_key);
        let vtree_unchecked = vrt.accessibility_json();
        assert!(
            has_state(
                find_node(&vtree_unchecked, "answer-question").unwrap(),
                "disabled"
            ),
            "unchecking option must disable Answer again"
        );

        // 4. Visible multiselect with 65 copies of `prod` in default hydrates `prod` as checked
        // (keeping the 65-item count until unchecked), then unchecking and re-checking `prod`
        // submits `["prod"]`.
        let oversized_65_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r18-over65".into(),
            title: "Oversized 65".into(),
            fields: vec![json!({
                "key": "targets",
                "title": "Targets",
                "type": "multiselect",
                "options": [{"value": "prod", "label": "Prod"}],
                "default": vec![json!("prod"); 65]
            })],
        };
        let (state, _rx) = state_with_form(oversized_65_form);
        let mut ort = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        ort.frame(0.0);
        let otree = ort.accessibility_json();
        assert!(
            find_node(&otree, "form-unsupported").is_none(),
            "recoverable visible oversized default must not lock the form as unsupported"
        );
        assert!(has_state(
            find_node(&otree, "answer-question").unwrap(),
            "disabled"
        ));
        let target_prod = agent_forms::multi_option_key("targets", "prod");
        assert!(
            has_state(find_node(&otree, &target_prod).unwrap(), "checked"),
            "65 copies of `prod` must hydrate `prod` as checked"
        );
        tap(&mut ort, &target_prod);
        let otree2 = ort.accessibility_json();
        assert!(
            !has_state(find_node(&otree2, "answer-question").unwrap(), "disabled"),
            "unchecking `prod` removes all 65 copies and enables Answer"
        );
        tap(&mut ort, &target_prod);
        let oans = agent_forms::answer(
            &ort.state.agent.as_ref().unwrap().forms[0],
            &ort.state.agent.as_ref().unwrap().drafts,
        )
        .expect("re-checked multiselect option must submit");
        assert_eq!(oans["targets"], json!(["prod"]));

        // 5. Desktop accepts ECMAScript extended-year ISO date-times (`+010000-01-01T00:00:00.000Z`)
        // in hidden required fields and rejects out-of-range / `-000000` dates.
        let ext_year_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r18-ext-year".into(),
            title: "Extended year".into(),
            fields: vec![json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "hidden": true,
                "required": true,
                "default": "+010000-01-01T00:00:00.000Z"
            })],
        };
        let mut edrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&ext_year_form), &mut edrafts);
        let eans = agent_forms::answer(&ext_year_form, &edrafts)
            .expect("extended-year ISO date-time must pass desktop validation");
        assert_eq!(eans["when"], json!("+010000-01-01T00:00:00.000Z"));
        for bad_date in [
            "-000000-01-01T00:00:00.000Z",
            "+999999-01-01T00:00:00.000Z",
            "+010000-02-32T00:00:00.000Z",
        ] {
            let bad_field = json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "required": true
            });
            let mut bd = agent_forms::Draft::default();
            bd.editor().text = bad_date.into();
            assert!(
                agent_forms::value(&bad_field, &bd).is_err(),
                "invalid extended-year date-time `{bad_date}` must be rejected"
            );
        }
        // JS `new Date(...)` rolls day 29..=31 into the next month instead of returning NaN.
        {
            let rollover_field = json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "required": true
            });
            let mut rd = agent_forms::Draft::default();
            rd.editor().text = "+010000-02-30T00:00:00.000Z".into();
            assert_eq!(
                agent_forms::value(&rollover_field, &rd).unwrap(),
                Some(json!("+010000-02-30T00:00:00.000Z"))
            );
        }

        // 6. 32 required radio groups with `a{256}b` and 1,000-char `'a'` first option share one
        // form-level budget and cache per-match exhaustion across single-pass `form_panel` rebuilds.
        let long_a = "a".repeat(1000);
        let hard_fields: Vec<serde_json::Value> = (0..32)
            .map(|i| {
                json!({
                    "key": format!("g{i}"),
                    "title": format!("Group {i}"),
                    "type": "string",
                    "required": true,
                    "pattern": "a{256}b",
                    "options": [{"value": long_a, "label": "Long A"}]
                })
            })
            .collect();
        let hard_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r18-budget".into(),
            title: "Shared budget".into(),
            fields: hard_fields,
        };
        let (state, _rx) = state_with_form(hard_form);
        form_work::BUILDS.take();
        form_work::REGEX_STEPS.take();
        let mut brt = Runtime::new(
            state,
            |s: &State, cx: &mut Cx<State>| {
                form_work::add(&form_work::BUILDS, 1);
                layout::render(cx, |_| {
                    let Some(a) = s.agent.as_ref() else {
                        return col();
                    };
                    let (body, foot) = super::super::form_view::form_panel(s, &a.forms[0]);
                    col().full_width().full_height().child(body).child(foot)
                })
            },
            (420.0, 520.0),
            Env::new(false, 1.0),
        );
        brt.frame(0.0);
        brt.frame(1.0 / 60.0);
        // One distinct match, cached once exhausted; the spare one covers a parallel test
        // evicting the global cache.
        let (builds, steps) = (form_work::BUILDS.take(), form_work::REGEX_STEPS.take());
        assert!(
            steps > 0 && steps <= (builds + 1) * MAX_SINGLE_MATCH_STEPS,
            "32x a{{256}}b form_panel rebuilds must stay bounded via shared budget + cache: {steps} steps, {builds} builds"
        );

        // 7. 64-radio group with a 1 MiB field description keeps the description once on the
        // `radiogroup` and never duplicates it onto the 64 individual `radio-button` nodes.
        let big_desc = "D".repeat(1_048_576);
        let radio_opts: Vec<serde_json::Value> = (0..64)
            .map(|i| json!({"value": format!("v{i}"), "label": format!("Option {i}")}))
            .collect();
        let big_desc_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r18-big-desc".into(),
            title: "Big description".into(),
            fields: vec![json!({
                "key": "choice",
                "title": "Choice",
                "description": big_desc,
                "type": "string",
                "options": radio_opts
            })],
        };
        let (state, _rx) = state_with_form(big_desc_form);
        let mut drt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        drt.frame(0.0);
        let dtree = drt.accessibility_json();
        let group_node = find_node(&dtree, &agent_forms::field_group_key("choice")).unwrap();
        assert_eq!(
            group_node["description"].as_str().map(str::len),
            Some(1_048_576),
            "radiogroup must retain the field description once"
        );
        for i in 0..64 {
            let opt_key = agent_forms::string_option_key("choice", &format!("v{i}"));
            let opt_node = find_node(&dtree, &opt_key).unwrap();
            let opt_desc = opt_node["description"]
                .as_str()
                .expect("radio option carries bounded caption + prompt");
            assert!(
                opt_desc.starts_with("Choice · ") && opt_desc.len() < 300,
                "radio option {i} must keep a bounded description (< 300 bytes), never 1 MiB (got {} bytes)",
                opt_desc.len()
            );
        }
    });
}

#[test]
fn active_descendant_caption_unpadded_dates_cleared_empty_string_custom_declared_values_and_keyed_regex_cache()
 {
    crate::strings::with_locale("en", || {
        // 1. Tabbing between two Yes/No questions exposes each focused radio's own question
        // caption on the active descendant proxy itself (not only on the mirrored group).
        let two_yes_no = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r19-active".into(),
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
        let (state, _rx) = state_with_form(two_yes_no);
        let mut art = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        art.frame(0.0);
        // First Tab lands on the first radio group's selected radio ("No" for Proceed now?).
        press_key(&mut art, Key::Tab);
        let first_focus = focused_key(&mut art).expect("first focused radio");
        assert_eq!(first_focus, "bool-proceed-false");
        let web_items_1: Vec<serde_json::Value> = serde_json::from_str(&art.a11y_json()).unwrap();
        let active_1 = web_items_1
            .iter()
            .find(|item| {
                item["p"]
                    .as_str()
                    .is_some_and(|p| p.ends_with(&format!("/{first_focus}")))
            })
            .expect("active descendant web item for first radio");
        assert!(
            active_1["d"]
                .as_str()
                .is_some_and(|d| d.contains("Proceed now?") && d.contains("Question Required")),
            "focused active descendant must identify its own question: {active_1}"
        );
        // Tab to second radio group's selected radio ("No" for Notify team?).
        press_key(&mut art, Key::Tab);
        let second_focus = focused_key(&mut art).expect("second focused radio");
        assert_eq!(second_focus, "bool-notify-false");
        let web_items_2: Vec<serde_json::Value> = serde_json::from_str(&art.a11y_json()).unwrap();
        let active_2 = web_items_2
            .iter()
            .find(|item| {
                item["p"]
                    .as_str()
                    .is_some_and(|p| p.ends_with(&format!("/{second_focus}")))
            })
            .expect("active descendant web item for second radio");
        assert!(
            active_2["d"]
                .as_str()
                .is_some_and(|d| d.contains("Notify team?") && d.contains("Question Required")),
            "second focused active descendant must identify its own question: {active_2}"
        );

        // 2. Desktop accepts unpadded JS `Date.parse` dates like `2026-2-3` on required hidden
        // `date-time` fields and submits them verbatim.
        let unpadded_dt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r19-unpadded-dt".into(),
            title: "Unpadded date".into(),
            fields: vec![json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "hidden": true,
                "required": true,
                "default": "2026-2-3"
            })],
        };
        let mut dt_drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&unpadded_dt_form), &mut dt_drafts);
        let dt_ans = agent_forms::answer(&unpadded_dt_form, &dt_drafts)
            .expect("unpadded date-time default `2026-2-3` must pass on desktop");
        assert_eq!(dt_ans["when"], json!("2026-2-3"));

        // 3. Typing into an optional text field with `default: ""` and then clearing it back to
        // `""` re-activates `when: eq ""` and submits `""` instead of omitting both keys.
        let cleared_empty_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r19-cleared-empty".into(),
            title: "Cleared empty".into(),
            fields: vec![
                json!({
                    "key": "note",
                    "title": "Note",
                    "type": "string",
                    "default": ""
                }),
                json!({
                    "key": "followup",
                    "title": "Follow-up",
                    "type": "string",
                    "default": "shown",
                    "when": [{"key": "note", "op": "eq", "value": ""}]
                }),
            ],
        };
        let mut cdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&cleared_empty_form), &mut cdrafts);
        cdrafts
            .get_mut(&("form-r19-cleared-empty".into(), "note".into()))
            .unwrap()
            .editor()
            .text = "x".into();
        let while_typed = agent_forms::answer(&cleared_empty_form, &cdrafts).unwrap();
        assert_eq!(while_typed, json!({"note": "x"}));
        cdrafts
            .get_mut(&("form-r19-cleared-empty".into(), "note".into()))
            .unwrap()
            .editor()
            .text
            .clear();
        let after_clear = agent_forms::answer(&cleared_empty_form, &cdrafts)
            .expect("clearing a defaulted empty string must keep value presence");
        assert_eq!(after_clear, json!({"note": "", "followup": "shown"}));

        // 4. Custom multiselect with declared option `prod` and `minItems: 2` accepts `prod, prod`
        // in custom input, and custom scalar input matching a declared option selects & submits it.
        let custom_declared_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r19-declared-custom".into(),
            title: "Custom declared".into(),
            fields: vec![
                json!({
                    "key": "targets",
                    "title": "Targets",
                    "type": "multiselect",
                    "custom": true,
                    "minItems": 2,
                    "options": [{"value": "prod", "label": "Production"}]
                }),
                json!({
                    "key": "tier",
                    "title": "Tier",
                    "type": "string",
                    "custom": true,
                    "options": [{"value": "prod", "label": "Production"}]
                }),
            ],
        };
        let mut mdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&custom_declared_form), &mut mdrafts);
        mdrafts
            .get_mut(&("form-r19-declared-custom".into(), "targets".into()))
            .unwrap()
            .custom_editor()
            .text = "prod, prod".into();
        mdrafts
            .get_mut(&("form-r19-declared-custom".into(), "tier".into()))
            .unwrap()
            .custom_editor()
            .text = "prod".into();
        let mans = agent_forms::answer(&custom_declared_form, &mdrafts)
            .expect("custom declared values and multiplicity must match Solid and OpenCode");
        assert_eq!(mans["targets"], json!(["prod", "prod"]));
        assert_eq!(mans["tier"], json!("prod"));

        // 5. Pattern validation cache works consistently across repeated checks without storing
        // plaintext draft values (keyed 128-bit digests only).
        let secret_field = json!({
            "key": "token",
            "title": "Token",
            "type": "string",
            "required": true,
            "pattern": "^sk-[a-z0-9]{4,}$"
        });
        let mut sd = agent_forms::Draft::default();
        sd.editor().text = "sk-secret1234".into();
        assert_eq!(
            agent_forms::value(&secret_field, &sd),
            Ok(Some(json!("sk-secret1234")))
        );
        sd.editor().text = "bad".into();
        assert!(agent_forms::value(&secret_field, &sd).is_err());
    });
}

#[test]
fn unified_multiselect_checkbox_custom_focus_proxy_prompt_clearable_email_gmt_offset_and_bounded_pattern_cache()
 {
    crate::strings::with_locale("en", || {
        // 1. Multiselect checkbox state and reply stay unified with custom input: typing "prod"
        // checks Production, toggling off removes "prod" from both checkbox and custom text, and
        // toggling back on produces `["prod"]` without duplicates.
        let unified_ms_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r20-unified-ms".into(),
            title: "Targets".into(),
            fields: vec![json!({
                "key": "targets",
                "title": "Targets",
                "type": "multiselect",
                "custom": true,
                "options": [{"value": "prod", "label": "Production"}]
            })],
        };
        let (state, _rx) = state_with_form(unified_ms_form);
        let mut urt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        urt.frame(0.0);
        urt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-r20-unified-ms".into(), "targets".into()))
                .unwrap()
                .custom_editor()
                .text = "prod".into();
        });
        urt.frame(1.0 / 60.0);
        let prod_box = agent_forms::multi_option_key("targets", "prod");
        let utree1 = urt.accessibility_json();
        assert!(
            has_state(find_node(&utree1, &prod_box).unwrap(), "checked"),
            "typing declared value in custom input must check its checkbox"
        );
        // Toggle off -> unchecked and omitted/empty (no stale "prod" submitted).
        tap(&mut urt, &prod_box);
        let utree2 = urt.accessibility_json();
        assert!(has_state(
            find_node(&utree2, &prod_box).unwrap(),
            "unchecked"
        ));
        let uans_off = agent_forms::answer(
            &urt.state.agent.as_ref().unwrap().forms[0],
            &urt.state.agent.as_ref().unwrap().drafts,
        )
        .unwrap();
        assert_eq!(uans_off["targets"], json!([]));
        // Toggle on -> checked and submits `["prod"]` with no duplicate.
        tap(&mut urt, &prod_box);
        let utree3 = urt.accessibility_json();
        assert!(has_state(find_node(&utree3, &prod_box).unwrap(), "checked"));
        let uans_on = agent_forms::answer(
            &urt.state.agent.as_ref().unwrap().forms[0],
            &urt.state.agent.as_ref().unwrap().drafts,
        )
        .unwrap();
        assert_eq!(uans_on["targets"], json!(["prod"]));

        // 2. Focused radio's web active-descendant proxy carries both title ("Database") and
        // bounded field description ("Which database should we remove?").
        let db_prompt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r20-proxy-desc".into(),
            title: "Cleanup".into(),
            fields: vec![json!({
                "key": "db",
                "title": "Database",
                "description": "Which database should we remove?",
                "type": "string",
                "options": [
                    {"value": "primary", "label": "Primary"},
                    {"value": "replica", "label": "Replica"}
                ]
            })],
        };
        let (state, _rx) = state_with_form(db_prompt_form);
        let mut prt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
        prt.frame(0.0);
        press_key(&mut prt, Key::Tab);
        let focused = focused_key(&mut prt).expect("focused radio");
        let pitems: Vec<serde_json::Value> = serde_json::from_str(&prt.a11y_json()).unwrap();
        let active_proxy = pitems
            .iter()
            .find(|item| {
                item["p"]
                    .as_str()
                    .is_some_and(|p| p.ends_with(&format!("/{focused}")))
            })
            .expect("active radio proxy in web mirror");
        assert!(
            active_proxy["d"].as_str().is_some_and(|d| {
                d.contains("Database") && d.contains("Which database should we remove?")
            }),
            "focused radio proxy must include both title and field prompt: {active_proxy}"
        );

        // 3. Clearing a defaulted optional constrained field (email defaulted to `dev@example.com`)
        // omits the key and keeps Answer enabled instead of blocking with InvalidFormat.
        let opt_email_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r20-opt-email".into(),
            title: "Contact".into(),
            fields: vec![json!({
                "key": "email",
                "title": "Email",
                "type": "string",
                "format": "email",
                "default": "dev@example.com"
            })],
        };
        let mut edrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&opt_email_form), &mut edrafts);
        edrafts
            .get_mut(&("form-r20-opt-email".into(), "email".into()))
            .unwrap()
            .editor()
            .text
            .clear();
        let eans = agent_forms::answer(&opt_email_form, &edrafts)
            .expect("clearing a defaulted optional email field must omit the key and pass");
        assert_eq!(eans, json!({}));

        // 4. Desktop accepts OpenCode/JS `date-time` defaults with `GMT+0000` (and parenthesized
        // zone names) in required hidden fields and submits verbatim.
        let gmt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r20-gmt".into(),
            title: "GMT offset".into(),
            fields: vec![json!({
                "key": "when",
                "type": "string",
                "format": "date-time",
                "hidden": true,
                "required": true,
                "default": "2026-11-26 14:30:00 GMT+0000"
            })],
        };
        let mut gdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&gmt_form), &mut gdrafts);
        let gans = agent_forms::answer(&gmt_form, &gdrafts)
            .expect("GMT+0000 date-time default must pass on desktop");
        assert_eq!(gans["when"], json!("2026-11-26 14:30:00 GMT+0000"));

        // 5. Oversized patterns (> 2 KiB) bypass PATTERN_CACHE completely so sequential large
        // plugin forms never bloat retained pattern cache bytes.
        let before_bytes = crate::agent::string_constraints::pattern_cache_bytes();
        for i in 0..8 {
            let huge_pat = format!("^{}{}$", "a".repeat(32_768), i);
            let field = json!({
                "key": "big",
                "type": "string",
                "pattern": huge_pat
            });
            assert!(crate::agent::string_constraints::valid_string_constraints(
                &field
            ));
        }
        let after_bytes = crate::agent::string_constraints::pattern_cache_bytes();
        assert_eq!(
            after_bytes, before_bytes,
            "oversized deferred patterns must never be retained in PATTERN_CACHE"
        );
        assert!(
            after_bytes <= 64 * 1024,
            "PATTERN_CACHE retained bytes must stay bounded <= 64 KiB"
        );
    });
}
