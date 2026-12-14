use super::*;
use crate::{
    Phase, State,
    agent_api::{Form, FormOwner, Model, Permission},
    agent_forms, init, view,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::field_kit;
use serde_json::{Value, json};

fn ready_state() -> State {
    let (jobs, _) = bounded(1);
    let (stop, _) = bounded(1);
    let (_, results) = bounded(1);
    let mut ui = Ui::new(Handle::test(jobs, stop, results));
    ui.reading = false;
    ui.known = true;
    ui.mark_pending_known();
    ui.online = true;
    let mut state = init();
    state.phase = Phase::Ready;
    state.agent = Some(ui);
    state
}

fn render_settled(state: State, size: (f32, f32), dark: bool) -> Runtime<State> {
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || view(s, cx)),
        size,
        Env::new(dark, 1.0),
    );
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt
}

fn find_node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

#[test]
fn permission_dock_renders_structured_header_inset_resources_alert_and_offline_notice() {
    for dark in [false, true] {
        let mut s = ready_state();
        let ui = s.agent.as_mut().unwrap();
        ui.error = true;
        ui.selected = "perm-1".into();
        ui.permissions.push(Permission {
            tool: None,
            diff: None,
            id: "perm-1".into(),
            session_id: String::new(),
            action: "edit".into(),
            resources: vec![
                "packages/rune-app/src/agent/view.rs".into(),
                "packages/rune-app/src/agent/form_view.rs".into(),
            ],
            message: "Apply visual parity update to interruption dock".into(),
            supported: true,
            can_save: true,
        });
        ui.reasons.insert("perm-1".into(), TextEdit::new(""));

        let rt = render_settled(s, (390.0, 740.0), dark);
        let tree = rt.accessibility_json();

        let err = find_node(&tree, "agent-error").expect("agent-error node");
        assert_eq!(err["role"], "alert");

        let eyebrow = find_node(&tree, "form-eyebrow").expect("permission header eyebrow");
        assert_eq!(eyebrow["name"], "Permission");
        let title = find_node(&tree, "form-title").expect("permission header title");
        assert_eq!(title["name"], "edit");

        let elements = rt.elements();
        let resources = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("permission-resources"))
            .expect("permission-resources inset card");
        assert!(
            resources.rect[2] > 0.0
                && resources.rect[3] > 0.0
                && resources.fill.a > 0.0
                && resources.fill != field_kit(dark).c.bg_base,
            "permission resources must sit on a visible inset surface distinct from surface-field (dark={dark}): rect={:?} fill={:?}",
            resources.rect,
            resources.fill
        );

        let reason = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("reason-perm-1"))
            .expect("reason textarea");
        assert_eq!(reason.fill, field_kit(dark).c.bg_base);
        assert!(find_node(&tree, "permission-unsupported").is_none());
        assert!(find_node(&tree, "pending-offline-status").is_none());
    }

    // Unsupported/bounded permission disables approvals, keeps Reject active, and emits no fake failure alert.
    let mut unsupported = ready_state();
    let ui = unsupported.agent.as_mut().unwrap();
    ui.selected = "perm-unsupported".into();
    ui.permissions.push(Permission {
        tool: None,
        diff: None,
        id: "perm-unsupported".into(),
        session_id: String::new(),
        action: String::new(),
        resources: vec![],
        message: String::new(),
        supported: false,
        can_save: true,
    });
    ui.reasons
        .insert("perm-unsupported".into(), TextEdit::new(""));
    let rt = render_settled(unsupported, (390.0, 740.0), true);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, "permission-unsupported").is_none());
    assert_eq!(
        find_node(&tree, "form-eyebrow").expect("empty-action permission eyebrow")["name"],
        "Permission"
    );
    assert!(find_node(&tree, "form-title").is_none());
    for key in ["allow_once", "allow_always"] {
        assert!(
            has_state(find_node(&tree, key).expect(key), "disabled"),
            "{key} must be disabled for unsupported permission"
        );
    }
    assert!(
        !has_state(find_node(&tree, "reject").expect("reject"), "disabled"),
        "reject must remain enabled for unsupported/bounded permission"
    );

    // Offline state after initial connection exposes a polite status notice while locking reply buttons;
    // before initial connection (`known == false`), no premature "Reconnecting" status appears.
    let mut preconnect = ready_state();
    let ui = preconnect.agent.as_mut().unwrap();
    ui.known = false;
    ui.online = false;
    ui.selected = "perm-pre".into();
    ui.permissions.push(Permission {
        tool: None,
        diff: None,
        id: "perm-pre".into(),
        session_id: String::new(),
        action: "read".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        can_save: true,
    });
    ui.reasons.insert("perm-pre".into(), TextEdit::new(""));
    let rt_pre = render_settled(preconnect, (390.0, 740.0), false);
    assert!(find_node(&rt_pre.accessibility_json(), "pending-offline-status").is_none());

    let mut offline = ready_state();
    let ui = offline.agent.as_mut().unwrap();
    ui.online = false;
    ui.selected = "perm-offline".into();
    ui.permissions.push(Permission {
        tool: None,
        diff: None,
        id: "perm-offline".into(),
        session_id: String::new(),
        action: "read".into(),
        resources: vec!["README.md".into()],
        message: String::new(),
        supported: true,
        can_save: true,
    });
    ui.reasons.insert("perm-offline".into(), TextEdit::new(""));
    let rt = render_settled(offline, (390.0, 740.0), false);
    let tree = rt.accessibility_json();
    let status = find_node(&tree, "pending-offline-status").expect("offline status notice");
    assert_eq!(status["role"], "status");
    assert_eq!(status["name"], "Reconnecting");
    assert!(has_state(
        find_node(&tree, "allow_once").unwrap(),
        "disabled"
    ));
}

