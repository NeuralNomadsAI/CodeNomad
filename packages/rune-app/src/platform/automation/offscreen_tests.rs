use super::{
    AutomationBridge, HostIdentity, UiRead, UiTask, WindowDispatcher, automation_compositor,
};
use crate::{Phase, State};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rune::{Compositor, Cx, El, Env, ImageCache, Runtime, col, text};
use rune_theme_codenomad::layout;
use serde_json::{Value, json};
use std::{
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

enum Message {
    Ui(UiTask),
    Wake,
    Stop,
}

struct Dispatcher(mpsc::Sender<Message>);

impl WindowDispatcher for Dispatcher {
    fn dispatch(&self, task: UiTask) -> bool {
        self.0.send(Message::Ui(task)).is_ok()
    }

    fn read_layout(&self, read: UiRead) -> bool {
        self.dispatch(Box::new(move |state, _| {
            read(state);
            false
        }))
    }
}

struct OffscreenLoop {
    tx: mpsc::Sender<Message>,
    worker: Option<JoinHandle<()>>,
}

impl OffscreenLoop {
    fn spawn(bridge: &Arc<AutomationBridge>, zero_viewport: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        bridge.set_dispatcher(Arc::new(Dispatcher(tx.clone())));
        bridge.install_compositor_driver();
        bridge.mark_ready("window".into(), "document".into());
        let worker_bridge = bridge.clone();
        let wake = tx.clone();
        let worker = thread::spawn(move || {
            let mut compositor = automation_compositor(worker_bridge.clone(), move || {
                let _ = wake.send(Message::Wake);
            });
            let mut rt = Runtime::new(crate::init(), view, (240.0, 160.0), Env::new(true, 1.5));
            rt.window_focus(false);
            // Retain the current viewport without any platform draw callback. Model a zero-size
            // native resize before the very first tool call.
            {
                let _demand = worker_bridge.hold_inspect_demand();
                if compositor.offscreen_wake(&mut rt, None).is_some() {
                    compositor.offscreen_wake_finished(&rt);
                }
            }
            if zero_viewport {
                rt.set_viewport((0.0, 0.0), 2.0);
            }
            while let Ok(message) = rx.recv() {
                match message {
                    Message::Ui(task) => {
                        rt.update_if(task);
                    }
                    Message::Wake => {}
                    Message::Stop => break,
                }
                if compositor.offscreen_wake(&mut rt, None).is_some() {
                    compositor.offscreen_wake_finished(&rt);
                }
            }
        });
        Self {
            tx,
            worker: Some(worker),
        }
    }
}

impl Drop for OffscreenLoop {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Stop);
        match self.worker.take().unwrap().join() {
            Ok(()) => {}
            Err(err) if !thread::panicking() => std::panic::resume_unwind(err),
            Err(_) => {}
        }
    }
}

fn view(state: &State, _: &mut Cx<State>) -> El {
    col()
        .child(
            layout::button("Click here", false, |s: &mut State| {
                s.phase = Phase::Ready;
            })
            .key("click"),
        )
        .child(
            layout::input(&state.draft)
                .key("draft")
                .label("Subject")
                .on_edit(|s: &mut State| &mut s.draft),
        )
        .child(text(if state.phase == Phase::Ready {
            "Clicked"
        } else {
            "Waiting"
        }))
        .child(rune_theme_codenomad::status_panel::status_section_header::<
            State,
        >(
            "usage",
            "Usage",
            state.phase == Phase::Ready,
            None,
            None,
            None,
            "Reorder",
            false,
            |state, _| {
                state.phase = if state.phase == Phase::Ready {
                    Phase::Loading
                } else {
                    Phase::Ready
                };
            },
            |_, _, _| {},
            |_, _, _| {},
        ))
}

fn ref_for<'a>(snapshot: &'a str, label: &str) -> &'a str {
    let line = snapshot.lines().find(|line| line.contains(label)).unwrap();
    let id = &line[line.rfind("[e").unwrap() + 1..];
    id.split_once(']').unwrap().0
}

#[test]
fn press_focuses_status_header_without_toggling_it_until_enter() {
    let bridge = Arc::new(AutomationBridge::default());
    let _window = OffscreenLoop::spawn(&bridge, true);
    let identity = HostIdentity {
        native_identity: "rune:offscreen".into(),
        run_id: "current".into(),
    };
    let execute = |command: Value| {
        let result = bridge.handle_request(
            "developer.execute",
            &json!({"command": command}),
            &identity,
            Instant::now() + Duration::from_secs(5),
            &|| false,
        );
        assert!(result.get("error").is_none(), "{command}: {result}");
        result
    };
    let inspection = execute(json!({"action":"inspect"}));
    let reference = ref_for(inspection["snapshot"].as_str().unwrap(), "button \"Usage\"");
    assert_eq!(
        execute(json!({"action":"press", "ref":reference, "key":"ArrowDown"}))["focused"],
        "button \"Usage\""
    );
    assert_eq!(
        execute(json!({"action":"wait","text":"Waiting","timeout":0}))["found"],
        true
    );
    execute(json!({"action":"press", "ref":reference, "key":"Enter"}));
    assert_eq!(
        execute(json!({"action":"wait","text":"Clicked","timeout":0}))["found"],
        true
    );
}

