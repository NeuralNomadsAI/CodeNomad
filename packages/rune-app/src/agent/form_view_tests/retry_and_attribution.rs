use super::{find_node, has_state, render_form, state_with_form};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn transient_503_keeps_deferred_retryable_unicode_capture_names_extended_iso_years_committed_custom_multiselect_and_reveal_focus_region()
 {
    crate::strings::with_locale("en", || {
        // 1. A transient 503 failure (FormReplyOutcome::Failed) on a deferred field (`^a{257}$`)
        // keeps the unchanged valid answer retryable with Answer enabled.
        let retry_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r24-503".into(),
            title: "Retry".into(),
            fields: vec![json!({
                "key": "code",
                "title": "Code",
                "type": "string",
                "required": true,
                "pattern": "^a{257}$"
            })],
        };
        let (jobs, _) = codenomad_client::bounded(1);
        let (stop, _) = codenomad_client::bounded(1);
        let (results_tx, results) = codenomad_client::bounded(4);
        let (forms_tx, forms_rx) = codenomad_client::bounded(4);
        let mut handle = crate::agent::Handle::test(jobs, stop, results);
        handle.forms = forms_tx;
        let mut ui = crate::agent::Ui::new(handle);
        ui.reading = false;
        ui.known = true;
        ui.mark_pending_known();
        ui.forms_lane.reading = false;
        ui.online = true;
        while forms_rx.try_recv().is_ok() {}
        ui.selected = retry_form.id.clone();
        ui.forms.push(retry_form.clone());
        agent_forms::seed(&ui.forms, &mut ui.drafts);
        ui.drafts
            .get_mut(&("form-r24-503".into(), "code".into()))
            .unwrap()
            .editor()
            .text = "a".repeat(257);
        let mut state = crate::init();
        state.phase = crate::Phase::Ready;
        state.agent = Some(ui);
        let mut rt = Runtime::new(state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|s, _| s.agent.as_mut().unwrap().answer_form("form-r24-503"));
        let g1 = match forms_rx.try_recv() {
            Ok(crate::agent::PendingJob::Act(_, generation)) => generation,
            _ => panic!("expected PendingJob::Act"),
        };
        results_tx
            .try_send(crate::agent::Result::ActForm(
                crate::agent_api::FormReplyOutcome::Failed,
                None,
                Some(crate::agent_api::FormsSnapshot::complete(vec![
                    retry_form.clone(),
                ])),
                g1,
            ))
            .unwrap();
        rt.update(|s, _| {
            s.agent.as_mut().unwrap().poll();
        });
        rt.frame(1.0 / 60.0);
        let after_503 = rt.accessibility_json();
        assert!(
            find_node(&after_503, &agent_forms::field_error_key("code")).is_none(),
            "transient 503 failure must not mark a deferred field invalid"
        );
        assert!(
            !has_state(
                find_node(&after_503, "answer-question").unwrap(),
                "disabled"
            ),
            "transient 503 failure must keep Answer enabled for retry"
        );

        // 2. Unicode ECMAScript capture group names (`^(?<café>abc)$`) are accepted and matched
        // locally, and escaped names defer instead of marking the form unsupported.
        let unicode_cap_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r24-unicode-cap".into(),
            title: "Unicode".into(),
            fields: vec![json!({
                "key": "word",
                "title": "Word",
                "type": "string",
                "required": true,
                "pattern": "^(?<café>abc)$"
            })],
        };
        assert!(agent_forms::supported(&unicode_cap_form));
        let mut budget = crate::agent::string_constraints::MatchBudget::new();
        assert_eq!(
            crate::agent::string_constraints::matches_string_constraints_budgeted(
                &unicode_cap_form.fields[0],
                "abc",
                &mut budget
            ),
            Ok(crate::agent::string_constraints::MatchOutcome::Matched)
        );
        assert_eq!(
            crate::agent::string_constraints::matches_string_constraints_budgeted(
                &unicode_cap_form.fields[0],
                "xyz",
                &mut budget
            ),
            Ok(crate::agent::string_constraints::MatchOutcome::NoMatch)
        );
        let unicode_ref_field = json!({
            "key": "dup",
            "type": "string",
            "required": true,
            "pattern": "^(?<café>[a-z]+)-\\k<café>$"
        });
        assert_eq!(
            crate::agent::string_constraints::matches_string_constraints_budgeted(
                &unicode_ref_field,
                "hi-hi",
                &mut budget
            ),
            Ok(crate::agent::string_constraints::MatchOutcome::Matched)
        );
        assert_eq!(
            crate::agent::string_constraints::matches_string_constraints_budgeted(
                &unicode_ref_field,
                "hi-no",
                &mut budget
            ),
            Ok(crate::agent::string_constraints::MatchOutcome::NoMatch)
        );
        let escaped_cap_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r24-escaped-cap".into(),
            title: "Escaped".into(),
            fields: vec![json!({
                "key": "word",
                "title": "Word",
                "type": "string",
                "required": true,
                "pattern": "^(?<a\\u0062>abc)$"
            })],
        };
        assert!(agent_forms::supported(&escaped_cap_form));

        // 3. Signed 6-digit extended ISO local date-time (`+010000-01-01T00:00`) normalizes to
        // `+010000-01-01T00:00:00.000Z` on desktop just like web, and out-of-range local
        // date-times fail validation rather than sending raw timezone-less strings.
        let utc_clock = |utc_secs: i64| -> Option<(i32, i32, i32, i32, i32, i32)> {
            let days = utc_secs.div_euclid(86_400);
            let sod = utc_secs.rem_euclid(86_400);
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
                "+010000-01-01T00:00",
                utc_clock
            )
            .as_deref(),
            Some("+010000-01-01T00:00:00.000Z")
        );
        assert_eq!(
            crate::agent::string_constraints::normalize_local_date_time_with_clock(
                "-000001-01-01T00:00",
                utc_clock
            )
            .as_deref(),
            Some("-000001-01-01T00:00:00.000Z")
        );
        let oor_dt_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r24-oor-dt".into(),
            title: "Date".into(),
            fields: vec![json!({
                "key": "dt",
                "title": "DT",
                "type": "string",
                "format": "date-time",
                "required": true
            })],
        };
        let mut oor_drafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&oor_dt_form), &mut oor_drafts);
        oor_drafts
            .get_mut(&("form-r24-oor-dt".into(), "dt".into()))
            .unwrap()
            .editor()
            .text = "+275760-09-14T00:00".into();
        assert!(
            agent_forms::answer(&oor_dt_form, &oor_drafts).is_err(),
            "out-of-range local date-time must fail validation instead of sending unnormalized wire value"
        );

        // 4. Typing declared `prod` into Other values, Tabbing out (committing), and replacing
        // custom text with `qa` keeps Production checked and submits `["prod", "qa"]`.
        let commit_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r24-commit".into(),
            title: "Deploy".into(),
            fields: vec![json!({
                "key": "targets",
                "title": "Targets",
                "type": "multiselect",
                "custom": true,
                "options": [{"value": "prod", "label": "Production"}]
            })],
        };
        let (mut mstate, _mrx) = state_with_form(commit_form);
        {
            let a = mstate.agent.as_mut().unwrap();
            let d = a
                .drafts
                .get_mut(&("form-r24-commit".into(), "targets".into()))
                .unwrap();
            d.custom.focused = true;
            d.custom_editor().text = "prod".into();
            a.reconcile_custom_focus();
            // Simulate Tab out (blur).
            a.drafts
                .get_mut(&("form-r24-commit".into(), "targets".into()))
                .unwrap()
                .custom
                .focused = false;
            assert!(a.reconcile_custom_focus());
            // Focus again and replace custom text with `qa`.
            let d = a
                .drafts
                .get_mut(&("form-r24-commit".into(), "targets".into()))
                .unwrap();
            d.custom.focused = true;
            d.custom_editor().text = "qa".into();
        }
        let a = mstate.agent.as_ref().unwrap();
        let mans = agent_forms::answer(&a.forms[0], &a.drafts).unwrap();
        assert_eq!(mans["targets"], json!(["prod", "qa"]));

        // 5. focused_control_key resolves description-reveal buttons for both radio and checkbox
        // options to the form's scroll region so post-layout focus reveal keeps them in view.
        let long_desc = "D".repeat(500);
        let reveal_focus_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r24-reveal-focus".into(),
            title: "Choices".into(),
            fields: vec![
                json!({
                    "key": "env",
                    "title": "Environment",
                    "type": "string",
                    "options": [{"value": "prod", "label": "Prod", "description": long_desc}]
                }),
                json!({
                    "key": "tags",
                    "title": "Tags",
                    "type": "multiselect",
                    "options": [{"value": "api", "label": "API", "description": long_desc}]
                }),
            ],
        };
        let (rf_state, _rfrx) = state_with_form(reveal_focus_form);
        let radio_reveal = agent_forms::option_desc_reveal_key("env", "prod");
        let multi_reveal = agent_forms::option_desc_reveal_key("tags", "api");
        let expected_region = Some("pending-content-form-r24-reveal-focus".to_string());
        assert_eq!(
            crate::agent::focused_control_key(&rf_state, Some(&radio_reveal)),
            Some((radio_reveal, expected_region.clone())),
            "radio option description reveal button must resolve to form scroll region"
        );
        assert_eq!(
            crate::agent::focused_control_key(&rf_state, Some(&multi_reveal)),
            Some((multi_reveal, expected_region)),
            "checkbox option description reveal button must resolve to form scroll region"
        );
    });
}