#[test]
fn multi_request_navigation_uses_compact_icon_buttons_and_updates_polite_position() {
    let mut s = ready_state();
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-a".into();
    for (id, action) in [("perm-a", "read"), ("perm-b", "edit")] {
        ui.permissions.push(Permission {
            tool: None,
            diff: None,
            id: id.into(),
            session_id: String::new(),
            action: action.into(),
            resources: vec![format!("/repo/{id}.rs")],
            message: String::new(),
            supported: true,
            can_save: true,
        });
        ui.reasons.insert(id.into(), TextEdit::new(""));
    }

    let mut rt = render_settled(s, (390.0, 740.0), true);
    let elements = rt.elements();
    let prev = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("pending-prev"))
        .expect("pending-prev");
    let next = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("pending-next"))
        .expect("pending-next");
    let pos = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("pending-position"))
        .expect("pending-position");
    assert!(
        prev.rect[2] <= 36.0
            && prev.rect[3] <= 36.0
            && next.rect[2] <= 36.0
            && next.rect[3] <= 36.0,
        "pending prev/next must be compact icon buttons: prev={:?} next={:?}",
        prev.rect,
        next.rect
    );
    assert!(
        (prev.rect[1] - next.rect[1]).abs() <= 4.0
            && prev.rect[0] < pos.rect[0]
            && pos.rect[0] < next.rect[0],
        "pending navigation must stay single-row at 390px: prev={:?} pos={:?} next={:?}",
        prev.rect,
        pos.rect,
        next.rect
    );

    let tree = rt.accessibility_json();
    let prev_node = find_node(&tree, "pending-prev").unwrap();
    let next_node = find_node(&tree, "pending-next").unwrap();
    let pos_node = find_node(&tree, "pending-position").unwrap();
    assert_eq!(prev_node["name"], "Previous request");
    assert_eq!(next_node["name"], "Next request");
    assert!(has_state(prev_node, "disabled"));
    assert!(!has_state(next_node, "disabled"));
    assert_eq!(pos_node["role"], "status");
    assert_eq!(pos_node["name"], "1 / 2");

    let (nx, ny) = rt.find("pending-next").unwrap();
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    for _ in 0..6 {
        rt.frame(0.02);
    }
    assert_eq!(rt.state.agent.as_ref().unwrap().selected, "perm-b");
    let tree2 = rt.accessibility_json();
    assert!(!has_state(
        find_node(&tree2, "pending-prev").unwrap(),
        "disabled"
    ));
    assert!(has_state(
        find_node(&tree2, "pending-next").unwrap(),
        "disabled"
    ));
    assert_eq!(
        find_node(&tree2, "pending-position").unwrap()["name"],
        "2 / 2"
    );
}

#[test]
fn global_form_uses_project_request_eyebrow_and_model_picker_highlights_active_model() {
    let mut s = ready_state();
    let ui = s.agent.as_mut().unwrap();
    ui.picker = true;
    ui.models = vec![
        Model {
            reference: json!("m-1"),
            label: "Model Alpha".into(),
            included: true,
            limit: None,
        },
        Model {
            reference: json!("m-2"),
            label: "Model Beta".into(),
            included: true,
            limit: None,
        },
    ];
    ui.current = Some(json!("m-2"));
    ui.selected = "form-global".into();
    ui.forms.push(Form {
        tool: None,
        infer_websearch: false,
        owner: FormOwner::Global(None),
        id: "form-global".into(),
        title: "Authenticate provider".into(),
        fields: vec![json!({
            "key": "token",
            "type": "string",
            "title": "API key",
            "required": true
        })],
    });
    agent_forms::seed(&ui.forms, &mut ui.drafts);

    let rt = render_settled(s, (420.0, 760.0), true);
    let tree = rt.accessibility_json();
    assert_eq!(
        find_node(&tree, "form-eyebrow").unwrap()["name"],
        "Project request"
    );
    assert!(has_state(
        find_node(&tree, "composer-model-selector").unwrap(),
        "expanded"
    ));

    assert_eq!(
        find_node(&tree, "model-\"m-1\"").expect("model-1 node")["role"],
        "list-box-option"
    );
    assert_eq!(
        find_node(&tree, "model-\"m-2\"").expect("model-2 node")["role"],
        "list-box-option"
    );
    let elements = rt.elements();
    let alpha = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("model-\"m-1\""))
        .expect("model-1 row");
    let beta = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("model-\"m-2\""))
        .expect("model-2 row");
    assert!(
        beta.fill != alpha.fill && beta.fill.a > 0.0,
        "selected model row must be visually highlighted: alpha={:?} beta={:?}",
        alpha.fill,
        beta.fill
    );
}