fn exercise(zero_viewport: bool) {
    let bridge = Arc::new(AutomationBridge::default());
    let _window = OffscreenLoop::spawn(&bridge, zero_viewport);
    let identity = HostIdentity {
        native_identity: "rune:offscreen".into(),
        run_id: "current".into(),
    };
    let execute = |command: Value| {
        let result = bridge.handle_request(
            "developer.execute",
            &json!({"command": command}),
            &identity,
            Instant::now() + Duration::from_secs(5),
            &|| false,
        );
        assert!(result.get("error").is_none(), "{command}: {result}");
        result
    };
    let first = execute(json!({"action":"inspect"}));
    let snapshot = first["snapshot"].as_str().unwrap();
    assert!(snapshot.contains("Waiting"), "{snapshot}");
    execute(json!({"action":"click","ref":ref_for(snapshot, "\"Click here\"")}));
    assert_eq!(
        execute(json!({"action":"wait","text":"Clicked","timeout":0}))["found"],
        true
    );
    let typed = execute(
        json!({"action":"type","ref":ref_for(snapshot, "\"Subject\""),"text":"offscreen value"}),
    );
    assert_eq!(typed["value"], "offscreen value");
    assert_eq!(
        execute(json!({"action":"wait","text":"offscreen value","timeout":500}))["found"],
        true
    );
    let capture = execute(json!({"action":"screenshot"}));
    assert_eq!(capture["image"]["mime"], "image/png");
    let png = STANDARD
        .decode(capture["image"]["data"].as_str().unwrap())
        .unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let cache = ImageCache::new(Arc::new(|| {}));
    let image = cache.load(png);
    assert_eq!(image.wait(), Ok([360, 240]));
    assert!(!bridge.active_window().unwrap().focused);
}

#[test]
fn inspect_act_wait_and_capture_when_window_gets_no_redraw_event() {
    exercise(false);
}

#[test]
fn inspect_act_wait_and_capture_at_last_size_and_scale_when_minimized_to_zero() {
    exercise(true);
}

#[test]
fn restored_window_answers_wait_immediately_after_its_reconnect_inspection() {
    let bridge = Arc::new(AutomationBridge::default());
    let _window = OffscreenLoop::spawn(&bridge, true);
    let next = HostIdentity {
        native_identity: "rune:offscreen".into(),
        run_id: "successor".into(),
    };
    let receipt = json!({
        "nativeIdentity": next.native_identity,
        "runId": "predecessor",
        "windowId": "main",
        "windowInstance": "old-window",
        "restartId": "7c3e5066-017d-4ce1-a371-187ac459c4b2",
    });
    let at = Instant::now();
    bridge.set_previous_restart(
        super::restart::DeveloperRestart::parse(&receipt).unwrap(),
        at,
    );
    let expires = at + Duration::from_secs(5);
    let status = bridge
        .handle_protocol_request("developer.reconnect", &receipt, &next, expires, &|| false)
        .unwrap();
    assert_eq!(status["status"]["state"], "ready");
    let context = json!({
        "runId": status["status"]["runId"],
        "windowId": status["status"]["windowId"],
        "windowInstance": status["status"]["windowInstance"],
        "sessionID": "ses_relaunch_fixture",
        "command": { "action": "inspect" },
    });
    let inspection =
        bridge.handle_request("developer.execute", &context, &next, expires, &|| false);
    let mut follow_up = context;
    follow_up["document"] = inspection["document"].clone();
    follow_up["command"] = json!({"action":"wait","text":"Waiting","timeout":0});
    let result = bridge.handle_request("developer.execute", &follow_up, &next, expires, &|| false);
    assert_eq!(result["found"], true, "{result}");
}

#[test]
fn a_status_header_ref_keeps_its_section_when_neighbors_reorder() {
    use super::snapshot::CapturedTree;
    use rune_theme_codenomad::automation::{
        LiveCommand, LiveJob, LivePointerAction, advance_live_job,
    };
    use rune_theme_codenomad::status_panel::status_section_header;

    type Status = (bool, Option<&'static str>);
    fn status_view(state: &Status, _: &mut Cx<Status>) -> El {
        let sections = if state.0 {
            ["Permissions", "Tokens", "Usage"]
        } else {
            ["Permissions", "Usage", "Tokens"]
        };
        col().children(sections.map(|section| {
            status_section_header::<Status>(
                section,
                section,
                false,
                None,
                None,
                None,
                "Reorder",
                false,
                move |state, _| state.1 = Some(section),
                |_, _, _| {},
                |_, _, _| {},
            )
        }))
    }
    let mut rt = Runtime::new(
        (false, None),
        status_view,
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let old = CapturedTree::from_accessibility_json(&rt.accessibility_json()).unwrap();
    let usage = old
        .resolve_ref_target("e1", "status-trigger:status-section-header-Usage")
        .unwrap();
    assert_eq!(usage.name, "Usage");
    let still_pending = super::to_live_target(&usage);
    rt.update(|state, tx| {
        state.0 = true;
        tx.instant();
    });
    rt.frame(0.0);
    let new = CapturedTree::from_accessibility_json(&rt.accessibility_json()).unwrap();
    let moved = new
        .resolve_ref_target(&usage.ref_id, &usage.identity)
        .unwrap();
    assert_eq!(moved.name, "Usage");
    assert!(moved.bounds.unwrap()[1] > usage.bounds.unwrap()[1]);
    let (reply, _) = mpsc::sync_channel(1);
    let mut click = LiveJob::new(
        LiveCommand::Pointer(LivePointerAction::Click {
            target: still_pending,
            right_button: false,
        }),
        reply,
    );
    while advance_live_job(&mut rt, &mut click).unwrap().is_none() {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.1, Some("Usage"));
}
