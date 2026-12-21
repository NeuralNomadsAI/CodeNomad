use super::{find_node, has_state, render_form, state_with_form, tap};
use crate::{agent_api::Form, agent_forms};
use rune::{Env, Runtime};
use serde_json::{Value, json};

#[test]
fn round32_optional_bad_pattern_zero_backref_reduced_iso_external_copy_key_cap_and_preserved_promotion()
 {
    crate::strings::with_locale("en", || {
        // 1. Optional free-text field with uncompilable `pattern: "["` stays omittable after
        // typing and deleting back to blank.
        let bad_pat_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r32-bad-pat".into(),
            title: "Bad pattern optional".into(),
            fields: vec![json!({
                "key": "note",
                "title": "Note",
                "type": "string",
                "required": false,
                "pattern": "["
            })],
        };
        let (state, _rx) = state_with_form(bad_pat_form.clone());
        let mut rt = Runtime::new(state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(
            !has_state(
                find_node(&rt.accessibility_json(), "answer-question").unwrap(),
                "disabled"
            ),
            "untouched optional field with uncompilable pattern must be omittable"
        );
        let (x, y) = rt.find("field-note").expect("note input rendered");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text("a".into()),
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
        assert!(
            has_state(
                find_node(&rt.accessibility_json(), "answer-question").unwrap(),
                "disabled"
            ),
            "non-empty input under uncompilable pattern must disable Answer"
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Backspace,
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
        assert!(
            !has_state(
                find_node(&rt.accessibility_json(), "answer-question").unwrap(),
                "disabled"
            ),
            "deleting back to blank on optional field with uncompilable pattern must re-enable Answer"
        );
        assert_eq!(
            agent_forms::answer(&bad_pat_form, &rt.state.agent.as_ref().unwrap().drafts)
                .expect("blank optional field with uncompilable pattern must omit"),
            json!({})
        );

        // 2. Zero-count repeats must resolve escape/backref semantics before folding:
        // `^\k<a>{0}$` without named captures matches `"k<a"` in JS (deferred to OpenCode),
        // `^(?<a>x)\k<a>{0}$` matches `"x"`, and `^\k<missing>{0}(?<a>x)$` is invalid syntax.
        let k_zero_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r32-k-zero".into(),
            title: "Zero-repeat escape".into(),
            fields: vec![json!({
                "key": "opt",
                "title": "Option",
                "type": "string",
                "required": true,
                "options": [{"value": "k<a", "label": "k<a"}],
                "pattern": r"^\k<a>{0}$"
            })],
        };
        assert!(
            agent_forms::supported(&k_zero_form),
            "required closed field with option `k<a` and pattern `^\\k<a>{{0}}$` must be answerable"
        );
        let (k_state, _krx) = state_with_form(k_zero_form.clone());
        let mut k_drafts = k_state.agent.unwrap().drafts;
        k_drafts
            .get_mut(&("form-r32-k-zero".into(), "opt".into()))
            .unwrap()
            .choose_option("k<a");
        assert_eq!(
            agent_forms::answer(&k_zero_form, &k_drafts).unwrap(),
            json!({ "opt": "k<a" })
        );
        let k_named_field = json!({
            "key": "opt",
            "type": "string",
            "required": true,
            "pattern": r"^(?<a>x)\k<a>{0}$"
        });
        let mut d_ok = agent_forms::Draft::default();
        d_ok.edit = rune::edit::TextEdit::new("x");
        assert_eq!(
            agent_forms::value(&k_named_field, &d_ok).unwrap(),
            Some(json!("x"))
        );
        let mut d_bad = agent_forms::Draft::default();
        d_bad.edit = rune::edit::TextEdit::new("xx");
        assert!(agent_forms::value(&k_named_field, &d_bad).is_err());
        let k_missing_field = json!({
            "key": "opt",
            "type": "string",
            "required": true,
            "pattern": r"^\k<missing>{0}(?<a>x)$"
        });
        assert!(agent_forms::value(&k_missing_field, &d_ok).is_err());
        let backref_90_field = json!({
            "key": "opt",
            "type": "string",
            "required": true,
            "pattern": r"^\90{0}$"
        });
        let mut d_nine = agent_forms::Draft::default();
        d_nine.edit = rune::edit::TextEdit::new("9");
        assert_eq!(
            agent_forms::value(&backref_90_field, &d_nine).unwrap(),
            Some(json!("9"))
        );

        // 3. Reduced-precision ISO date-times (`2026-11T14:30Z`, `2026T14:30Z`) must validate
        // instead of blocking hidden defaults; invalid months/hours still fail.
        for valid in ["2026-11T14:30Z", "2026T14:30Z", "2026-11T14:30:00+01:00"] {
            let dt_form = Form {
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form-r32-iso".into(),
                title: "Reduced ISO".into(),
                fields: vec![json!({
                    "key": "when",
                    "title": "When",
                    "type": "string",
                    "format": "date-time",
                    "required": true,
                    "hidden": true,
                    "default": valid
                })],
            };
            let (dt_state, _drx) = state_with_form(dt_form.clone());
            assert_eq!(
                agent_forms::answer(&dt_form, &dt_state.agent.as_ref().unwrap().drafts)
                    .unwrap_or_else(|e| panic!("expected `{valid}` to validate, got {e:?}")),
                json!({ "when": valid })
            );
        }
        let invalid_dt_field = json!({
            "key": "when",
            "type": "string",
            "format": "date-time",
            "required": true
        });
        for invalid in ["2026-13T14:30Z", "2026-11T25:00Z"] {
            let mut d = agent_forms::Draft::default();
            d.edit = rune::edit::TextEdit::new(invalid);
            assert!(
                agent_forms::value(&invalid_dt_field, &d).is_err(),
                "invalid reduced ISO `{invalid}` must still be rejected"
            );
        }

        // 4. External URL with query brackets (`https://example.com/auth?scopes[]=basic`) is
        // refused by Rune's launcher: omit the broken Open button, offer Copy link fallback, and
        // allow acknowledgement + submission.
        let bracket_url = "https://example.com/auth?scopes[]=basic";
        let ext_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r32-ext".into(),
            title: "External auth".into(),
            fields: vec![json!({
                "key": "auth",
                "title": "Sign in",
                "type": "external",
                "url": bracket_url
            })],
        };
        assert!(agent_forms::supported(&ext_form));
        assert!(!agent_forms::external_url_launchable(bracket_url));
        let (ext_state, _erx) = state_with_form(ext_form.clone());
        let mut ext_rt = Runtime::new(ext_state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        let clipboard = rune::clipboard::memory();
        ext_rt.use_clipboard(&clipboard);
        ext_rt.frame(0.0);
        assert!(
            ext_rt
                .find(&agent_forms::external_link_key("auth"))
                .is_none(),
            "unlaunchable HTTP(S) external URL must not render a guaranteed-to-fail Open button"
        );
        let copy_key = agent_forms::external_copy_key("auth");
        let (cx, cy) = ext_rt
            .find(&copy_key)
            .expect("unlaunchable external URL must render Copy link fallback");
        ext_rt.pointer_down(cx, cy);
        ext_rt.pointer_up(cx, cy);
        ext_rt.frame(0.0);
        assert_eq!(
            clipboard.text().as_ref().map(|v| v.as_str()),
            Some(bracket_url),
            "Copy link fallback must copy the exact external URL"
        );
        let (ax, ay) = ext_rt
            .find(&agent_forms::external_ack_key("auth"))
            .expect("external acknowledgement checkbox rendered");
        ext_rt.pointer_down(ax, ay);
        ext_rt.pointer_up(ax, ay);
        ext_rt.frame(0.0);
        assert_eq!(
            agent_forms::answer(&ext_form, &ext_rt.state.agent.as_ref().unwrap().drafts).unwrap(),
            json!({ "auth": true })
        );

        // 6. Oversized multiline Key::Text is bounded in on_input_key before entering TextEdit.
        let cap_form = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r32-key-cap".into(),
            title: "Key cap".into(),
            fields: vec![json!({
                "key": "body",
                "title": "Body",
                "type": "string"
            })],
        };
        let (cap_state, _crx) = state_with_form(cap_form);
        let mut cap_rt = Runtime::new(cap_state, render_form, (420.0, 620.0), Env::new(false, 1.0));
        cap_rt.frame(0.0);
        let (bx, by) = cap_rt.find("field-body").expect("body input rendered");
        cap_rt.pointer_down(bx, by);
        cap_rt.pointer_up(bx, by);
        cap_rt.frame(0.0);
        cap_rt.key(rune::KeyEvent {
            key: rune::Key::Text("a\n".repeat(25_000)),
            mods: rune::Mods::default(),
        });
        cap_rt.frame(0.0);
        let body_edit = &cap_rt
            .state
            .agent
            .as_ref()
            .unwrap()
            .drafts
            .get(&("form-r32-key-cap".into(), "body".into()))
            .unwrap()
            .edit;
        assert_eq!(
            body_edit.text.encode_utf16().count(),
            rune_theme_codenomad::form_controls::MAX_FORM_EDITOR_UTF16
        );
        assert_eq!(
            body_edit.history_len().0,
            1,
            "pre-editor key cap must keep a single bounded undo step"
        );

        // 7. Promoting a preserved custom multiselect value (`"a,b"`, count 2) to a declared
        // option on refresh must retag the existing ordered entries in place and preserve count.
        let ms_v1 = Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: "form-r32-ms-promo".into(),
            title: "Preserved promotion".into(),
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "required": true,
                "custom": true,
                "minItems": 3,
                "options": [{"value": "x", "label": "X"}],
                "default": ["x", "a,b", "a,b"]
            })],
        };
        let mut ms_drafts = agent_forms::Drafts::default();
        agent_forms::seed(std::slice::from_ref(&ms_v1), &mut ms_drafts);
        assert_eq!(
            agent_forms::answer(&ms_v1, &ms_drafts).unwrap(),
            json!({ "tags": ["x", "a,b", "a,b"] })
        );
        let ms_v2 = Form {
            fields: vec![json!({
                "key": "tags",
                "title": "Tags",
                "type": "multiselect",
                "required": true,
                "custom": true,
                "minItems": 3,
                "options": [
                    {"value": "x", "label": "X"},
                    {"value": "a,b", "label": "A,B"}
                ],
                "default": ["x", "a,b", "a,b"]
            })],
            ..ms_v1
        };
        agent_forms::seed(std::slice::from_ref(&ms_v2), &mut ms_drafts);
        assert_eq!(
            agent_forms::answer(&ms_v2, &ms_drafts)
                .expect("promoting preserved custom value must preserve multiplicity and satisfy minItems: 3"),
            json!({ "tags": ["x", "a,b", "a,b"] })
        );
    });
}