#[test]
fn question_dock_header_hierarchy_actions_and_transcript_visibility() {
    let mut s = ready_state();
    s.chat_title = "Vérification question".into();
    let row = crate::history::decode_message(&json!({
        "id": "msg-q",
        "type": "assistant",
        "content": [
            {
                "type": "tool",
                "name": "question",
                "id": "call-q-running",
                "state": {
                    "status": "running",
                    "input": {
                        "questions": [{
                            "header": "Couleur",
                            "question": "Quelle couleur ?",
                            "options": [{"label": "Bleu"}]
                        }]
                    }
                }
            },
            {
                "type": "tool",
                "name": "question",
                "id": "call-q-done",
                "state": {
                    "status": "completed",
                    "input": {
                        "questions": [{
                            "header": "Done",
                            "question": "Finished?",
                            "options": [{"label": "Yes"}]
                        }]
                    },
                    "metadata": {"answers": [["Yes"]]}
                }
            }
        ]
    }))
    .expect("decode question row");
    s.messages.push(row.into());
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "form-question-dock".into();
    ui.forms.push(Form {
        tool: Some(crate::agent_api::ToolSource {
            message: "msg-q".into(),
            call: "call-q-running".into(),
        }),
        infer_websearch: false,
        owner: FormOwner::Session,
        id: "form-question-dock".into(),
        title: "Questions".into(),
        fields: vec![
            json!({
                "key": "color",
                "type": "string",
                "title": "Couleur",
                "description": "Quelle couleur ?",
                "required": false,
                "allowCustom": true,
                "options": [
                    {"value": "Bleu", "label": "Bleu"},
                    {"value": "Vert", "label": "Vert"}
                ]
            }),
            json!({
                "key": "fruits",
                "type": "multiselect",
                "title": "Fruits",
                "description": "Quels fruits ?",
                "required": false,
                "allowCustom": true,
                "options": [
                    {"value": "Pomme", "label": "Pomme"},
                    {"value": "Poire", "label": "Poire"}
                ]
            }),
        ],
    });
    agent_forms::seed(&ui.forms, &mut ui.drafts);

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("fr", || view(s, cx)),
        (640.0, 800.0),
        Env::new(true, 1.0),
    );
    for _ in 0..20 {
        rt.frame(0.02);
    }

    let tree = rt.accessibility_json();
    // Dock header banner shows "À vous de répondre" + session title + collapse toggle.
    assert_eq!(
        find_node(&tree, "pending-heading").expect("pending-heading")["name"],
        "À vous de répondre"
    );
    assert_eq!(
        find_node(&tree, "pending-session-title").expect("pending-session-title")["name"],
        "Vérification question"
    );
    let toggle = find_node(&tree, "pending-toggle").expect("pending-toggle");
    assert_eq!(toggle["role"], "button");
    assert!(has_state(toggle, "expanded"));

    // No optional radio "Effacer" button.
    assert!(
        find_node(&tree, &agent_forms::clear_option_key("color")).is_none(),
        "optional radio question must not render a Clear / Effacer button"
    );

    // Right-aligned buttons: "Annuler" on the left of "Envoyer".
    let cancel_node = find_node(&tree, "cancel-question").expect("cancel-question");
    let submit_node = find_node(&tree, "answer-question").expect("answer-question");
    assert_eq!(cancel_node["name"], "Annuler");
    assert_eq!(submit_node["name"], "Envoyer");

    let elements = rt.elements();
    let cancel_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("cancel-question"))
        .expect("cancel element");
    let submit_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("answer-question"))
        .expect("submit element");
    let actions_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("pending-actions"))
        .expect("actions row");
    assert!(
        submit_el.fill.a > 0.99
            && submit_el.fill.b > 0.4
            && submit_el.fill.b > submit_el.fill.r * 4.0
            && submit_el.fill.b > submit_el.fill.g * 2.0,
        "Submit button must use vivid primary accent blue fill (not grey): {:?}",
        submit_el.fill
    );
    let header_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("pending-heading"))
        .expect("pending-heading");
    let dock_header_el = elements
        .iter()
        .find(|el| {
            el.fill.a > 0.9
                && el.rect[0] <= header_el.rect[0]
                && el.rect[1] <= header_el.rect[1]
                && el.rect[0] + el.rect[2] >= header_el.rect[0] + header_el.rect[2]
                && el.rect[1] + el.rect[3] >= header_el.rect[1] + header_el.rect[3]
                && el.rect[3] < 80.0
        })
        .expect("interruption dock header container");
    assert!(
        dock_header_el.fill.b < 0.06,
        "interruption dock header must use dark neutral sRGB mix, not saturated linear blue: {:?}",
        dock_header_el.fill
    );
    assert!(
        cancel_el.rect[0] < submit_el.rect[0],
        "Cancel must appear to the left of Submit: cancel={:?} submit={:?}",
        cancel_el.rect,
        submit_el.rect
    );
    assert!(
        cancel_el.rect[0] > actions_el.rect[0] + actions_el.rect[2] * 0.4,
        "Action buttons must be right-aligned: cancel={:?} actions={:?}",
        cancel_el.rect,
        actions_el.rect
    );

    // Both running and completed `question` tool rows follow normal transcript visibility.
    assert!(
        find_node(
            &tree,
            &crate::chat::tools::tool_key("msg-q", "call-q-running")
        )
        .is_some(),
        "running question tool must follow normal transcript visibility"
    );
    assert!(
        find_node(&tree, &crate::chat::tools::tool_key("msg-q", "call-q-done")).is_some(),
        "completed question tool must stay visible in transcript"
    );

    // Collapsing the dock header hides the form body and keeps the header banner visible.
    let (tx, ty) = rt.find("pending-toggle").expect("pending-toggle point");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    assert!(rt.state.agent.as_ref().unwrap().dock_collapsed);
    let collapsed_tree = rt.accessibility_json();
    assert!(find_node(&collapsed_tree, "pending-header").is_some());
    assert!(find_node(&collapsed_tree, "pending-fields").is_none());
    assert!(find_node(&collapsed_tree, "pending-actions").is_none());
}

