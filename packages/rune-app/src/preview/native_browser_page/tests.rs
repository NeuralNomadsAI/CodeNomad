use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use codenomad_desktop_webview::{KeyboardEvent, PageOp, PointerEvent};
use serde_json::{Value, json};

use super::{PageBegin, PageRunner, execute, page_error};

#[derive(Clone, Copy, Debug)]
enum ClickScene {
    Clear,
    Child,
    Covered,
    CoveredOnHover,
    HitTestFailed,
    NoHit,
    MissingVerdict,
    BlockerGone,
}

impl ClickScene {
    fn reply(self, op: &PageOp, hovered: bool) -> Result<Value, String> {
        Ok(match op {
            PageOp::Resolve { node: 20 } if matches!(self, Self::BlockerGone) => {
                return Err("No node with given id".into());
            }
            PageOp::Resolve { node } => json!({"handle": format!("h{node}")}),
            PageOp::Call {
                function: "file-input",
                ..
            } => json!({"value": false}),
            PageOp::Call {
                function: "receives",
                ..
            } => match self {
                Self::Child => json!({"value": null}),
                Self::MissingVerdict => json!({}),
                _ => json!({"value": "button B"}),
            },
            PageOp::Call { .. } => json!({"value": null}),
            PageOp::Geometry { .. } => json!({"quads": [[10, 10, 30, 10, 30, 30, 10, 30]]}),
            PageOp::Viewport => json!({"width": 100, "height": 100}),
            PageOp::HitTest { .. } => match self {
                Self::HitTestFailed => return Err("Browser preview operation failed".into()),
                Self::NoHit => json!({}),
                Self::Clear => json!({"node": 10}),
                Self::CoveredOnHover if !hovered => json!({"node": 10}),
                _ => json!({"node": 20}),
            },
            _ => json!({}),
        })
    }
}

struct MockRunner {
    is_cdp: bool,
    click_scene: Option<ClickScene>,
    url: String,
    refs: HashMap<String, u64>,
    ops: Vec<PageOp>,
    responses: VecDeque<Result<Value, String>>,
    upload: Option<(u64, Value)>,
    check_errors: VecDeque<Result<String, String>>,
    ended: bool,
}

impl MockRunner {
    fn new(is_cdp: bool) -> Self {
        Self {
            is_cdp,
            click_scene: None,
            url: "https://example.test/".into(),
            refs: HashMap::from([("e1".into(), 10), ("e2".into(), 20)]),
            ops: Vec::new(),
            responses: VecDeque::new(),
            upload: None,
            check_errors: VecDeque::new(),
            ended: false,
        }
    }

    fn push_ok(&mut self, value: Value) {
        self.responses.push_back(Ok(value));
    }

    fn push_err(&mut self, msg: &str) {
        self.responses.push_back(Err(msg.into()));
    }
}

impl PageRunner for MockRunner {
    async fn begin(&mut self) -> Result<PageBegin, String> {
        Ok(PageBegin {
            url: self.url.clone(),
            is_cdp: self.is_cdp,
        })
    }

    async fn resolve_ref(&mut self, reference: &str) -> Result<u64, String> {
        self.refs
            .get(reference.trim_start_matches('@'))
            .copied()
            .ok_or_else(|| "Unknown or stale ref in this preview".into())
    }

    async fn check(&mut self) -> Result<String, String> {
        self.check_errors
            .pop_front()
            .unwrap_or_else(|| Ok(self.url.clone()))
    }

    async fn op(&mut self, op: PageOp) -> Result<Value, String> {
        self.ops.push(op);
        if let Some(scene) = self.click_scene {
            let hovered = self
                .ops
                .iter()
                .any(|op| matches!(op, PageOp::Pointer(event) if event.kind == "mouseMoved"));
            return scene.reply(self.ops.last().unwrap(), hovered);
        }
        self.responses.pop_front().unwrap_or_else(|| Ok(json!({})))
    }

    async fn set_files(&mut self, node: u64, files: Value) -> Result<Value, String> {
        self.upload = Some((node, files));
        Ok(json!({}))
    }

    async fn snapshot(&mut self, _command: Value) -> Result<Value, String> {
        Ok(json!({ "snapshot": "- button \"Go\" [e1]", "collapsed": false, "url": self.url }))
    }

    async fn diagnostics(&mut self, after: u64) -> Result<Value, String> {
        Ok(
            json!({ "epoch": "1:1", "events": [], "next": after, "lost": {"messages":0,"requests":0}, "lostRequests": [], "more": false, "contexts": [] }),
        )
    }

    async fn end(&mut self) {
        self.ended = true;
    }
}

