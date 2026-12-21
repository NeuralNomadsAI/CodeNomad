//! Unit tests for launcher session listing, selection, binding, and lifecycle decisions.
use super::{
    super::{Backend, Session, State, TextEdit, bounded},
    bind::{
        BindTransition, BindTransitionInput, bind, classify_bind_transition,
        should_adopt_recovered, should_try_fast_tail, should_try_prefetched_page,
    },
    lifecycle::{
        CloseSessionInput, can_change_session, can_close_session_from, can_open_child_session,
        can_rebind_from, close_session, retire_session,
    },
    listing::{
        MAX_SESSION_PAGES, MAX_SESSION_TEXT_BYTES, can_page_more, collect_protected_ancestors,
        cursor_hash, insert_opened_row_with_activity, merge_protected_rows_with_activity,
        should_reset_listing_cursor,
    },
    select::{
        ChooseAction, can_prefetch_cold_selection, can_visit, decide_choose_action,
        keep_adopt_recovered_for, reveal_mission_question,
    },
};
use crate::{
    Phase,
    agent_api::{Form, FormOwner},
};
use codenomad_client::missions::RequestIdentity;
use rune::{Env, Runtime};
use serde_json::json;
use std::collections::{HashMap, HashSet};

fn session(id: &str, title: &str) -> Session {
    Session {
        id: id.into(),
        title: title.into(),
    }
}

fn test_backend(workspace: &str, session: &str) -> Backend {
    Backend {
        workspace: workspace.into(),
        session: session.into(),
        client_id: format!("client-{session}"),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    }
}

fn sample_question_form(id: &str) -> Form {
    Form {
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Session,
        id: id.into(),
        title: "Questions".into(),
        fields: vec![
            json!({
                "key": "color",
                "label": "Couleur",
                "description": "Quelle couleur ?",
                "type": "string",
                "required": false,
                "custom": true,
                "options": [
                    {"value": "Bleu", "label": "Bleu"},
                    {"value": "Vert", "label": "Vert"}
                ]
            }),
            json!({
                "key": "fruits",
                "label": "Fruits",
                "description": "Quels fruits ?",
                "type": "multiselect",
                "required": false,
                "custom": true,
                "options": [
                    {"value": "Pomme", "label": "Pomme"},
                    {"value": "Poire", "label": "Poire"}
                ]
            }),
        ],
    }
}

fn setup_workspace_state() -> (Runtime<State>, Backend, Backend) {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    crate::workspace::opened(&mut s, &project);
    let b_a = test_backend(&project.id, "ses-a");
    let b_b = test_backend(&project.id, "ses-b");
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions = vec![session("ses-a", "Session A"), session("ses-b", "Session B")];
        l.listed_sessions.insert("ses-a".into());
        l.listed_sessions.insert("ses-b".into());
    }
    let mut rt = Runtime::new(s, crate::view, (1200.0, 800.0), Env::new(true, 1.0));
    rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
    rt.state.phase = Phase::Ready;
    (rt, b_a, b_b)
}

#[test]
fn merge_and_insert_rows_by_activity_preserve_descending_order_and_id_tiebreak() {
    let activity = HashMap::from([
        ("s-high".into(), 300),
        ("s-mid-b".into(), 200),
        ("s-mid-a".into(), 200),
        ("s-low".into(), 100),
    ]);
    let mut rows = vec![session("s-mid-a", "Mid A"), session("s-low", "Low")];
    let protected = vec![
        session("s-unknown", "Unknown"),
        session("s-mid-b", "Mid B"),
        session("s-high", "High"),
    ];
    merge_protected_rows_with_activity(&mut rows, protected, &activity);
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["s-high", "s-mid-b", "s-mid-a", "s-low", "s-unknown"]
    );

    // Insert opened row with known timestamp between s-high and s-mid-b.
    let mut activity_open = activity;
    activity_open.insert("s-opened".into(), 250);
    insert_opened_row_with_activity(&mut rows, session("s-opened", "Opened"), &activity_open);
    let ids_after_known: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids_after_known,
        vec![
            "s-high",
            "s-opened",
            "s-mid-b",
            "s-mid-a",
            "s-low",
            "s-unknown"
        ]
    );

    // Insert opened row with unknown timestamp at the head.
    insert_opened_row_with_activity(&mut rows, session("s-brand-new", "New"), &activity_open);
    assert_eq!(rows[0].id, "s-brand-new");
}