#[test]
fn streaming_session_with_pending_question_requests_agents_and_displays_build() {
    let mut s = ready_state();
    s.phase = Phase::Streaming;
    // Empty models catalog: agent catalog fetch remains independent of models.
    let (full_tx, _full_rx) = bounded(1);
    full_tx
        .try_send(CatalogJob::Models("/project".into(), 0))
        .expect("fill channel");
    let ui = s.agent.as_mut().unwrap();
    ui.handle.catalog = full_tx;
    ui.catalog_directory = Some("/project".into());
    ui.models.clear();
    ui.selected = "form-streaming-question".into();
    ui.forms.push(Form {
        tool: None,
        infer_websearch: false,
        owner: FormOwner::Session,
        id: "form-streaming-question".into(),
        title: "Question".into(),
        fields: vec![json!({
            "key": "choice",
            "type": "string",
            "title": "Pick one",
            "required": true,
            "options": [{"value": "A", "label": "A"}]
        })],
    });
    agent_forms::seed(&ui.forms, &mut ui.drafts);

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("fr", || view(s, cx)),
        (960.0, 760.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(crate::poll);
    // While the catalog channel is full, request_agents_once must NOT poison agents_eager_key.
    rt.frame(0.02);
    assert!(
        !rt.state.agent.as_ref().unwrap().agents_reading,
        "failed enqueue must not mark agents_reading"
    );

    // Once channel capacity is available, the next poll enqueues Agents even with empty models.
    let (catalog_tx, catalog_rx) = bounded(4);
    let (results_tx, results_rx) = bounded(4);
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.handle.catalog = catalog_tx;
        ui.handle.results = results_rx;
    });
    rt.frame(0.04);

    assert!(
        matches!(catalog_rx.try_recv(), Ok(CatalogJob::Agents(dir, _)) if dir == "/project"),
        "returning to a Streaming session with a pending question and empty models must request agents"
    );
    assert!(
        rt.state.agent.as_ref().unwrap().agents_reading,
        "agents_reading must be marked in-flight"
    );

    // Transient fetch failure triggers a bounded deferred retry after the backoff window.
    let generation = rt.state.agent.as_ref().unwrap().catalog_generation;
    results_tx
        .try_send(Result::AgentCatalog(None, "/project".into(), generation))
        .expect("send transient failure");
    rt.frame(0.06);
    assert!(
        catalog_rx.try_recv().is_err(),
        "transient failure must wait for retry backoff before re-requesting"
    );
    rt.frame(2.0);
    assert!(
        matches!(catalog_rx.try_recv(), Ok(CatalogJob::Agents(dir, _)) if dir == "/project"),
        "deferred retry must re-request agents after backoff"
    );

    results_tx
        .try_send(Result::AgentCatalog(
            Some(vec![codenomad_client::prompt_catalogue::Named {
                id: "build".into(),
                name: "Build".into(),
                description: String::new(),
                primary: true,
                model: None,
            }]),
            "/project".into(),
            generation,
        ))
        .expect("send recovered agent catalog");
    rt.frame(2.02);
    let tree = rt.accessibility_json();
    let agent_btn = find_node(&tree, "composer-agent-selector").expect("composer-agent-selector");
    let label = agent_btn["name"].as_str().unwrap_or_default();
    assert!(
        label.contains("Build") && !label.contains("Aucun"),
        "composer agent selector must display Build (not Aucun): {label}"
    );
}