#[test]
fn upload_targets_the_snapshotted_file_input_and_refuses_other_controls() {
    crate::platform::block_on(async {
        let files = json!([{"name":"CV.pdf","data":"YWJj"},{"name":"note.txt","data":""}]);
        let command = json!({"action":"upload","ref":"e1","files":files});
        let expires = Instant::now() + Duration::from_secs(5);
        let mut mock = MockRunner::new(true);
        mock.push_ok(json!({"fileInput":true,"multiple":true}));
        execute(&mut mock, &command, expires).await.unwrap();
        assert!(matches!(
            mock.ops.first(),
            Some(PageOp::DescribeFileInput { node: 10 })
        ));
        assert_eq!(mock.upload, Some((10, files)));

        for (supported, input, reason) in [
            (true, json!({"fileInput":false}), "not a file input"),
            (true, json!({"fileInput":true}), "only accepts one file"),
            (
                true,
                json!({"fileInput":true,"directory":true}),
                "requires a folder",
            ),
            (
                true,
                json!({"fileInput":true,"disabled":true}),
                "is disabled",
            ),
            (false, json!({}), "not supported"),
        ] {
            let mut mock = MockRunner::new(supported);
            mock.push_ok(input);
            assert!(
                execute(&mut mock, &command, expires)
                    .await
                    .unwrap_err()
                    .contains(reason)
            );
            assert!(mock.upload.is_none());
        }
    });
}

#[test]
fn evaluate_uses_a_live_element_and_releases_it_without_delivering_input() {
    crate::platform::block_on(async {
        let mut mock = MockRunner::new(true);
        let expires = Instant::now() + Duration::from_secs(2);
        let command = json!({"action":"evaluate","ref":"e1","script":"e => e.id"});
        mock.push_ok(json!({ "handle": "h1" }));
        mock.push_ok(json!({ "value": null }));
        let output = execute(&mut mock, &command, expires).await.unwrap();
        assert_eq!(output, json!({ "url": mock.url, "value": null }));
        assert_eq!(
            mock.ops,
            [
                PageOp::Resolve { node: 10 },
                PageOp::Evaluate {
                    script: "e => e.id".into(),
                    handle: Some("h1".into()),
                    deadline: expires,
                },
                PageOp::ReleaseHandles,
            ]
        );
        assert!(mock.ended);

        let mut stale = MockRunner::new(true);
        stale.refs.clear();
        assert_eq!(
            execute(&mut stale, &command, expires).await.unwrap_err(),
            "Unknown or stale ref in this preview"
        );
        assert_eq!(stale.ops, [PageOp::ReleaseHandles]);
    });
}

#[test]
fn evaluate_discards_a_result_if_the_document_changes_and_refuses_webkit() {
    crate::platform::block_on(async {
        let command = json!({"action":"evaluate","script":"await document.title"});
        let expires = Instant::now() + Duration::from_secs(2);
        let mut changed = MockRunner::new(true);
        changed.push_ok(json!({ "value": "A" }));
        changed.check_errors.push_back(Err("Page changed".into()));
        assert_eq!(
            execute(&mut changed, &command, expires).await.unwrap_err(),
            "Page changed"
        );
        assert!(matches!(
            changed.ops.as_slice(),
            [
                PageOp::Evaluate { handle: None, .. },
                PageOp::ReleaseHandles
            ]
        ));

        let mut webkit = MockRunner::new(false);
        assert!(
            execute(&mut webkit, &command, expires)
                .await
                .unwrap_err()
                .contains("not supported")
        );
        assert_eq!(webkit.ops, [PageOp::ReleaseHandles]);
    });
}

#[test]
fn clicking_native_select_points_to_exact_option_values() {
    let error = page_error("e1", "Error: codenomad:is-select");
    assert!(error.contains("not available in the CodeNomad browser"));
    assert!(error.contains("select with the exact HTML option values"));
}