#[test]
fn pagination_budget_ancestor_closure_and_cursor_reset_are_pure_and_bounded() {
    let rows = vec![session("s1", "One")];
    let mut consumed = HashSet::new();
    assert!(can_page_more(&rows, Some("cur-1"), &consumed));
    assert!(!can_page_more(&rows, None, &consumed));

    consumed.insert(cursor_hash("cur-1"));
    assert!(!can_page_more(&rows, Some("cur-1"), &consumed));
    assert!(can_page_more(&rows, Some("cur-2"), &consumed));

    // Page-count cap rejects further paging once MAX_SESSION_PAGES - 1 cursors were consumed.
    let capped_cursors: HashSet<u64> = (0..(MAX_SESSION_PAGES - 1) as u64).collect();
    assert!(!can_page_more(&rows, Some("cur-over"), &capped_cursors));

    // Text-byte cap rejects paging once resident text reaches MAX_SESSION_TEXT_BYTES.
    let huge = vec![Session {
        id: "huge".into(),
        title: "x".repeat(MAX_SESSION_TEXT_BYTES),
    }];
    assert!(!can_page_more(&huge, Some("cur-next"), &HashSet::new()));

    // Ancestor walk collects full parent chain and stops cleanly on cycles.
    let parents = HashMap::from([
        ("child", "parent"),
        ("parent", "root"),
        ("cycle-a", "cycle-b"),
        ("cycle-b", "cycle-a"),
    ]);
    let protected =
        collect_protected_ancestors(HashSet::from(["child".into(), "cycle-a".into()]), |id| {
            parents.get(id).map(|p| (*p).to_string())
        });
    assert_eq!(
        protected,
        HashSet::from([
            "child".into(),
            "parent".into(),
            "root".into(),
            "cycle-a".into(),
            "cycle-b".into(),
        ])
    );

    // Root-page cursor reset rule.
    assert!(should_reset_listing_cursor(
        true, true, false, false, true, false
    ));
    assert!(should_reset_listing_cursor(
        false, false, true, true, false, false
    ));
    assert!(!should_reset_listing_cursor(
        false, true, true, false, true, false
    ));
    assert!(!should_reset_listing_cursor(
        true, false, false, true, true, false
    ));
    assert!(should_reset_listing_cursor(
        true, true, false, true, false, true
    ));
}

#[test]
fn selection_prefetch_choose_action_and_adopt_retention_decisions_are_pure() {
    assert_eq!(
        decide_choose_action(false, false, true, false),
        ChooseAction::IgnoreStaleTicket
    );
    assert_eq!(
        decide_choose_action(true, false, true, false),
        ChooseAction::KeepActive
    );
    assert_eq!(
        decide_choose_action(true, false, true, true),
        ChooseAction::StartSelection
    );
    assert_eq!(
        decide_choose_action(true, true, true, false),
        ChooseAction::StartSelection
    );

    // Cold prefetch requires single non-visit, non-recovery, different session on healthy prefetch server.
    assert!(can_prefetch_cold_selection(
        1, false, false, false, false, false, true
    ));
    assert!(!can_prefetch_cold_selection(
        2, false, false, false, false, false, true
    ));
    assert!(!can_prefetch_cold_selection(
        1, true, false, false, false, false, true
    ));
    assert!(!can_prefetch_cold_selection(
        1, false, true, false, false, false, true
    ));
    assert!(!can_prefetch_cold_selection(
        1, false, false, true, false, false, true
    ));
    assert!(!can_prefetch_cold_selection(
        1, false, false, false, true, false, true
    ));
    assert!(!can_prefetch_cold_selection(
        1, false, false, false, false, true, true
    ));
    assert!(!can_prefetch_cold_selection(
        1, false, false, false, false, false, false
    ));

    // adopt_recovered_for is kept only for the exact single candidate matching the expected ticket.
    assert!(keep_adopt_recovered_for(
        "ses-1",
        Some(7),
        1,
        Some("ses-1"),
        7
    ));
    assert!(keep_adopt_recovered_for("ses-1", None, 1, Some("ses-1"), 9));
    assert!(!keep_adopt_recovered_for(
        "ses-1",
        Some(7),
        1,
        Some("ses-1"),
        8
    ));
    assert!(!keep_adopt_recovered_for(
        "ses-1",
        Some(7),
        2,
        Some("ses-1"),
        7
    ));
    assert!(!keep_adopt_recovered_for(
        "ses-1",
        Some(7),
        1,
        Some("ses-2"),
        7
    ));
}