#[test]
fn permission_dock_button_order_labels_primary_style_and_reject_reason_cap() {
    for (loc, expected) in [
        ("en", ("Deny", "Always Allow", "Allow Once")),
        (
            "fr",
            ("Refuser", "Toujours autoriser", "Autoriser une fois"),
        ),
    ] {
        let mut s = ready_state();
        let ui = s.agent.as_mut().unwrap();
        ui.selected = "perm-order".into();
        ui.permissions.push(Permission {
            tool: None,
            diff: None,
            id: "perm-order".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec!["cargo test".into()],
            message: String::new(),
            supported: true,
            can_save: true,
        });
        ui.reasons.insert("perm-order".into(), TextEdit::new(""));

        let view_fn: fn(&State, &mut rune::Cx<State>) -> rune::El = if loc == "fr" {
            |s, cx| crate::strings::with_locale("fr", || view(s, cx))
        } else {
            |s, cx| crate::strings::with_locale("en", || view(s, cx))
        };
        let mut rt = Runtime::new(s, view_fn, (640.0, 720.0), Env::new(true, 1.0));
        rt.frame(0.016);
        rt.frame(0.016);
        let tree = rt.accessibility_json();

        let reject_node = find_node(&tree, "reject").expect("reject button");
        let always_node = find_node(&tree, "allow_always").expect("allow_always button");
        let once_node = find_node(&tree, "allow_once").expect("allow_once button");
        assert_eq!(reject_node["name"], expected.0);
        assert_eq!(always_node["name"], expected.1);
        assert_eq!(once_node["name"], expected.2);

        let elements = rt.elements();
        let rect_of = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
        };
        let reject_el = rect_of("reject");
        let always_el = rect_of("allow_always");
        let once_el = rect_of("allow_once");
        assert!(
            reject_el.rect[0] < always_el.rect[0] && always_el.rect[0] < once_el.rect[0],
            "button order must be Deny · Always Allow · Allow Once (locale={loc}): reject={:?}, always={:?}, once={:?}",
            reject_el.rect,
            always_el.rect,
            once_el.rect
        );
        assert_ne!(
            once_el.fill, reject_el.fill,
            "Allow Once must use primary accent fill distinct from secondary Deny"
        );
        assert_eq!(
            reject_el.fill, always_el.fill,
            "Deny and Always Allow must share secondary button styling"
        );

        let reason_node = find_node(&tree, "reason-perm-order").expect("reason textarea");
        let reason_input = find_node(reason_node, "input").expect("reason inner text input");
        let expected_placeholder = crate::strings::with_locale(loc, || {
            crate::strings::t("permissionApproval.rejectReason.placeholder")
        });
        assert_eq!(reason_input["name"], expected_placeholder);

        // Verify 4096 UTF-16 code-unit cap on reject reason textarea.
        let reason_rect = rect_of("reason-perm-order").rect;
        let rx = reason_rect[0] + reason_rect[2] * 0.5;
        let ry = reason_rect[1] + reason_rect[3] * 0.5;
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(0.016);
        let oversized = "a".repeat(4_150);
        rt.paste(&oversized);
        rt.frame(0.016);
        let value = rt
            .state
            .agent
            .as_ref()
            .unwrap()
            .reasons
            .get("perm-order")
            .unwrap()
            .text
            .clone();
        assert_eq!(
            value.encode_utf16().count(),
            4_096,
            "reject reason input must clamp at 4096 UTF-16 code units"
        );
    }
}