fn single_field_form(field: Value) -> Form {
    Form {
        id: "frm_input".into(),
        title: "Input".into(),
        fields: vec![field],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: Default::default(),
    }
}

#[test]
fn form_input_refresh_preserves_uncommitted_custom_order_and_duplicates() {
    let mut form = single_field_form(json!({
        "key": "tags", "type": "multiselect", "options": [], "custom": true
    }));
    let mut drafts = agent_forms::Drafts::new();
    agent_forms::seed(std::slice::from_ref(&form), &mut drafts);
    let d = drafts.get_mut(&(form.id.clone(), "tags".into())).unwrap();
    d.custom_editor().insert("qa,prod,prod");
    let expected = json!({"tags": ["qa", "prod", "prod"]});
    assert_eq!(agent_forms::answer(&form, &drafts).unwrap(), expected);
    form.fields[0]["options"] = json!([{"value": "prod", "label": "Production"}]);
    agent_forms::seed(std::slice::from_ref(&form), &mut drafts);
    assert_eq!(agent_forms::answer(&form, &drafts).unwrap(), expected);
}

#[test]
fn form_input_revealing_declared_choices_preserves_default_multiplicity() {
    let mut form = single_field_form(json!({
        "key": "tags", "type": "multiselect", "hidden": true, "minItems": 2,
        "options": [{"value": "x", "label": "X"}], "default": ["x", "x"]
    }));
    let mut drafts = agent_forms::Drafts::new();
    for hidden in [true, false] {
        form.fields[0]["hidden"] = json!(hidden);
        agent_forms::seed(std::slice::from_ref(&form), &mut drafts);
        assert_eq!(
            agent_forms::answer(&form, &drafts),
            Ok(json!({"tags": ["x", "x"]})),
            "hidden={hidden}"
        );
    }
}