#[test]
fn bind_transition_rebind_and_close_guards_are_pure() {
    let base_bind = BindTransitionInput {
        is_launcher: false,
        active_matches_session: false,
        session_directory_changed: false,
        same_workspace: true,
        stream_offline: false,
        phase: Phase::Ready,
        loading_from_connected_workspace: false,
        same_checkout_backend: true,
    };
    assert_eq!(
        classify_bind_transition(base_bind),
        BindTransition {
            same_session: false,
            changed_placement: false,
            was_connected_workspace: true,
            same_checkout: true,
            reset_reader: true,
            reset_session_surface: true,
            enter_loading_phase: true,
        }
    );

    // Rebinding the same session while Phase::Reconnecting preserves phase and reader.
    let rebind_same = classify_bind_transition(BindTransitionInput {
        active_matches_session: true,
        phase: Phase::Reconnecting,
        ..base_bind
    });
    assert!(rebind_same.same_session);
    assert!(!rebind_same.reset_reader);
    assert!(!rebind_same.reset_session_surface);
    assert!(!rebind_same.enter_loading_phase);

    // Same session with changed placement resets the session surface while keeping same_session.
    let moved_same = classify_bind_transition(BindTransitionInput {
        active_matches_session: true,
        session_directory_changed: true,
        ..base_bind
    });
    assert!(moved_same.same_session);
    assert!(moved_same.changed_placement);
    assert!(moved_same.reset_session_surface);

    // Adoption and preview upgrade precedence.
    assert!(should_adopt_recovered(true, None, "s1", 1));
    assert!(should_adopt_recovered(
        false,
        Some(("s1", Some(3))),
        "s1",
        3
    ));
    assert!(!should_adopt_recovered(
        false,
        Some(("s1", Some(3))),
        "s1",
        4
    ));
    assert!(should_try_fast_tail(true, false, false));
    assert!(should_try_fast_tail(false, true, false));
    assert!(!should_try_fast_tail(true, true, true));
    assert!(should_try_prefetched_page(false, true, false, false));
    assert!(!should_try_prefetched_page(false, false, false, false));
    assert!(!should_try_prefetched_page(true, true, true, true));

    // Rebind guard requires non-launcher, Phase::Failed, idle composer/permissions, and matching session.
    assert!(can_rebind_from(false, Phase::Failed, false, false, true));
    assert!(!can_rebind_from(true, Phase::Failed, false, false, true));
    assert!(!can_rebind_from(false, Phase::Ready, false, false, true));
    assert!(!can_rebind_from(false, Phase::Failed, true, false, true));
    assert!(!can_rebind_from(false, Phase::Failed, false, true, true));
    assert!(!can_rebind_from(false, Phase::Failed, false, false, false));

    // Close guard distinguishes workspace mode vs standalone mode.
    let close_ws = CloseSessionInput {
        is_launcher: false,
        can_change_session: true,
        device_busy: false,
        has_tab_edits: false,
        file_doc_pending_or_dirty: false,
        has_project_idle: true,
        has_workspace: true,
        has_active_session: true,
        phase_streaming: true,
        draft_empty: false,
        attachments_empty: false,
        has_unconfirmed_prompt: true,
        has_command_receipts: true,
    };
    assert!(can_close_session_from(close_ws));
    assert!(!can_close_session_from(CloseSessionInput {
        device_busy: true,
        ..close_ws
    }));
    assert!(!can_close_session_from(CloseSessionInput {
        has_workspace: false,
        ..close_ws
    }));
    assert!(can_close_session_from(CloseSessionInput {
        has_workspace: false,
        phase_streaming: false,
        draft_empty: true,
        attachments_empty: true,
        has_unconfirmed_prompt: false,
        has_command_receipts: false,
        ..close_ws
    }));
}

#[test]
fn mission_question_survives_binding_a_conversation_without_a_warm_dock() {
    let (mut rt, _, worker) = setup_workspace_state();
    let (out, incoming) = bounded(1);
    rt.update(|s, tx| {
        bind(s, worker.clone(), "Worker".into(), None, "root", tx);
        assert!(s.agent.is_none());
        reveal_mission_question(
            s,
            Some(RequestIdentity {
                session_id: worker.session.clone(),
                id: "exact".into(),
                form: true,
            }),
        );
        s.incoming = Some(incoming);
        out.try_send(crate::transport::Event::Connected(worker.clone()))
            .unwrap();
        assert!(crate::poll_chat(s, 4));
        let dock = s.agent.as_mut().unwrap();
        dock.test_apply_forms(vec![
            sample_question_form("older"),
            sample_question_form("exact"),
        ]);
        assert_eq!(dock.selected, "exact");
        assert!(!dock.dock_collapsed);
    });
}