#[test]
fn interruption_dock_subagent_and_other_conversation_visibility_collapsed_pill_and_preview_banner()
{
    let click_rect = |rt: &mut Runtime<State>, rect: [f32; 4]| {
        let cx = rect[0] + rect[2] * 0.5;
        let cy = rect[1] + rect[3] * 0.5;
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
    };
    let mut s = ready_state();
    crate::gallery::shell::fixture(&mut s);
    let (jobs, _) = bounded(4);
    let (perms_tx, perm_rx) = bounded(4);
    let (forms_tx, _) = bounded(4);
    let (catalog_tx, _) = bounded(4);
    let (stop_tx, _) = bounded(4);
    let (_, results_rx) = bounded(4);
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws1".into();
    backend.session = "ses_active".into();
    backend.client.record_session_children(
        "ws1",
        vec![codenomad_client::http::ChildSession {
            id: "ses_sub".into(),
            title: "Subagent worker".into(),
            parent_id: "ses_active".into(),
            updated: 200,
        }],
    );
    crate::workspace::bound(&mut s, &backend);
    s.chat_title = "Main conversation".into();
    if let Some(l) = s.screen.launcher_mut() {
        l.project = Some(crate::catalog::Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        });
        l.connection = Some(backend);
        l.sessions = vec![
            crate::catalog::Session {
                id: "ses_active".into(),
                title: "Main conversation".into(),
            },
            crate::catalog::Session {
                id: "ses_other".into(),
                title: "Other thread".into(),
            },
        ];
    }

    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: Some("ws1".into()),
        session_id: "ses_active".into(),
        jobs,
        permissions: perms_tx,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms: forms_tx,
        catalog: catalog_tx,
        stop: stop_tx,
        results: results_rx,
    });
    ui.reading = false;
    ui.known = true;
    ui.online = true;
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.mark_pending_known();
    ui.sync_descendants(std::collections::HashSet::from(["ses_sub".into()]));
    while perm_rx.try_recv().is_ok() {}
    s.agent = Some(ui);

    // 1. Subagent permission starts expanded with Subagent origin, parent label, and View conversation.
    s.agent.as_mut().unwrap().apply_forms(
        Some(codenomad_client::agent_api::FormsSnapshot {
            forms: vec![],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![Permission {
                id: "perm-sub".into(),
                session_id: "ses_sub".into(),
                action: "edit".into(),
                resources: vec!["src/lib.rs".into()],
                message: String::new(),
                diff: None,
                tool: None,
                supported: true,
                can_save: true,
            }],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    assert!(!s.agent.as_ref().unwrap().dock_collapsed);
    let mut rt = render_settled(s, (720.0, 760.0), true);
    let tree = rt.accessibility_json();
    assert_eq!(
        find_node(&tree, "pending-origin-kind").unwrap()["name"],
        "Subagent · "
    );
    assert_eq!(
        find_node(&tree, "pending-origin-title").unwrap()["name"],
        "Subagent worker"
    );
    assert_eq!(
        find_node(&tree, "pending-origin-parent").unwrap()["name"],
        "From Main conversation"
    );
    assert_eq!(
        find_node(&tree, "pending-view-conversation").unwrap()["name"],
        "View conversation"
    );
    assert!(find_node(&tree, "pending-collapsed-pill").is_none());

    // Clicking Allow Once routes the reply to the subagent's session ID.
    let once_rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("allow_once"))
        .expect("allow_once")
        .rect;
    click_rect(&mut rt, once_rect);
    rt.frame(0.016);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(PendingJob::Act(
            codenomad_client::agent_api::Action::Permission(id, reply, _, _, target),
            _
        )) if id == "perm-sub" && reply == "once" && target.as_deref() == Some("ses_sub")
    ));

    // 2. Other-conversation permission starts collapsed with collapsed pill and blocks direct shortcuts.
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.permissions_lane.busy = false;
        ui.permissions.clear();
        ui.selected.clear();
        ui.apply_forms(
            Some(codenomad_client::agent_api::FormsSnapshot {
                forms: vec![],
                global_complete: true,
                scanned_global_directories: vec![],
                scanned_unscoped_global: false,
                scanned_other_sessions: vec![],
                attempted_global_directories: vec![],
                external_item_directories: vec![],
                external_permissions: vec![Permission {
                    id: "perm-other".into(),
                    session_id: "ses_other".into(),
                    action: "bash".into(),
                    resources: vec!["ls".into()],
                    message: String::new(),
                    diff: None,
                    tool: None,
                    supported: true,
                    can_save: true,
                }],
                external_permissions_known: true,
                external_permissions_complete: true,
            }),
            None,
        );
    });
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(rt.state.agent.as_ref().unwrap().dock_collapsed);
    let tree = rt.accessibility_json();
    assert_eq!(
        find_node(&tree, "pending-heading").unwrap()["name"],
        "Other conversation · Other thread"
    );
    assert_eq!(
        find_node(&tree, "pending-collapsed-pill").unwrap()["name"],
        "Needs Permission"
    );
    assert!(find_node(&tree, "allow_once").is_none());

    // Direct shortcut 'y' must NOT reply while collapsed.
    rt.key(KeyEvent {
        key: Key::Text("y".into()),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(
        perm_rx.try_recv().is_err(),
        "collapsed external dock must ignore direct permission shortcuts"
    );

    // Clicking the collapsed pill expands the request in place and exposes View conversation.
    let pill_rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("pending-collapsed-pill"))
        .expect("pending-collapsed-pill")
        .rect;
    click_rect(&mut rt, pill_rect);
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(!rt.state.agent.as_ref().unwrap().dock_collapsed);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, "allow_once").is_some());
    assert!(find_node(&tree, "pending-view-conversation").is_some());

    // 3. Viewing an own request while external requests exist renders the external preview banner;
    // clicking it switches to and expands the first external request.
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.permissions.insert(
            0,
            Permission {
                id: "perm-own".into(),
                session_id: "ses_active".into(),
                action: "read".into(),
                resources: vec!["Cargo.toml".into()],
                message: String::new(),
                diff: None,
                tool: None,
                supported: true,
                can_save: true,
            },
        );
        ui.reasons.insert("perm-own".into(), TextEdit::new(""));
        ui.forms.push(Form {
            id: "form-other".into(),
            owner: FormOwner::OtherSession("ses_other".into()),
            title: "Other question".into(),
            fields: vec![json!({"key": "ok", "type": "boolean", "title": "Proceed?"})],
            tool: None,
            infer_websearch: false,
        });
        agent_forms::seed(&ui.forms, &mut ui.drafts);
        ui.open_request("perm-own".into());
    });
    rt.frame(0.016);
    rt.frame(0.016);
    let tree = rt.accessibility_json();
    let preview = find_node(&tree, "pending-external-preview").expect("external preview banner");
    assert!(
        preview["name"]
            .as_str()
            .unwrap_or_default()
            .contains("Other thread"),
        "preview banner accessible name must identify the external conversation: {:?}",
        preview["name"]
    );
    let preview_rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("pending-external-preview"))
        .expect("pending-external-preview")
        .rect;
    click_rect(&mut rt, preview_rect);
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(rt.state.agent.as_ref().unwrap().selected, "perm-other");
    assert!(
        !rt.state.agent.as_ref().unwrap().dock_collapsed,
        "clicking external preview banner must open and expand the external request"
    );

    // 4. Stepping with next onto the second external request (other-session form) collapses it and shows Needs Input pill.
    let next_rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("pending-next"))
        .expect("pending-next")
        .rect;
    click_rect(&mut rt, next_rect);
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(rt.state.agent.as_ref().unwrap().selected, "form-other");
    assert!(rt.state.agent.as_ref().unwrap().dock_collapsed);
    assert_eq!(
        find_node(&rt.accessibility_json(), "pending-collapsed-pill").unwrap()["name"],
        "Needs Input"
    );
}