#[test]
fn form_input_identical_refresh_keeps_rejected_hidden_answer_invalid() {
    let form = single_field_form(json!({
        "key": "code", "type": "string", "hidden": true, "required": true,
        "pattern": "^a{257}$", "default": "x"
    }));
    let (mut state, rx) = state_with_form(form.clone());
    let ui = state.agent.as_mut().unwrap();
    ui.answer_form(&form.id);
    let super::super::PendingJob::Act(_, generation) = rx.try_recv().unwrap() else {
        panic!("expected form submission");
    };
    ui.handle_act_form_outcome(
        crate::agent_api::FormReplyOutcome::ValidationRejected(Some(
            "Form field does not match pattern: code".into(),
        )),
        generation,
        true,
    );
    let snapshot = crate::agent_api::FormsSnapshot::complete(vec![form.clone()]);
    ui.handle_act_form_snapshot(Some(snapshot.clone()), None, generation);
    assert!(agent_forms::answer(&form, &ui.drafts).is_err());
    ui.apply_forms(Some(snapshot), None);
    assert!(agent_forms::answer(&form, &ui.drafts).is_err());
}

#[test]
fn form_input_invalid_optional_radio_can_be_omitted() {
    let form = single_field_form(json!({
        "key": "choice", "type": "string", "minLength": 2, "default": "x",
        "options": [{"value": "x", "label": "X"}]
    }));
    let (state, rx) = state_with_form(form);
    let mut rt = Runtime::new(state, render_form, (420.0, 520.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    if has_state(find_node(&tree, "answer-question").unwrap(), "disabled") {
        tap(&mut rt, &agent_forms::clear_option_key("choice"));
    }
    tap(&mut rt, "answer-question");
    let super::super::PendingJob::Act(crate::agent_api::Action::Answer(_, answer, _, _, _), _) =
        rx.try_recv().unwrap()
    else {
        panic!("expected form submission");
    };
    assert_eq!(answer, json!({}));
}

#[test]
fn form_input_required_pattern_rejects_quantifier_without_atom() {
    let mut form = single_field_form(json!({
        "key": "code", "type": "string", "required": true, "default": "{2}x",
        "pattern": r"\{2\}x"
    }));
    let mut drafts = agent_forms::Drafts::new();
    agent_forms::seed(std::slice::from_ref(&form), &mut drafts);
    assert!(agent_forms::answer(&form, &drafts).is_ok());
    form.fields[0]["pattern"] = json!("{2}x");
    assert!(agent_forms::answer(&form, &drafts).is_err());
}