#[test]
fn checked_form_does_not_block_switch_and_roundtrip_restores_and_cleans_up_draft() {
    let (mut rt, b_a, b_b) = setup_workspace_state();
    let (handle_a, _jobs_a, _keep_a) = crate::agent::Handle::test_with_jobs();
    let mut agent_a = crate::agent::Ui::new(handle_a);
    agent_a.known = true;
    agent_a.online = true;
    agent_a.mark_pending_known();
    agent_a.test_apply_forms(vec![sample_question_form("form-1")]);
    agent_a
        .drafts
        .get_mut(&("form-1".into(), "color".into()))
        .unwrap()
        .choose_option("Bleu");
    agent_a
        .drafts
        .get_mut(&("form-1".into(), "fruits".into()))
        .unwrap()
        .toggle("Pomme");
    assert!(agent_a.has_unsaved_form_drafts());
    assert!(agent_a.navigation_blocked());
    rt.state.agent = Some(agent_a);

    // A checked form must NOT block session switching or child navigation.
    assert!(can_change_session(&rt.state));
    assert!(can_open_child_session(&rt.state));

    // Switch A -> B saves A's form drafts.
    rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert!(can_visit(&rt.state, true));

    // Switch B -> A and simulate Event::Connected restoring saved drafts before apply_forms.
    rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    let (handle_a2, _jobs_a2, _keep_a2) = crate::agent::Handle::test_with_jobs();
    let mut agent_a2 = crate::agent::Ui::new(handle_a2);
    if let Some((drafts, reasons)) =
        rt.state
            .saved_form_drafts
            .take(&b_a.base, &b_a.workspace, &b_a.session)
    {
        agent_a2.restore_saved_drafts(drafts, reasons);
    }
    agent_a2.test_apply_forms(vec![sample_question_form("form-1")]);
    assert_eq!(
        agent_a2
            .drafts
            .get(&("form-1".into(), "color".into()))
            .and_then(|d| d.choice.as_deref()),
        Some("Bleu")
    );
    assert!(
        agent_a2
            .drafts
            .get(&("form-1".into(), "fruits".into()))
            .is_some_and(|d| d.selected.contains("Pomme"))
    );

    // Once the form is answered/cancelled (absent from server snapshot), its draft is cleaned.
    agent_a2.test_apply_forms(vec![]);
    assert!(!agent_a2.has_unsaved_form_drafts());
    rt.state.agent = Some(agent_a2);
    rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
    assert!(
        rt.state
            .saved_form_drafts
            .take(&b_a.base, &b_a.workspace, &b_a.session)
            .is_none(),
        "answered/cancelled form must not persist stale drafts"
    );

    // Retiring a session purges its saved form drafts too.
    rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
    let (handle_a3, _jobs_a3, _keep_a3) = crate::agent::Handle::test_with_jobs();
    let mut agent_a3 = crate::agent::Ui::new(handle_a3);
    agent_a3.test_apply_forms(vec![sample_question_form("form-2")]);
    agent_a3
        .drafts
        .get_mut(&("form-2".into(), "color".into()))
        .unwrap()
        .choose_option("Vert");
    rt.state.agent = Some(agent_a3);
    rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
    rt.state
        .saved_form_drafts
        .remove_session(&b_a.workspace, &b_a.session);
    assert!(
        rt.state
            .saved_form_drafts
            .take(&b_a.base, &b_a.workspace, &b_a.session)
            .is_none()
    );
}