#[test]
fn exact_validator_field_attribution_rtl_lookbehind_defer_committed_multiselect_order_canonical_local_iso_and_localized_websearch_consent()
 {
    crate::strings::with_locale("en", || {
        // 1. Two deferred fields (`code` and `pattern`) with `^a{257}$`: OpenCode rejecting
        // `Form field does not match pattern: code` must mark ONLY `code` invalid, never `pattern`.
        let two_def_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r25-attr".into(),
            title: "Two deferred".into(),
            fields: vec![
                json!({"key": "code", "title": "Code", "type": "string", "required": true, "pattern": "^a{257}$"}),
                json!({"key": "pattern", "title": "Pattern", "type": "string", "required": true, "pattern": "^a{257}$"}),
            ],
        };
        let (jobs, _) = codenomad_client::bounded(1);
        let (stop, _) = codenomad_client::bounded(1);
        let (results_tx, results) = codenomad_client::bounded(4);
        let (forms_tx, forms_rx) = codenomad_client::bounded(4);
        let mut handle = crate::agent::Handle::test(jobs, stop, results);
        handle.forms = forms_tx;
        let mut ui = crate::agent::Ui::new(handle);
        ui.reading = false;
        ui.known = true;
        ui.mark_pending_known();
        ui.forms_lane.reading = false;
        ui.online = true;
        while forms_rx.try_recv().is_ok() {}
        ui.selected = two_def_form.id.clone();
        ui.forms.push(two_def_form.clone());
        agent_forms::seed(&ui.forms, &mut ui.drafts);
        ui.drafts
            .get_mut(&("form-r25-attr".into(), "code".into()))
            .unwrap()
            .editor()
            .text = "b".into();
        ui.drafts
            .get_mut(&("form-r25-attr".into(), "pattern".into()))
            .unwrap()
            .editor()
            .text = "a".repeat(257);
        let mut state = crate::init();
        state.phase = crate::Phase::Ready;
        state.agent = Some(ui);
        let mut rt = Runtime::new(state, render_form, (420.0, 720.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|s, _| s.agent.as_mut().unwrap().answer_form("form-r25-attr"));
        let g = match forms_rx.try_recv() {
            Ok(crate::agent::PendingJob::Act(_, generation)) => generation,
            _ => panic!("expected PendingJob::Act"),
        };
        results_tx
            .try_send(crate::agent::Result::ActForm(
                crate::agent_api::FormReplyOutcome::ValidationRejected(Some(
                    "{\"error\":\"Form field does not match pattern: code\"}".into(),
                )),
                None,
                Some(crate::agent_api::FormsSnapshot::complete(vec![
                    two_def_form.clone(),
                ])),
                g,
            ))
            .unwrap();
        rt.update(|s, _| {
            s.agent.as_mut().unwrap().poll();
        });
        rt.frame(1.0 / 60.0);
        let after_rej = rt.accessibility_json();
        assert!(
            find_node(&after_rej, &agent_forms::field_error_key("code")).is_some(),
            "rejected field `code` must show a field error"
        );
        assert!(
            find_node(&after_rej, &agent_forms::field_error_key("pattern")).is_none(),
            "unrelated valid field `pattern` must NOT be marked invalid because the sentence contains the word 'pattern'"
        );
        // Fixing `code` immediately re-enables Answer without touching `pattern`.
        rt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .drafts
                .get_mut(&("form-r25-attr".into(), "code".into()))
                .unwrap()
                .editor()
                .text = "a".repeat(257);
        });
        rt.frame(1.0 / 60.0);
        assert!(
            !has_state(
                find_node(&rt.accessibility_json(), "answer-question").unwrap(),
                "disabled"
            ),
            "fixing `code` must re-enable Answer"
        );

        // 2. Capture-bearing lookbehind `^abc(?<=([ab]+)([bc]+))\1$` defers to OpenCode instead
        // of falsely rejecting ECMAScript's valid right-to-left match `"abca"`.
        let rtl_lb_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r25-rtl-lb".into(),
            title: "RTL lookbehind".into(),
            fields: vec![json!({
                "key": "val",
                "title": "Val",
                "type": "string",
                "required": true,
                "pattern": "^abc(?<=([ab]+)([bc]+))\\1$"
            })],
        };
        let mut budget = crate::agent::string_constraints::MatchBudget::new();
        assert_eq!(
            crate::agent::string_constraints::matches_string_constraints_budgeted(
                &rtl_lb_form.fields[0],
                "abca",
                &mut budget
            ),
            Ok(crate::agent::string_constraints::MatchOutcome::Deferred),
            "capture-bearing lookbehind must defer instead of applying wrong forward capture priority"
        );
        let mut lbdrafts = agent_forms::Drafts::new();
        agent_forms::seed(std::slice::from_ref(&rtl_lb_form), &mut lbdrafts);
        lbdrafts
            .get_mut(&("form-r25-rtl-lb".into(), "val".into()))
            .unwrap()
            .editor()
            .text = "abca".into();
        assert_eq!(
            agent_forms::answer(&rtl_lb_form, &lbdrafts).unwrap()["val"],
            json!("abca")
        );

        // 3. Blurring a custom multiselect after typing `qa,prod` preserves exact typed order
        // `["qa", "prod"]` (matching Solid), and multiple promoted declared values (`beta,alpha`)
        // preserve deterministic typed order `["beta", "alpha"]`.
        let order_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r25-order".into(),
            title: "Order".into(),
            fields: vec![json!({
                "key": "targets",
                "title": "Targets",
                "type": "multiselect",
                "custom": true,
                "options": [
                    {"value": "alpha", "label": "Alpha"},
                    {"value": "beta", "label": "Beta"},
                    {"value": "prod", "label": "Production"}
                ]
            })],
        };
        let (mut ostate, _orx) = state_with_form(order_form.clone());
        {
            let a = ostate.agent.as_mut().unwrap();
            let d = a
                .drafts
                .get_mut(&("form-r25-order".into(), "targets".into()))
                .unwrap();
            d.custom.focused = true;
            d.custom_editor().text = "qa,prod".into();
            a.reconcile_custom_focus();
            a.drafts
                .get_mut(&("form-r25-order".into(), "targets".into()))
                .unwrap()
                .custom
                .focused = false;
            assert!(a.reconcile_custom_focus());
        }
        let a = ostate.agent.as_ref().unwrap();
        assert_eq!(
            agent_forms::answer(&a.forms[0], &a.drafts).unwrap()["targets"],
            json!(["qa", "prod"]),
            "blurring `qa,prod` must preserve Solid's exact typed order"
        );
        // Multiple declared values preserve deterministic typed order `["beta", "alpha"]`.
        let (mut ostate2, _orx2) = state_with_form(order_form);
        {
            let a = ostate2.agent.as_mut().unwrap();
            let d = a
                .drafts
                .get_mut(&("form-r25-order".into(), "targets".into()))
                .unwrap();
            d.custom.focused = true;
            d.custom_editor().text = "beta,alpha".into();
            a.reconcile_custom_focus();
            a.drafts
                .get_mut(&("form-r25-order".into(), "targets".into()))
                .unwrap()
                .custom
                .focused = false;
            assert!(a.reconcile_custom_focus());
        }
        let a2 = ostate2.agent.as_ref().unwrap();
        assert_eq!(
            agent_forms::answer(&a2.forms[0], &a2.drafts).unwrap()["targets"],
            json!(["beta", "alpha"]),
            "promoting multiple declared values on blur must preserve deterministic typed order"
        );

        // 4. Unpadded local `2026-2-3T4:30` formats to canonical padded ISO `2026-02-03T04:30:00.000`
        // for Chromium/wasm32 Date parsing so desktop and wasm agree identically.
        assert_eq!(
            crate::agent::string_constraints::canonical_local_date_time_iso("2026-2-3T4:30")
                .as_deref(),
            Some("2026-02-03T04:30:00.000")
        );
        assert_eq!(
            crate::agent::string_constraints::canonical_local_date_time_iso("+010000-01-01T00:00")
                .as_deref(),
            Some("+010000-01-01T00:00:00.000")
        );
    });

    // 5. Native Web Search provider consent form localizes both its heading and its untitled
    // radio-group accessible name in French (`Fournisseur de recherche web`), matching Solid.
    crate::strings::with_locale("fr", || {
        let ws_form = Form {
            tool: None,
            kind: None,
            infer_websearch: true,
            owner: Default::default(),
            id: "form-r25-ws".into(),
            title: "Web Search".into(),
            fields: vec![json!({
                "key": "choice",
                "type": "string",
                "required": true,
                "options": [
                    {"value": "allow", "label": "Allow"},
                    {"value": "choose", "label": "Choose"},
                    {"value": "disable", "label": "Disable"}
                ]
            })],
        };
        let (ws_state, _wsrx) = state_with_form(ws_form);
        let mut wrt = Runtime::new(ws_state, render_form, (420.0, 720.0), Env::new(false, 1.0));
        wrt.frame(0.0);
        let wtree = wrt.accessibility_json();
        let group = find_node(&wtree, &agent_forms::field_group_key("choice")).unwrap();
        assert_eq!(
            group["name"], "Fournisseur de recherche web",
            "recognized Web Search consent form must use localized title as radio-group name"
        );
        assert!(
            wrt.elements().iter().any(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|text| text.contains("Fournisseur de recherche web"))
            }),
            "recognized Web Search consent form must localize its visible heading"
        );
    });
}