#[test]
fn click_refuses_file_input_and_restores_file_chooser_guard() {
    crate::platform::block_on(async {
        let mut mock = MockRunner::new(true);
        mock.push_ok(json!({})); // SetFileChooserIntercept(true)
        mock.push_ok(json!({ "handle": "h1" })); // Resolve(10)
        mock.push_ok(json!({ "value": true })); // file-input -> true
        let err = execute(
            &mut mock,
            &json!({ "action": "click", "ref": "e1", "noFilePicker": true }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("native file picker"));
        assert!(mock.ended);
        assert!(matches!(
            mock.ops.last(),
            Some(PageOp::SetFileChooserIntercept { enabled: false })
        ));
    });
}

#[test]
fn click_that_follows_a_link_after_press_reports_page_changed() {
    crate::platform::block_on(async {
        let mut mock = MockRunner::new(true);
        mock.push_ok(json!({})); // SetFileChooserIntercept(true)
        mock.push_ok(json!({ "handle": "h1" })); // Resolve(10)
        mock.push_ok(json!({ "value": false })); // file-input
        mock.push_ok(json!({ "value": null })); // option-click
        mock.push_ok(json!({})); // ScrollIntoView
        mock.push_ok(json!({ "quads": [[10.0, 10.0, 90.0, 10.0, 90.0, 50.0, 10.0, 50.0]] })); // Geometry
        mock.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
        mock.push_ok(json!({ "node": 10 })); // HitTest matches target
        mock.push_ok(json!({})); // mouseMoved
        mock.push_ok(json!({ "node": 10 })); // still the target after hover
        mock.push_ok(json!({})); // mousePressed -> input_delivered = true
        mock.push_err("Browser preview target changed"); // mouseReleased sees navigation
        let result = execute(
            &mut mock,
            &json!({ "action": "click", "ref": "e1", "noFilePicker": true }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(result["pageChanged"], true);
        assert!(mock.ended);
        assert!(matches!(
            mock.ops.last(),
            Some(PageOp::SetFileChooserIntercept { enabled: false })
        ));
    });
}

#[test]
fn click_only_presses_a_confirmed_target() {
    crate::platform::block_on(async {
        for (scene, allowed) in [
            (ClickScene::Clear, true),
            (ClickScene::Child, true),
            (ClickScene::Covered, false),
            (ClickScene::CoveredOnHover, false),
            (ClickScene::HitTestFailed, false),
            (ClickScene::NoHit, false),
            (ClickScene::MissingVerdict, false),
            (ClickScene::BlockerGone, false),
        ] {
            let mut mock = MockRunner::new(true);
            mock.click_scene = Some(scene);
            let result = execute(
                &mut mock,
                &json!({"action":"click","ref":"e1","noFilePicker":true}),
                Instant::now() + Duration::from_secs(5),
            )
            .await;
            let presses = mock
                .ops
                .iter()
                .filter(|op| match op {
                    PageOp::Pointer(event) => event.kind == "mousePressed",
                    PageOp::Call { function, .. } => *function == "programmatic-click",
                    _ => false,
                })
                .count();
            assert_eq!(presses, usize::from(allowed), "{scene:?}");
            assert_eq!(result.is_ok(), allowed, "{scene:?}: {result:?}");
            assert!(mock.ended);
        }
    });
}

#[test]
fn click_refuses_covered_element_and_stale_ref() {
    crate::platform::block_on(async {
        let mut stale = MockRunner::new(true);
        let err = execute(
            &mut stale,
            &json!({ "action": "click", "ref": "e999" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("Unknown or stale ref"));

        let mut covered = MockRunner::new(true);
        covered.push_ok(json!({})); // SetFileChooserIntercept(true)
        covered.push_ok(json!({ "handle": "h1" })); // Resolve(10)
        covered.push_ok(json!({ "value": null })); // option-click
        covered.push_ok(json!({})); // ScrollIntoView
        covered.push_ok(json!({ "quads": [[10.0, 10.0, 90.0, 10.0, 90.0, 50.0, 10.0, 50.0]] })); // Geometry
        covered.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
        covered.push_ok(json!({ "node": 99 })); // HitTest hits blocker
        covered.push_ok(json!({ "handle": "h1" })); // Resolve(10)
        covered.push_ok(json!({ "handle": "h99" })); // Resolve(99)
        covered.push_ok(json!({ "value": "div \"Modal\"" })); // receives -> blocker
        let err = execute(
            &mut covered,
            &json!({ "action": "click", "ref": "e1" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("covered by div \"Modal\""));
    });
}

#[test]
fn webkit_does_not_report_success_when_the_field_lost_focus() {
    crate::platform::block_on(async {
        let mut mock = MockRunner::new(false);
        mock.push_ok(json!({ "handle": "label" }));
        mock.push_ok(json!({}));
        mock.push_ok(json!({ "handle": "field" }));
        mock.push_ok(json!({ "value": "insert" }));
        mock.push_ok(json!({ "exception": "codenomad:unfocusable" }));
        let error = execute(
            &mut mock,
            &json!({ "action": "type", "ref": "e1", "text": "été" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(error.contains("cannot take focus"), "{error}");
        assert!(mock.ops.contains(&PageOp::InsertText {
            handle: "field".into(),
            text: "été".into(),
        }));
    });
}

#[test]
fn type_and_select_and_press_work_through_closed_ops() {
    crate::platform::block_on(async {
        let mut mock = MockRunner::new(true);
        mock.push_ok(json!({})); // SetFileChooserIntercept(true)
        mock.push_ok(json!({ "handle": "h1" })); // Resolve(10)
        mock.push_ok(json!({})); // ScrollIntoView
        mock.push_ok(json!({ "handle": "f1" })); // field
        mock.push_ok(json!({ "value": "insert" })); // prepare(true)
        mock.push_ok(json!({})); // InsertText
        mock.push_ok(json!({ "value": "hello" })); // read-value
        let typed = execute(
            &mut mock,
            &json!({ "action": "type", "ref": "e1", "text": "hello", "clear": true }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(typed["value"], "hello");

        let mut press_mock = MockRunner::new(true);
        press_mock.push_ok(json!({})); // SetFileChooserIntercept(true)
        press_mock.push_ok(json!({})); // keyDown Enter -> input_delivered = true
        press_mock.push_err("Browser preview target changed"); // keyUp after submit
        let pressed = execute(
            &mut press_mock,
            &json!({ "action": "press", "key": "Enter" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(pressed["pageChanged"], true);
    });
}

#[test]
fn drag_failure_releases_held_pointer_and_modifier_only_press_does_not_claim_delivery() {
    crate::platform::block_on(async {
        // Mid-drag same-document failure releases the held left mouse button in cleanup.
        let mut drag_mock = MockRunner::new(true);
        drag_mock.push_ok(json!({})); // SetFileChooserIntercept(true)
        drag_mock.push_ok(json!({ "quads": [[0.0, 0.0, 20.0, 0.0, 20.0, 20.0, 0.0, 20.0]] })); // Geometry(e1)
        drag_mock.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
        drag_mock.push_ok(json!({ "node": 10 })); // HitTest(e1)
        drag_mock.push_ok(json!({ "quads": [[100.0, 0.0, 120.0, 0.0, 120.0, 20.0, 100.0, 20.0]] })); // Geometry(e2)
        drag_mock.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
        drag_mock.push_ok(json!({ "node": 20 })); // HitTest(e2)
        drag_mock.push_ok(json!({})); // mouseMoved(from)
        drag_mock.push_ok(json!({ "node": 10 })); // still over the drag source
        drag_mock.push_ok(json!({})); // mousePressed(left)
        drag_mock.push_ok(json!({})); // step 1 mouseMoved
        drag_mock.push_err("Browser preview operation failed"); // step 2 fails
        let err = execute(
            &mut drag_mock,
            &json!({ "action": "drag", "ref": "e1", "to": "e2" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("operation failed"));
        assert!(drag_mock.ops.iter().any(|op| matches!(
            op,
            PageOp::Pointer(PointerEvent {
                kind: "mouseReleased",
                button: Some("left"),
                buttons: Some(0),
                ..
            })
        )));

        // Modifier-down followed by same-document failure on main key releases modifiers in reverse order.
        let mut mod_fail = MockRunner::new(true);
        mod_fail.push_ok(json!({})); // SetFileChooserIntercept(true)
        mod_fail.push_ok(json!({})); // Shift rawKeyDown
        mod_fail.push_ok(json!({})); // Control rawKeyDown
        mod_fail.push_err("Browser preview operation failed"); // K rawKeyDown fails
        let err = execute(
            &mut mod_fail,
            &json!({ "action": "press", "key": "Shift+Control+K" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("operation failed"));
        let releases: Vec<&str> = mod_fail
            .ops
            .iter()
            .filter_map(|op| match op {
                PageOp::Keyboard(KeyboardEvent {
                    kind: "keyUp", key, ..
                }) => Some(key.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(releases, vec!["Control", "Shift"]);

        // Modifier-down followed by navigation before main key must NOT report pageChanged: true.
        let mut mod_nav = MockRunner::new(true);
        mod_nav.push_ok(json!({})); // SetFileChooserIntercept(true)
        mod_nav.push_ok(json!({})); // Shift rawKeyDown
        mod_nav.push_err("Browser preview target changed"); // Enter keyDown sees navigation
        let err = execute(
            &mut mod_nav,
            &json!({ "action": "press", "key": "Shift+Enter" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("changed"));

        // Navigation observed during post-press describe propagates pageChanged: true.
        let mut desc_nav = MockRunner::new(true);
        desc_nav.push_ok(json!({})); // SetFileChooserIntercept(true)
        desc_nav.push_ok(json!({})); // Enter keyDown -> input_delivered = true
        desc_nav.push_ok(json!({})); // Enter keyUp
        desc_nav.push_ok(json!({ "handle": "h_focus" })); // active-element
        desc_nav.push_err("Browser preview target changed"); // describe sees navigation
        let moved = execute(
            &mut desc_nav,
            &json!({ "action": "press", "key": "Enter" }),
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(moved["pageChanged"], true);
    });
}