#[test]
fn switch_allowed_during_messages_pending_composer_send_and_agent_busy_and_ignores_stale_async() {
    let (mut rt, b_a, b_b) = setup_workspace_state();

    // 1. messages.pending() must not block session switch and clears on switch.
    rt.state.transcript_display.messages.test_mark_pending();
    assert!(rt.state.transcript_display.messages.pending());
    assert!(can_change_session(&rt.state));
    assert!(can_open_child_session(&rt.state));
    rt.state.transcript_display.messages = Default::default();

    // 2. composer.blocks_navigation() (in-flight prompt send) must not block session switch.
    if let Some(a) = rt.state.agent.as_mut() {
        a.test_mark_ready();
    }
    let (cmd_tx, cmd_rx) = bounded(2);
    let (old_ev_tx, old_ev_rx) = bounded(4);
    rt.state.commands = Some(cmd_tx);
    rt.state.incoming = Some(old_ev_rx);
    rt.state.draft = TextEdit::new("in-flight prompt");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(first) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let first = first.id.unwrap();
    assert!(rt.state.composer.blocks_navigation());
    assert!(can_change_session(&rt.state));

    // 3. agent::navigation_blocked() (busy model/agent change + stopping) must not block switch.
    let (handle_old, _jobs_old, _keep_old) = crate::agent::Handle::test_with_jobs();
    let mut agent_old = crate::agent::Ui::new(handle_old);
    agent_old.busy = true;
    agent_old.stopping = true;
    assert!(agent_old.navigation_blocked());
    rt.state.agent = Some(agent_old);
    assert!(crate::agent::navigation_blocked(&rt.state));
    assert!(can_change_session(&rt.state));

    // Switch immediately to Session B.
    rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert!(!rt.state.transcript_display.messages.pending());
    assert!(!rt.state.composer.blocks_navigation());
    assert!(rt.state.agent.is_none());

    old_ev_tx
        .try_send(crate::transport::Event::PromptAcknowledged {
            attempted: "unrelated".into(),
            outcome: crate::transport::PromptOutcome::Rejected,
        })
        .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.0, tx);
    });
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert!(!rt.state.composer.send_error);

    // Returning to Session A restores the departing in-flight prompt text and its unconfirmed
    // anti-replay lock so an unacknowledged send is never silently lost.
    rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "in-flight prompt");
    assert!(
        rt.state.composer.unconfirmed_id().is_some(),
        "departed in-flight send must retain its unconfirmed anti-replay lock on return"
    );

    old_ev_tx
        .try_send(crate::transport::Event::PromptAcknowledged {
            attempted: first,
            outcome: crate::transport::PromptOutcome::Rejected,
        })
        .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.0, tx);
    });
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert_eq!(rt.state.draft.text, "in-flight prompt");
    let (cmd_tx, cmd_rx) = bounded(1);
    let (ev_tx, ev_rx) = bounded(1);
    rt.state.phase = Phase::Ready;
    rt.state.commands = Some(cmd_tx);
    rt.state.incoming = Some(ev_rx);
    rt.state.draft = TextEdit::new("refused before rebind");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let crate::transport::Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    ev_tx
        .try_send(crate::transport::Event::PromptAcknowledged {
            attempted: prompt.id.unwrap(),
            outcome: crate::transport::PromptOutcome::Rejected,
        })
        .unwrap();
    rt.update(|s, tx| bind(s, b_b.clone(), "Session B".into(), None, "root", tx));
    assert!(!rt.state.composer.send_error);
    rt.update(|s, tx| bind(s, b_a, "Session A".into(), None, "root", tx));
    assert_eq!(rt.state.draft.text, "refused before rebind");
    assert!(rt.state.composer.unconfirmed_id().is_none());
}

#[test]
fn close_and_retire_session_clear_transcript_display_scope_and_transient_state() {
    let (mut rt, b_a, _) = setup_workspace_state();
    rt.state
        .transcript_display
        .bind(&b_a.base, &b_a.workspace, &b_a.session);
    crate::transcript_state::Display::toggle(&mut rt.state, "tool-disclosure");
    rt.state.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &codenomad_client::search::Hit {
            session: b_a.session.clone(),
            message: "msg-1".into(),
            role: "assistant".into(),
            part: 0,
            kind: codenomad_client::search::Kind::Text,
            excerpt: "needle".into(),
        },
        "needle",
        false,
    ));
    assert_eq!(
        rt.state.transcript_display.scope(),
        Some((
            b_a.base.as_str(),
            b_a.workspace.as_str(),
            b_a.session.as_str()
        ))
    );

    // close_session clears active transcript scope & transient state while preserving saved toggles.
    rt.update(|s, tx| {
        assert!(close_session(s, tx));
    });
    assert!(rt.state.transcript_display.scope().is_none());
    assert!(rt.state.transcript_display.search_highlight.is_none());
    assert!(!rt.state.transcript_display.toggled("tool-disclosure"));

    // Reopening the same session re-enters Display::bind cleanly and restores saved toggles.
    rt.update(|s, tx| bind(s, b_a.clone(), "Session A".into(), None, "root", tx));
    assert_eq!(
        rt.state.transcript_display.scope(),
        Some((
            b_a.base.as_str(),
            b_a.workspace.as_str(),
            b_a.session.as_str()
        ))
    );
    assert!(rt.state.transcript_display.toggled("tool-disclosure"));
    assert!(rt.state.transcript_display.search_highlight.is_none());

    // retire_session forgets the deleted session's saved disclosure state as well.
    rt.update(|s, _| retire_session(s, &b_a.session, false));
    assert!(rt.state.transcript_display.scope().is_none());
    rt.state
        .transcript_display
        .bind(&b_a.base, &b_a.workspace, &b_a.session);
    assert!(!rt.state.transcript_display.toggled("tool-disclosure"));
}
