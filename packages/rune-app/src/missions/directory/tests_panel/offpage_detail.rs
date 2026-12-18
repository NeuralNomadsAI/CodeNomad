use super::super::{
    tests::{find_key, page, panel, summary},
    *,
};

#[test]
fn offpage_selected_mission_enables_open_conversation_and_edit_from_loaded_detail() {
    use crate::missions::{detail::Snapshot, one_time::Mode, panel_body, task_rows::TaskRows};
    use codenomad_client::missions::{MapHeader, Template};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    struct Harness {
        panel: Panel,
        fallback: TextEdit,
    }

    fn is_disabled(node: &rune::rune_json::Value) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    }

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "v1", 0, 2, vec![summary("m-onpage", "On-page")]),
    ));
    // 1. On-page active Mission without loaded detail keeps Edit disabled so Edit never opens
    // with guessed Custom/Native/None defaults before detail arrives.
    state.selected = Some("m-onpage".into());
    state.overflow_menu_open = true;

    let mut rt = Runtime::new(
        Harness {
            panel: state,
            fallback: TextEdit::new(""),
        },
        |h, _| {
            crate::strings::with_locale("en", || {
                panel_body(
                    &h.panel,
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    None,
                    None,
                    false,
                    |_, _| {},
                )
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let edit_before_detail = find_key(&tree, "mission-menu-edit").expect("edit menu item");
    assert!(
        is_disabled(edit_before_detail),
        "one-time Edit must wait for detail snapshot before opening: {edit_before_detail}"
    );

    // 2. Off-page selected Mission (absent from summaries) with loaded detail enables both
    // Open Conversation and Edit using the detail snapshot's coordinator, status, and template.
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "m-offpage", "projectID": "project", "projectCanonical": "/fixture",
            "title": "Off-page Debug", "excerpt": "Off-page Debug", "template": "debug",
            "status": "active", "runState": "running",
            "coordinatorSessionId": "ses_offpage", "revision": 9, "createdAt": 1, "updatedAt": 2,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    rt.update(|h, _| {
        h.panel.selected = Some("m-offpage".into());
        h.panel.overflow_menu_open = false;
        h.panel.detail.snapshot = Some(Snapshot {
            header,
            tasks: Rc::new(TaskRows::new(vec![])),
            reports: Default::default(),
            end: 0,
            attention_end: 0,
        });
    });
    rt.frame(0.02);

    let offpage_tree = rt.accessibility_json();
    let open_btn =
        find_key(&offpage_tree, "mission-toolbar-open-conversation").expect("open conversation");
    assert!(
        !is_disabled(open_btn),
        "off-page selected Mission with loaded detail must enable Open Conversation: {open_btn}"
    );
    let (ox, oy) = rt.find("mission-toolbar-open-conversation").unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_offpage".into(), None))
    );
    assert!(rt.state.panel.follow_conversation);
    rt.click("mission-toolbar-overview");
    rt.frame(0.02);
    assert!(!rt.state.panel.follow_conversation);
    assert!(rt.state.panel.has_reader());
    rt.click("mission-toolbar-open-conversation");
    rt.frame(0.02);
    assert!(!rt.state.panel.has_reader());
    rt.click("mission-toolbar-open-conversation");
    rt.frame(0.02);
    assert!(!rt.state.panel.follow_conversation);
    assert!(rt.state.panel.take_pending_conversation(None).is_none());
    // A rapid off/on while a previous launch is pending must leave a fresh request.
    for _ in 0..3 {
        rt.click("mission-toolbar-open-conversation");
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_offpage".into(), None))
    );

    let (mx, my) = rt.find("mission-toolbar-more").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let menu_tree = rt.accessibility_json();
    let edit_btn = find_key(&menu_tree, "mission-menu-edit").expect("edit menu item");
    assert!(
        !is_disabled(edit_btn),
        "off-page selected active Mission with loaded detail must enable Edit: {edit_btn}"
    );
    let (ex, ey) = rt.find("mission-menu-edit").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(
        matches!(
            &rt.state.panel.one_time.mode,
            Some(Mode::Edit(draft))
                if draft.mission_id == "m-offpage"
                    && draft.form.title.text == "Off-page Debug"
                    && draft.expected_revision == 9
                    && draft.form.template == Template::Debug
        ),
        "clicking Edit on an off-page selected Mission must open EditDraft from loaded detail"
    );

    rt.update(|h, _| h.panel.one_time.close());
    rt.frame(0.02);
    rt.click("mission-row-m-onpage");
    rt.frame(0.02);
    assert_eq!(
        rt.state.panel.take_pending_conversation(None),
        Some(("ses_fixture".into(), None))
    );
    assert!(rt.state.panel.take_pending_conversation(None).is_none());

    // 3. When selected_summary has a strictly newer revision than detail.snapshot, one-time Edit
    // stays disabled and open_edit_mission refuses to stamp the newer summary revision onto stale
    // detail fields.
    let stale_detail: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "m-stale", "projectID": "project", "projectCanonical": "/fixture",
            "title": "Stale Rev 8", "excerpt": "Stale Rev 8", "template": "debug",
            "status": "active", "runState": "running",
            "coordinatorSessionId": "ses_stale", "revision": 8, "createdAt": 1, "updatedAt": 2,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    let mut newer_summary = summary("m-stale", "Newer Rev 10");
    newer_summary.revision = 10;
    rt.update(|h, _| {
        h.panel.one_time.close();
        h.panel.summaries = vec![newer_summary];
        h.panel.selected = Some("m-stale".into());
        h.panel.overflow_menu_open = true;
        h.panel.detail.snapshot = Some(Snapshot {
            header: stale_detail,
            tasks: Rc::new(TaskRows::new(vec![])),
            reports: Default::default(),
            end: 0,
            attention_end: 0,
        });
    });
    rt.frame(0.02);
    let stale_tree = rt.accessibility_json();
    let stale_edit_btn = find_key(&stale_tree, "mission-menu-edit").expect("stale edit menu item");
    assert!(
        is_disabled(stale_edit_btn),
        "one-time Edit must stay disabled when summary revision is newer than detail.snapshot: {stale_edit_btn}"
    );
    rt.update(|h, _| h.panel.open_edit_mission("m-stale"));
    assert!(
        rt.state.panel.one_time.mode.is_none(),
        "open_edit_mission must refuse opening when summary revision exceeds detail.snapshot revision"
    );
}