#[test]
fn external_drafts_follow_owner_session_and_loaded_diff_survives_forms_refresh() {
    let (jobs, _) = bounded(4);
    let (perms_tx, _) = bounded(4);
    let (forms_tx, forms_rx) = bounded(4);
    let (catalog_tx, _) = bounded(4);
    let (stop_tx, _) = bounded(4);
    let (res_tx, results_rx) = bounded(4);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: Some("ws1".into()),
        session_id: "ses_a".into(),
        jobs,
        permissions: perms_tx,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms: forms_tx,
        catalog: catalog_tx,
        stop: stop_tx,
        results: results_rx,
    });
    ui.reading = false;
    ui.known = true;
    ui.online = true;
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.mark_pending_known();
    while forms_rx.try_recv().is_ok() {}

    let deferred_perm = Permission {
        id: "perm-ext".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec!["src/main.rs".into()],
        message: String::new(),
        diff: Some(codenomad_client::agent_api::PermissionDiff::Deferred),
        tool: None,
        supported: true,
        can_save: true,
    };
    let ext_form = Form {
        id: "form-ext".into(),
        owner: FormOwner::OtherSession("ses_b".into()),
        title: "Question for B".into(),
        fields: vec![json!({"key": "note", "type": "string", "title": "Note"})],
        tool: None,
        infer_websearch: false,
    };
    ui.apply_forms(
        Some(codenomad_client::agent_api::FormsSnapshot {
            forms: vec![ext_form.clone()],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![deferred_perm.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );

    // Simulate loaded external permission detail and ensure a subsequent forms refresh preserves it.
    let loaded_diff = codenomad_client::agent_api::PermissionDiff::Source {
        text: "-old\n+new\n".into(),
        path: Some("src/main.rs".into()),
    };
    ui.selected = "perm-ext".into();
    ui.permission_detail_job = Some(("perm-ext".into(), ui.permissions_lane.generation));
    ui.apply_permission_detail(
        "perm-ext".into(),
        ui.permissions_lane.generation,
        Some(Permission {
            diff: Some(loaded_diff.clone()),
            ..deferred_perm.clone()
        }),
    );
    assert_eq!(ui.permissions[0].diff.as_ref(), Some(&loaded_diff));

    ui.apply_forms(
        Some(codenomad_client::agent_api::FormsSnapshot {
            forms: vec![ext_form.clone()],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![deferred_perm.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    assert_eq!(
        ui.permissions[0].diff.as_ref(),
        Some(&loaded_diff),
        "subsequent /pending-requests refresh must preserve already-loaded external permission diff"
    );

    // Failed external permission reply must reset stale diff detail and trigger a workspace forms refresh to reconcile.
    res_tx
        .try_send(Result::ActPermission(
            false,
            Some(("perm-ext".into(), "ses_b".into(), Some(vec![deferred_perm]))),
            Some(vec![]),
            ui.permissions_lane.generation,
        ))
        .unwrap();
    ui.poll();
    assert!(
        matches!(forms_rx.try_recv(), Ok(PendingJob::Read(_))),
        "failed external permission reply must trigger refresh_forms to reconcile"
    );

    // Editing external/global request drafts from ses_a preserves them across fast ses_a -> ses_b -> ses_c
    // switches (even before HTTP scans arrive), while remove_session purges only the deleted session.
    ui.drafts
        .get_mut(&("form-ext".into(), "note".into()))
        .unwrap()
        .edit
        .insert("keep for B");
    ui.reasons
        .get_mut("perm-ext")
        .unwrap()
        .insert("reason for B");
    let mut saved = SavedDrafts::default();
    saved.save("http://127.0.0.1:9", "ws1", "ses_a", &ui);
    let (drafts_b, reasons_b) = saved
        .take("http://127.0.0.1:9", "ws1", "ses_b")
        .expect("switching to ses_b must restore workspace drafts and reasons");
    assert_eq!(
        drafts_b
            .get(&("form-ext".into(), "note".into()))
            .map(|d| d.edit.text.as_str()),
        Some("keep for B")
    );
    assert_eq!(
        reasons_b.get("perm-ext").map(|e| e.text.as_str()),
        Some("reason for B")
    );
    // Simulate a fast switch ses_b -> ses_c before ses_b's forms/permissions snapshots load.
    let mut ui_b = Ui::new(Handle::test_for_session("ses_b"));
    ui_b.restore_saved_drafts(drafts_b, reasons_b);
    ui_b.apply_forms_with_authority(
        Some(FormsSnapshot {
            global_complete: false,
            ..FormsSnapshot::complete(vec![])
        }),
        None,
        false,
    );
    saved.save("http://127.0.0.1:9", "ws1", "ses_b", &ui_b);
    let (drafts, reasons) = saved.take("http://127.0.0.1:9", "ws1", "ses_c").unwrap();
    let mut ui_c = Ui::new(Handle::test_for_session("ses_c"));
    ui_c.restore_saved_drafts(drafts, reasons);
    ui_c.apply_forms(
        Some(FormsSnapshot {
            global_complete: false,
            ..FormsSnapshot::complete(vec![ext_form])
        }),
        None,
    );
    assert_eq!(
        ui_c.drafts[&("form-ext".into(), "note".into())].edit.text,
        "keep for B"
    );
    saved.save("http://127.0.0.1:9", "ws1", "ses_c", &ui_c);
    // Deleting ses_b removes its drafts thanks to preserved owner hints.
    saved.remove_session("ws1", "ses_b");
    assert!(
        saved.take("http://127.0.0.1:9", "ws1", "ses_c").is_none(),
        "deleting ses_b must purge its saved drafts even after a fast intermediate switch"
    );

    // Race test: if forms_snapshot arrives with an external permission before permissions_snapshot
    // returns the active session's own permission, restored own reason drafts must survive and
    // the dock must promote and expand onto the own permission.
    let mut ui_race = Ui::new(Handle::test_for_session("ses_b"));
    ui_race.reading = false;
    ui_race.known = true;
    ui_race.online = true;
    ui_race.permissions_lane.reading = true;
    ui_race.forms_lane.reading = false;
    ui_race.restore_saved_drafts(
        Default::default(),
        std::collections::HashMap::from([(
            "perm-b".to_owned(),
            TextEdit::new("keep own reason across forms-first race"),
        )]),
    );
    ui_race.apply_forms(
        Some(codenomad_client::agent_api::FormsSnapshot {
            forms: vec![],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![Permission {
                id: "perm-a".into(),
                session_id: "ses_a".into(),
                action: "bash".into(),
                resources: vec![],
                message: String::new(),
                diff: None,
                tool: None,
                supported: true,
                can_save: true,
            }],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    assert_eq!(ui_race.selected, "perm-a");
    assert!(ui_race.dock_collapsed);
    assert!(!ui_race.selected_explicit);
    assert_eq!(
        ui_race.reasons.get("perm-b").map(|e| e.text.as_str()),
        Some("keep own reason across forms-first race"),
        "forms_snapshot arriving before permissions_snapshot must not prune restored own reason drafts"
    );
    // Late subagent discovery via sync_descendants auto-expands an automatically collapsed request.
    ui_race.sync_descendants(std::collections::HashSet::from(["ses_a".to_owned()]));
    assert!(
        !ui_race.dock_collapsed,
        "discovering that the auto-selected external session is a descendant must expand the dock"
    );
    ui_race.sync_descendants(std::collections::HashSet::new());
    ui_race.apply_permissions(Some(vec![Permission {
        id: "perm-b".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec![],
        message: String::new(),
        diff: None,
        tool: None,
        supported: true,
        can_save: true,
    }]));
    assert_eq!(
        ui_race.selected, "perm-b",
        "own permission arriving after automatic external fallback must promote selection"
    );
    assert!(
        !ui_race.dock_collapsed,
        "promoted own permission must expand the dock"
    );
    assert_eq!(
        ui_race.reasons.get("perm-b").map(|e| e.text.as_str()),
        Some("keep own reason across forms-first race"),
        "restored own reason draft must remain intact once permissions_snapshot arrives"
    );
}

#[test]
fn external_hints_do_not_starve_local_forms_or_revive_settled_requests() {
    let (jobs, _jobs_rx) = bounded(1);
    let (perms, _perms_rx) = bounded(1);
    let (forms, forms_rx) = bounded(1);
    let (catalog, _catalog_rx) = bounded(1);
    let (stop, _stop_rx) = bounded(1);
    let (results, results_rx) = bounded(1);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: Some("ws1".into()),
        session_id: "ses_a".into(),
        jobs,
        permissions: perms,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms,
        catalog,
        stop,
        results: results_rx,
    });
    ui.online = true;
    let PendingJob::Read(generation) = forms_rx.try_recv().unwrap() else {
        panic!("initial form read expected");
    };
    let local = Form {
        id: "form-local".into(),
        owner: FormOwner::Session,
        title: "Question".into(),
        fields: vec![],
        tool: None,
        infer_websearch: false,
    };
    let external = Permission {
        id: "perm-external".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec![],
        message: String::new(),
        diff: None,
        tool: None,
        supported: true,
        can_save: true,
    };
    ui.permissions.push(external.clone());
    ui.refresh_external_requests();
    ui.resolve_external_request(false, &external.id);
    assert!(ui.permissions.is_empty());
    results
        .try_send(Result::Forms(
            Some(FormsSnapshot {
                forms: vec![local],
                global_complete: false,
                external_permissions: vec![external],
                external_permissions_known: true,
                ..FormsSnapshot::complete(vec![])
            }),
            generation,
        ))
        .ok()
        .unwrap();
    assert!(ui.poll());
    assert!(ui.permissions.is_empty());
    assert_eq!(ui.selected, "form-local");
    assert!(matches!(forms_rx.try_recv(), Ok(PendingJob::Read(_))));
    assert!(
        !ui.forms_locked(),
        "trailing external reads must leave the local form usable"
    );
}
