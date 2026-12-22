use super::{
    AutomationBridge, HostIdentity, UiRead, UiTask, WindowDispatcher, automation_compositor,
    windows::SECONDARY,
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
        bridge.mark_ready("window".into(), "document".into());
        Self::with_runtime(bridge, zero_viewport, || {
            Runtime::new(crate::init(), view, (240.0, 160.0), Env::new(true, 1.5))
        })
    }

    fn with_runtime<S: 'static>(
        bridge: &Arc<AutomationBridge>,
        zero_viewport: bool,
        make_runtime: impl FnOnce() -> Runtime<S> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        bridge.set_dispatcher(Arc::new(Dispatcher(tx.clone())));
        bridge.install_compositor_driver();
        let worker_bridge = bridge.clone();
        let wake = tx.clone();
        let worker = thread::spawn(move || {
            let mut compositor = automation_compositor(worker_bridge.clone(), move || {
                let _ = wake.send(Message::Wake);
            });
            let mut rt = make_runtime();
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
                        rt.update_if(|s, tx| task(s, tx));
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
    let line = snapshot
        .lines()
        .find(|line| line.contains(label))
        .unwrap_or_else(|| panic!("Missing {label} in:\n{snapshot}"));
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

#[cfg(not(mobile))]
#[test]
fn settings_is_an_independent_offscreen_target_until_closed() {
    let main = Arc::new(AutomationBridge::default());
    let _main_window = OffscreenLoop::spawn(&main, false);
    main.set_focused(true);
    let registry = &SECONDARY;
    let identity = HostIdentity {
        native_identity: "rune:offscreen".into(),
        run_id: "current".into(),
    };
    let request = |method, params: Value| {
        registry
            .handle(
                &main,
                method,
                &params,
                &identity,
                Instant::now() + Duration::from_secs(8),
                &|| false,
            )
            .unwrap()
    };
    let targets = || {
        request("developer.targets", json!({}))["windows"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(targets().len(), 1);

    let size = rune_theme_codenomad::settings::WINDOW_SIZE;
    let expected_size = [(size.0 * 1.5).round() as u32, (size.1 * 1.5).round() as u32];
    let settings = Arc::new(AutomationBridge::new("settings".into(), "Settings"));
    let settings_window =
        OffscreenLoop::with_runtime(&settings, true, crate::settings::automation_window_fixture);
    let registration = registry.register(settings.clone());
    let open = targets();
    assert_eq!(open.len(), 2);
    let row = &open[1];
    assert_eq!(row["title"], "Settings");
    assert_eq!(row["state"], "open");
    assert_eq!(row["focused"], false);
    assert!(row["target"].as_str().unwrap().contains("/settings/"));

    let execute = |command: Value, document: Option<&Value>| {
        let mut params = json!({
            "windowId":"settings", "windowInstance":row["windowInstance"], "runId":identity.run_id,
            "sessionID":"caller", "command": command,
        });
        if let Some(document) = document {
            params["document"] = document.clone();
        }
        request("developer.execute", params)
    };
    let inspection = execute(json!({"action":"inspect"}), None);
    let snapshot = inspection["snapshot"]
        .as_str()
        .unwrap_or_else(|| panic!("{inspection}"));
    let document = Some(&inspection["document"]);
    assert_eq!(inspection["context"]["windowId"], "settings");
    assert!(inspection["context"].get("sessionId").is_none());
    let shortcuts = ref_for(snapshot, "\"Keyboard shortcuts\"");
    assert_eq!(
        execute(json!({"action":"click","ref":shortcuts}), document),
        json!({})
    );
    let filter = crate::strings::with_locale("en", || crate::strings::t("hotkeys.filter"));
    let after = execute(json!({"action":"inspect", "query":filter}), document);
    assert!(
        after["snapshot"]
            .as_str()
            .unwrap()
            .contains(&format!("\"{filter}\"")),
        "{after}"
    );
    let main_inspection = request("developer.execute", json!({"command":{"action":"inspect"}}));
    assert_eq!(main_inspection["context"]["windowId"], "main");
    let main_snapshot = main_inspection["snapshot"].as_str().unwrap();
    assert!(main_snapshot.contains("Waiting"));
    let main_ref = ref_for(main_snapshot, "\"Click here\"");
    let foreign = execute(json!({"action":"click","ref":main_ref}), document);
    assert!(
        foreign["error"]
            .as_str()
            .unwrap()
            .contains("is no longer in the page"),
        "{foreign}"
    );

    let info = ref_for(snapshot, "\"Info\"");
    assert_eq!(
        execute(json!({"action":"click","ref":info}), document),
        json!({})
    );
    let info_page = execute(
        json!({"action":"inspect", "query":"Sponsor or contribute"}),
        document,
    );
    assert!(
        info_page["snapshot"]
            .as_str()
            .unwrap()
            .contains("Sponsor or contribute")
    );

    let screenshot = execute(json!({"action":"screenshot"}), document);
    assert_eq!(screenshot["image"]["mime"], "image/png", "{screenshot}");
    let png = STANDARD
        .decode(screenshot["image"]["data"].as_str().unwrap())
        .unwrap();
    let cache = ImageCache::new(Arc::new(|| {}));
    assert_eq!(cache.load(png).wait(), Ok(expected_size));
    assert_eq!(targets(), open, "operations leave native focus unchanged");

    let close = execute(json!({"action":"press","key":"Escape"}), document);
    assert!(close.get("error").is_none(), "{close}");
    assert_eq!(targets().len(), 1);
    for action in ["inspect", "screenshot", "click"] {
        assert_eq!(
            execute(json!({"action":action,"ref":shortcuts}), document)["stage"],
            "target"
        );
    }
    let replacement = Arc::new(AutomationBridge::new("settings".into(), "Settings"));
    let _replacement_window = OffscreenLoop::with_runtime(
        &replacement,
        true,
        crate::settings::automation_window_fixture,
    );
    let _replacement = registry.register(replacement);
    drop(registration);
    drop(settings_window);
    assert_ne!(targets()[1]["target"], row["target"]);
    assert_eq!(
        execute(json!({"action":"inspect"}), None)["stage"],
        "target"
    );
    let replacement_selector = |command: Value| {
        request(
            "developer.execute",
            json!({
                "windowId":"settings","windowInstance":targets()[1]["windowInstance"],"command":command,
            }),
        )
    };
    let replacement_snapshot =
        replacement_selector(json!({"action":"inspect", "query":"Keyboard shortcuts"}));
    let ref_after_reopen = ref_for(
        replacement_snapshot["snapshot"].as_str().unwrap(),
        "\"Keyboard shortcuts\"",
    );
    assert_ne!(ref_after_reopen, shortcuts);
    let stale = replacement_selector(json!({"action":"click","ref":shortcuts}));
    assert!(
        stale["error"]
            .as_str()
            .unwrap()
            .contains("is no longer in the page"),
        "{stale}"
    );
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

#[cfg(not(mobile))]
mod hosts_automation {
    use super::*;

    fn check_provider_key(key: &str, expected: &str) {
        let bridge = Arc::new(AutomationBridge::new("settings".into(), "Settings"));
        bridge.mark_ready("window".into(), "doc".into());
        let _loop =
            OffscreenLoop::with_runtime(&bridge, false, crate::settings::automation_window_fixture);
        let run = |command: Value| {
            bridge.handle_request("developer.execute",
            &json!({"windowId":"settings","windowInstance":"window","document":"doc","command":command}),
            &HostIdentity {native_identity:"rune:fixture".into(), run_id:"run".into()},
            Instant::now()+Duration::from_secs(5), &|| false)
        };
        let inspect = || {
            run(json!({"action":"inspect"}))["snapshot"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let initial = inspect();
        let nav = ref_for(&initial, "\"Providers\"");
        assert_eq!(run(json!({"action":"click","ref":nav})), json!({}));
        let snapshot = inspect();
        let id = ref_for(&snapshot, "button \"Web search\"");
        let before = snapshot.lines().find(|line| line.contains(id)).unwrap();
        assert!(before.contains("collapsed"), "{snapshot}");
        let result = run(json!({"action":"press","ref":id,"key":key}));
        let fresh = inspect();
        let after = fresh
            .lines()
            .find(|line| line.contains("button \"Web search\""))
            .unwrap();
        assert_eq!(result["focused"], "button \"Web search\"", "{result}");
        assert!(
            after.contains(expected),
            "key={key}, before={before}, after={after}"
        );
    }

    #[test]
    fn providers_arrow_does_not_toggle() {
        check_provider_key("ArrowDown", "collapsed");
    }

    #[test]
    fn providers_enter_opens_once() {
        check_provider_key("Enter", "expanded");
    }

    #[test]
    fn status_ambiguous_arrow_does_not_toggle() {
        exercise_scene(
            crate::init,
            |s, _| {
                col().children(["Tokens", "Usage"].map(|label| {
                    rune_theme_codenomad::status_panel::status_section_header::<State>(
                        label,
                        label,
                        s.phase == Phase::Ready,
                        None,
                        None,
                        None,
                        "Reorder",
                        false,
                        |s, _| s.phase = Phase::Ready,
                        |_, _, _| {},
                        |_, _, _| {},
                    )
                }))
            },
            |run| {
                let snap = run(json!({"action":"inspect"}));
                let id = ref_for(snap["snapshot"].as_str().unwrap(), "button \"Usage\"");
                let result = run(json!({"action":"press","ref":id,"key":"ArrowDown"}));
                assert_eq!(result["focused"], "button \"Usage\"", "{result}");
                let after = run(json!({"action":"inspect","ref":id}));
                assert!(
                    after["snapshot"].as_str().unwrap().contains("collapsed"),
                    "{after}"
                );
            },
        );
    }

    fn exercise_scene(
        init: fn() -> State,
        view: fn(&State, &mut Cx<State>) -> El,
        test: impl FnOnce(&dyn Fn(Value) -> Value),
    ) {
        let bridge = Arc::new(AutomationBridge::default());
        bridge.mark_ready("window".into(), "doc".into());
        let _loop = OffscreenLoop::with_runtime(&bridge, false, move || {
            Runtime::new(init(), view, (900., 650.), Env::new(true, 1.))
        });
        test(&|command| {
            bridge.handle_request(
                "developer.execute",
                &json!({"command":command,"document":"doc"}),
                &HostIdentity {
                    native_identity: "rune:fixture".into(),
                    run_id: "run".into(),
                },
                Instant::now() + Duration::from_secs(5),
                &|| false,
            )
        });
    }

    #[test]
    fn append_after_select_all() {
        exercise_scene(crate::init, view, |run| {
            let snap = run(json!({"action":"inspect"}));
            let id = ref_for(snap["snapshot"].as_str().unwrap(), "Subject");
            let append = |text| run(json!({"action":"type","text":text,"ref":id,"clear":false}));
            assert_eq!(append("base")["value"], "base");
            assert_eq!(append("!")["value"], "base!");
            let select = run(json!({"action":"press","ref":id,"key":"Mod+A"}));
            assert!(select["error"].is_null(), "{select}");
            let after = append("X");
            assert_eq!(after["value"], "base!X", "focus={select}, result={after}");
        });
    }

    #[test]
    fn press_tab_is_not_click() {
        for keyed in [true, false] {
            fn buttons(s: &State, keyed: bool) -> El {
                let button = layout::button("Test", false, |s: &mut State| s.phase = Phase::Ready);
                col()
                    .child(if keyed { button.key("keyed") } else { button })
                    .child(
                        layout::input(&s.draft)
                            .key("next")
                            .label("Next")
                            .on_edit(|s: &mut State| &mut s.draft),
                    )
                    .child(text(if s.phase == Phase::Ready {
                        "Activated"
                    } else {
                        "Idle"
                    }))
            }
            let scene: fn(&State, &mut Cx<State>) -> El = if keyed {
                |s, _| buttons(s, true)
            } else {
                |s, _| buttons(s, false)
            };
            exercise_scene(crate::init, scene, |run| {
                let snap = run(json!({"action":"inspect"}));
                let id = ref_for(snap["snapshot"].as_str().unwrap(), "Test");
                let result = run(json!({"action":"press","ref":id,"key":"Tab"}));
                let after = run(json!({"action":"inspect"}));
                assert_eq!(
                    result["focused"], "textbox \"Next\"",
                    "keyed={keyed}, result={result}, after={after}"
                );
                assert!(
                    after["snapshot"].as_str().unwrap().contains("Idle"),
                    "keyed={keyed}, before={snap}, result={result}, after={after}"
                );
            });
        }
    }

    #[test]
    fn query_tail() {
        exercise_scene(
            crate::init,
            |_, _| text(format!("prefix {} needle", "a".repeat(130))),
            |run| {
                let wait = run(json!({"action":"wait","text":"needle","timeout":0}));
                assert_eq!(wait["found"], true, "{wait}");
                let query = |q| run(json!({"action":"inspect","query":q}));
                assert!(query("prefix")["snapshot"].as_str().unwrap().contains("[e"));
                let found = query("needle");
                assert!(
                    found["snapshot"].as_str().unwrap().contains("[e"),
                    "wait={wait}, query={found}"
                );
            },
        );
    }

    #[test]
    fn stale_anonymous_ref_after_reorder() {
        exercise_scene(
            crate::init,
            |s, _| {
                let order = if s.phase == Phase::Ready {
                    ["Beta", "Alpha"]
                } else {
                    ["Alpha", "Beta"]
                };
                col()
                    .child(
                        layout::button("Reverse", false, |s: &mut State| s.phase = Phase::Ready)
                            .key("reverse"),
                    )
                    .children(order.map(|name| {
                        layout::button(name, false, move |s: &mut State| {
                            s.chat_title = name.to_owned()
                        })
                    }))
                    .child(text(format!("Chosen: {}", s.chat_title)))
            },
            |run| {
                let before = run(json!({"action":"inspect"}));
                let snap = before["snapshot"].as_str().unwrap();
                let click = |label| run(json!({"action":"click","ref":ref_for(snap,label)}));
                assert_eq!(click("Reverse"), json!({}));
                let result = click("Alpha");
                let after = run(json!({"action":"inspect"}));
                assert!(
                    result["error"]
                        .as_str()
                        .is_some_and(|s| s.contains("is no longer in the page")),
                    "{result}"
                );
                assert!(
                    !after["snapshot"].as_str().unwrap().contains("Chosen: Beta"),
                    "before={before}, click={result}, after={after}"
                );
                assert_ne!(
                    ref_for(snap, "Alpha"),
                    ref_for(after["snapshot"].as_str().unwrap(), "Beta")
                );
            },
        );
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn titlebar_exposes_terminal_for_a_local_workspace() {
        fn fixture() -> State {
            let mut s = crate::init();
            crate::gallery::shell::fixture(&mut s);
            let l = s.screen.launcher_mut().unwrap();
            let mut conn = crate::backend::Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            conn.base = "invalid-url".into();
            l.connection = Some(conn);
            l.set_fixture_host(crate::platform::LocalHost::fixture(|| {
                crate::platform::ManagedRenewal::Denied
            }));
            assert!(crate::shell::workspace_open::can_open(&s));
            s
        }
        exercise_scene(
            fixture,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            |run| {
                let info = run(json!({"action":"inspect","query":"File"}));
                let id = ref_for(info["snapshot"].as_str().unwrap(), "\"File\"");
                assert_eq!(run(json!({"action":"click","ref":id})), json!({}));
                let label = crate::strings::with_locale("en", || {
                    crate::strings::t("window.menu.native.openTerminal")
                });
                let menu = run(json!({"action":"inspect","query":label}));
                let snapshot = menu["snapshot"].as_str().unwrap();
                let item = ref_for(snapshot, &format!("\"{label}\""));
                let line = snapshot.lines().find(|line| line.contains(item)).unwrap();
                assert!(!line.contains(" disabled"), "{snapshot}");
            },
        );
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn multiselect_matches_git_state() {
        fn fixture() -> State {
            use codenomad_client::git::{Change, Diff, Page, Repository, Status, Worktrees};
            let mut s = crate::init();
            let mut conn = crate::backend::Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            conn.session = "fixture".into();
            conn.workspace = "fixture".into();
            let mut ui =
                crate::git::Ui::new(conn, Some("/repo".into()), s.reads.clone(), s.wake.clone());
            ui.load_scene(
                crate::git::Mode::Changes,
                Worktrees {
                    repository: Repository::Git,
                    default_directory: None,
                    non_removable: Default::default(),
                    trees: vec![],
                },
                ["a.rs", "b.rs", "c.rs"]
                    .map(|p| Status {
                        path: p.into(),
                        original_path: None,
                        staged: None,
                        whitespace_only: false,
                        unstaged: Some(Change {
                            kind: "modified".into(),
                            additions: 1,
                            deletions: 0,
                        }),
                    })
                    .to_vec(),
                Page {
                    head: None,
                    commits: vec![],
                    has_more: false,
                },
                "a.rs",
                Diff::Text {
                    before: "a".into(),
                    after: "b".into(),
                },
            );
            s.git.owner = Some(ui);
            s
        }
        exercise_scene(
            fixture,
            |s, _| {
                crate::strings::with_locale("en", || {
                    crate::git::panel(s, 900., rune::el(), Vec::new())
                })
            },
            |run| {
                let inspect = || {
                    run(json!({"action":"inspect"}))["snapshot"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                };
                let before = inspect();
                let id = ref_for(&before, "listbox");
                let values = ["M a.rs +1 −0", "M c.rs +1 −0"];
                let result = run(json!({"action":"select","ref":id,"values":values}));
                let after = inspect();
                assert_eq!(
                    result["selected"],
                    json!(values),
                    "{before}\n{result}\n{after}"
                );
                for label in ["M a.rs +1 −0", "M b.rs +1 −0", "M c.rs +1 −0"] {
                    let row = after
                        .lines()
                        .find(|line| line.contains(&format!("- option \"{label}\"")))
                        .unwrap();
                    assert_eq!(
                        row.contains("selected") || row.contains("pressed"),
                        values.contains(&label),
                        "{result}\n{after}"
                    );
                }
            },
        );
    }
}
