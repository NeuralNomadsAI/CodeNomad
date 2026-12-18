use super::{gesture::plan_pointer_steps, *};
use rune::{Color, Compositor, Cx, El, Env, Runtime, el};

fn native_node<'a>(
    node: &'a rune::rune_json::Value,
    field: &str,
    value: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node[field] == value {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| native_node(child, field, value))
}

fn inspected_target(tree: &rune::rune_json::Value, key: &str) -> LiveTarget {
    let node = native_node(tree, "key", key).unwrap_or_else(|| panic!("missing {key}: {tree}"));
    LiveTarget {
        ref_id: key.into(),
        key: Some(key.into()),
        role: canonical_role(node["role"].as_str().unwrap()).into(),
        slot_name: None,
        disabled: false,
        bounds: None,
        in_modal: false,
    }
}

#[test]
fn hover_resolves_the_unkeyed_search_preview_age_and_worktree() {
    use crate::{layout, timeline::search};

    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                search::preview(
                    "Session",
                    Some("main"),
                    Some("2d".into()),
                    layout::button("Open", false, |_: &mut ()| {}),
                    search::preview_blocks(),
                )
            })
        },
        (480.0, 180.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    for name in ["main", "2d"] {
        let node = native_node(&tree, "name", name).unwrap();
        assert_eq!(node["role"], "label");
        let target = LiveTarget {
            ref_id: name.into(),
            role: canonical_role(node["role"].as_str().unwrap()).into(),
            key: None,
            slot_name: Some(name.into()),
            bounds: Some({
                let b = node["bounds"].as_array().unwrap();
                std::array::from_fn(|i| b[i].as_f64().unwrap() as f32)
            }),
            disabled: false,
            in_modal: false,
        };
        let hover = LivePointerAction::Hover { target };
        plan_pointer_steps(&rt, &hover, &mut VecDeque::new()).unwrap();
    }
}

#[test]
fn drag_accepts_native_splitters_for_panel_and_composer_resize() {
    use crate::shell::Resize;

    #[derive(Default, Debug)]
    struct State {
        moved: bool,
        ended: bool,
    }
    fn view(_: &State, cx: &mut Cx<State>) -> El {
        crate::layout::render(cx, |_| {
            let panel = crate::shell::panel_grip(
                "panel-grip",
                "Resize panel",
                true,
                false,
                false,
                100.0,
                40.0,
                300.0,
                |s: &mut State, event, _| match event {
                    Resize::Move { value, .. } => s.moved |= value > 100.0,
                    Resize::End { cancelled } => s.ended = !cancelled,
                    _ => {}
                },
            );
            let composer = crate::composer::resize_handle(
                "Resize composer",
                false,
                false,
                104.0,
                44.0,
                320.0,
                |s: &mut State, event, _| match event {
                    Resize::Move { travel, .. } => s.moved |= travel > 0.0,
                    Resize::End { cancelled } => s.ended = !cancelled,
                    _ => {}
                },
            );
            rune::row()
                .child(el().size(100.0, 160.0).child(panel))
                .child(
                    rune::col()
                        .child(crate::layout::button("Target", false, |_: &mut State| {}).key("to"))
                        .child(el().h(60.0))
                        .child(el().size(160.0, 60.0).child(composer)),
                )
        })
    }
    for key in ["panel-grip", "composer-resize-handle"] {
        let mut rt = Runtime::new(State::default(), view, (320.0, 200.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let from = inspected_target(&tree, key);
        assert_eq!(from.role, "splitter", "{key}");
        let to = inspected_target(&tree, "to");
        let (tx, _rx) = mpsc::sync_channel(1);
        let mut job = LiveJob::new(
            LiveCommand::Pointer(LivePointerAction::Drag { from, to }),
            tx,
        );
        while advance_live_job(&mut rt, &mut job).unwrap().is_none() {
            rt.frame(0.01);
        }
        assert!(rt.state.moved && rt.state.ended, "{key}: {:?}", rt.state);
    }
}

#[test]
fn a_drag_can_aim_past_the_unzoomed_edge_when_zoomed_out() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            cx.zoom(0.8);
            rune::row()
                .child(el().key("source").size(30.0, 30.0).role("button"))
                .child(el().w(180.0))
                .child(el().key("destination").size(30.0, 30.0).role("button"))
        },
        (200.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let target = |key: &str| LiveTarget {
        ref_id: key.into(),
        role: "button".into(),
        key: Some(key.into()),
        slot_name: None,
        disabled: false,
        bounds: None,
        in_modal: false,
    };
    let action = LivePointerAction::Drag {
        from: target("source"),
        to: target("destination"),
    };
    assert!(rt.find("destination").unwrap().0 > rt.window_viewport().0);
    assert!(plan_pointer_steps(&rt, &action, &mut VecDeque::new()).is_ok());
}

#[test]
fn caption_buttons_use_the_same_hit_testing_as_other_controls() {
    for key in [
        "rune-caption-minimize",
        "rune-caption-maximize",
        "rune-caption-close",
    ] {
        let mut rt = Runtime::new(
            key,
            |key, _| el().key(*key).size(30.0, 30.0).role("button"),
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let target = LiveTarget {
            ref_id: "e1".into(),
            role: "button".into(),
            key: Some(key.into()),
            slot_name: None,
            disabled: false,
            bounds: None,
            in_modal: false,
        };
        for action in [
            LivePointerAction::Click {
                target: target.clone(),
                right_button: false,
            },
            LivePointerAction::Drag {
                from: target.clone(),
                to: target.clone(),
            },
        ] {
            let mut steps = VecDeque::new();
            plan_pointer_steps(&rt, &action, &mut steps).unwrap();
            assert!(!steps.is_empty());
        }
    }
}

#[test]
fn drag_follows_a_target_that_reflows_and_cancels_if_it_disappears() {
    #[derive(Default)]
    struct State {
        shift: f32,
        target_visible: bool,
        anonymous: bool,
        drop: Option<[f32; 2]>,
        cancelled: bool,
    }
    fn view(state: &State, _: &mut Cx<State>) -> El {
        let mut root = rune::col()
            .child(el().key("source").size(50.0, 25.0).role("button").on_drag(
                |s: &mut State, drag, _| {
                    if drag.phase == rune::Phase::Up {
                        s.cancelled = drag.cancelled();
                        if !s.cancelled {
                            s.drop = Some(drag.window_point());
                        }
                    }
                },
            ))
            .child(el().h(state.shift));
        if state.target_visible {
            let target = el().label("Destination").size(50.0, 25.0).role("button");
            root = root.child(if state.anonymous {
                target
            } else {
                target.key("target")
            });
        }
        root
    }
    let target = |key: &str| LiveTarget {
        ref_id: key.into(),
        role: "button".into(),
        key: Some(key.into()),
        slot_name: None,
        disabled: false,
        bounds: None,
        in_modal: false,
    };
    for (remove, anonymous) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut rt = Runtime::new(
            State {
                shift: 25.0,
                target_visible: true,
                anonymous,
                ..State::default()
            },
            view,
            (400.0, 300.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (tx, rx) = mpsc::sync_channel(1);
        let channel = Arc::new(LiveChannel::new());
        let mut compositor = AutomationCompositor::new(channel.clone(), || false, |_| {}, || {});
        let mut to = target("target");
        let destination = |rt: &Runtime<State>| {
            let rect = rt
                .elements()
                .into_iter()
                .find(|el| el.label.as_deref() == Some("Destination") && !el.exiting)
                .unwrap()
                .rect;
            rect
        };
        if anonymous {
            to.key = None;
            to.slot_name = Some("Destination".into());
            to.bounds = Some(destination(&rt));
        }
        channel
            .install_job(LiveJob::new(
                LiveCommand::Pointer(LivePointerAction::Drag {
                    from: target("source"),
                    to,
                }),
                tx,
            ))
            .unwrap();
        let mut wake = |rt: &mut Runtime<State>| {
            compositor.offscreen_wake(rt, None).unwrap();
            compositor.offscreen_wake_finished(rt);
        };
        wake(&mut rt);
        if !anonymous || remove {
            rt.update(|state, tx| {
                state.shift += 100.0;
                state.target_visible = !remove;
                tx.instant();
            });
        }
        while channel.has_live_work() {
            wake(&mut rt);
        }
        let result = rx.try_recv().unwrap();
        if remove {
            assert!(result.unwrap_err().contains("no longer in the page"));
            assert_eq!(rt.state.drop, None);
            assert!(rt.state.cancelled);
        } else {
            assert_eq!(result, Ok(LiveOutcome::Done));
            let [x, y, w, h] = destination(&rt);
            assert_eq!(rt.state.drop, Some([x + w / 2.0, y + h / 2.0]));
        }
    }
}

#[test]
fn unknown_option_error_bounds_count_and_label_and_reports_disabled_options() {
    let long = "é".repeat(100);
    let message = missing_option_error(
        "Missing",
        "e2",
        [
            ("Name", "byName", false),
            ("Activity", "", true),
            (&long, "", false),
        ]
        .into_iter()
        .chain(std::iter::repeat(("Remaining", "id", false)).take(30)),
    );
    assert!(message.starts_with("No option matching \"Missing\" in e2. Available options: "));
    assert!(message.contains("\"Name\" (\"byName\"), \"Activity\" [disabled]"));
    assert!(message.contains(&format!("{}…", "é".repeat(79))));
    assert!(!message.contains(&long));
    assert_eq!(message.matches("\"Remaining\"").count(), 9);
    assert!(message.ends_with(", …"));
}

#[test]
fn pixel_format_conversions_and_png_roundtrip_work() {
    let bgra = vec![0x10, 0x20, 0x30, 0xff, 0x40, 0x50, 0x60, 0x80];
    assert_eq!(
        pixels_to_rgba8(&bgra, 2, 1, "Bgra8UnormSrgb").unwrap(),
        vec![0x30, 0x20, 0x10, 0xff, 0x60, 0x50, 0x40, 0x80]
    );
    let rgba = vec![0xaa, 0xbb, 0xcc, 0xff];
    assert_eq!(
        pixels_to_rgba8(&rgba, 1, 1, "Rgba8UnormSrgb").unwrap(),
        rgba
    );
    let mut f16_buf = Vec::new();
    for bits in [0x3c00u16, 0x0000u16, 0x3800u16, 0x3c00u16] {
        f16_buf.extend_from_slice(&bits.to_le_bytes());
    }
    let converted = pixels_to_rgba8(&f16_buf, 1, 1, "Rgba16Float").unwrap();
    assert_eq!(converted[0], 255);
    assert_eq!(converted[1], 0);
    assert!(converted[2] > 180 && converted[2] < 195);
    assert_eq!(converted[3], 255);

    let word: u32 = 1023 | (512 << 10) | (3 << 30);
    assert_eq!(
        pixels_to_rgba8(&word.to_le_bytes(), 1, 1, "Rgb10a2Unorm").unwrap(),
        vec![255, 127, 0, 255]
    );
    assert!(pixels_to_rgba8(&[0; 16], 2, 2, "UnsupportedFormat").is_err());

    let png = encode_png_bytes(2, 2, &[0x11, 0x22, 0x33, 0xff].repeat(4)).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn live_channel_idle_flags_cancel_and_gpu_release_behave_safely() {
    let channel = LiveChannel::new();
    assert!(!channel.has_live_work());
    // Idle settle is a no-op fast path.
    channel.complete_frame_settled();

    // Installing a job activates flags; cancelling before it starts clears it immediately.
    let (tx, _rx) = mpsc::sync_channel(1);
    let job = LiveJob::new(
        LiveCommand::Wheel {
            target: None,
            fallback_point: None,
            dx: 0.0,
            dy: -10.0,
        },
        tx,
    );
    let cancel = channel.install_job(job).expect("install");
    assert!(channel.has_live_work());
    channel.cancel_job(&cancel);
    assert!(!channel.has_live_work());

    // GPU release fails any pending screenshot and resets flags.
    let (shot_tx, shot_rx) = mpsc::sync_channel(1);
    channel.install_screenshot(shot_tx).expect("install shot");
    assert!(channel.has_live_work());
    channel.on_gpu_released();
    assert!(!channel.has_live_work());
    assert!(shot_rx.try_recv().expect("error reply").is_err());

    // Abort wakes pending jobs cleanly.
    let (job_tx, job_rx) = mpsc::sync_channel(1);
    let job2 = LiveJob::new(
        LiveCommand::Wheel {
            target: None,
            fallback_point: None,
            dx: 0.0,
            dy: -10.0,
        },
        job_tx,
    );
    let _cancel2 = channel.install_job(job2).expect("install job2");
    channel.abort_all("window closed");
    assert!(!channel.has_live_work());
    assert_eq!(
        job_rx.try_recv().expect("abort reply"),
        Err("window closed".to_owned())
    );
}

#[test]
fn click_refuses_a_replacement_at_the_same_bounds() {
    for replace in [false, true] {
        let mut rt = Runtime::new(
            ("A", None),
            |&(key, _), _| {
                rune::col().child(
                    el().key(key)
                        .role("button")
                        .label(key)
                        .size(100.0, 40.0)
                        .on_press(move |s: &mut (&'static str, Option<&'static str>)| {
                            s.1 = Some(key);
                        }),
                )
            },
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let bounds = rt.presented("A").unwrap().0;
        let target = LiveTarget {
            ref_id: "e1".into(),
            role: "button".into(),
            key: Some("A".into()),
            slot_name: None,
            disabled: false,
            bounds: Some(bounds),
            in_modal: false,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let channel = Arc::new(LiveChannel::new());
        let mut compositor = AutomationCompositor::new(channel.clone(), || false, |_| {}, || {});
        let click = LivePointerAction::Click {
            target,
            right_button: false,
        };
        channel
            .install_job(LiveJob::new(LiveCommand::Pointer(click), tx))
            .unwrap();
        if replace {
            rt.update(|s, tx| {
                s.0 = "B";
                tx.instant();
            });
        }
        while channel.has_live_work() {
            compositor.offscreen_wake(&mut rt, None).unwrap();
            compositor.offscreen_wake_finished(&rt);
        }
        let result = rx.try_recv().unwrap();
        assert_eq!(rt.presented(rt.state.0).unwrap().0, bounds);
        if replace {
            assert!(result.unwrap_err().contains("no longer in the page"));
            assert_eq!(rt.state.1, None);
        } else {
            assert_eq!(result, Ok(LiveOutcome::Done));
            assert_eq!(rt.state.1, Some("A"));
        }
    }
}

#[test]
fn click_refuses_a_renamed_anonymous_or_duplicate_key_button() {
    type State = (bool, &'static str, Option<&'static str>);
    fn view(&(duplicate, name, _): &State, _: &mut Cx<State>) -> El {
        let button = |label: &'static str| {
            let button = el()
                .role("button")
                .label(label)
                .size(100.0, 40.0)
                .on_press(move |s: &mut State| s.2 = Some(label));
            if duplicate {
                button.key("action")
            } else {
                button
            }
        };
        rune::col()
            .child(rune::row().child(button("Other")))
            .child(rune::row().child(button(name)))
    }

    for duplicate in [false, true] {
        for current in ["Action \n A", "Action B"] {
            let mut rt = Runtime::new(
                (duplicate, "Action A", None),
                view,
                (200.0, 100.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            let inspected = rt
                .elements()
                .into_iter()
                .find(|el| el.label.as_deref() == Some("Action A"))
                .unwrap();
            let target = LiveTarget {
                ref_id: "e1".into(),
                role: inspected.role.into(),
                key: inspected.key,
                slot_name: inspected.label,
                disabled: false,
                bounds: Some(inspected.rect),
                in_modal: false,
            };
            let (tx, rx) = mpsc::sync_channel(1);
            let channel = Arc::new(LiveChannel::new());
            let mut compositor =
                AutomationCompositor::new(channel.clone(), || false, |_| {}, || {});
            let click = LivePointerAction::Click {
                target,
                right_button: false,
            };
            channel
                .install_job(LiveJob::new(LiveCommand::Pointer(click), tx))
                .unwrap();
            rt.update(|s, tx| {
                s.1 = current;
                tx.instant();
            });
            while channel.has_live_work() {
                compositor.offscreen_wake(&mut rt, None).unwrap();
                compositor.offscreen_wake_finished(&rt);
            }
            let result = rx.try_recv().unwrap();
            if current == "Action B" {
                assert!(result.unwrap_err().contains("no longer in the page"));
                assert_eq!(rt.state.2, None);
            } else {
                assert_eq!(result, Ok(LiveOutcome::Done));
                assert_eq!(rt.state.2, Some(current));
            }
        }
    }
}

#[test]
fn click_requires_a_unique_live_match_for_the_inspected_target() {
    let mut rt = Runtime::new(
        "anonymous",
        |&scene, _| {
            let button = || {
                el().role("button")
                    .size(100.0, 40.0)
                    .on_press(|_: &mut &'static str| {})
            };
            let root = rune::col();
            match scene {
                "anonymous" => root.child(button()),
                "keyed" => root.child(button().key("B")),
                "moved" => root.child(el().h(28.0)).child(button().key("B")),
                "default" => root.child(button().key("B").role("default-button")),
                "keyed-link" => root.child(button().key("B").role("link")),
                "keyed-image" => root.child(button().key("B").role("img")),
                "different-role" => root.child(button().role("link")),
                "ambiguous" => root.child(button().child(button())),
                "duplicate-key" => root
                    .child(rune::row().child(button().key("B")))
                    .child(rune::row().child(button().key("B"))),
                "mixed-roles" => root
                    .child(rune::row().child(button().key("B")))
                    .child(rune::row().child(button().key("B").role("link"))),
                _ => root,
            }
        },
        (200.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let mut target = LiveTarget {
        ref_id: "e1".into(),
        role: "button".into(),
        key: None,
        slot_name: Some(String::new()),
        disabled: false,
        bounds: Some(
            rt.elements()
                .into_iter()
                .find(|e| e.role == "button")
                .unwrap()
                .rect,
        ),
        in_modal: false,
    };
    let mut can_click = |scene: &'static str, target: &LiveTarget| {
        rt.update(|s, tx| {
            *s = scene;
            tx.instant();
        });
        rt.frame(0.0);
        let click = LivePointerAction::Click {
            target: target.clone(),
            right_button: false,
        };
        plan_pointer_steps(&rt, &click, &mut VecDeque::new()).is_ok()
    };
    assert!(can_click("anonymous", &target));
    let mut accepted: Vec<_> = ["keyed", "different-role", "missing", "ambiguous"]
        .into_iter()
        .filter(|scene| can_click(*scene, &target))
        .collect();
    target.key = Some("B".into());
    target.slot_name = None;
    for scene in ["keyed", "moved", "default"] {
        assert!(can_click(scene, &target), "{scene}");
    }
    for scene in ["keyed-link", "duplicate-key", "mixed-roles"] {
        if can_click(scene, &target) {
            accepted.push(scene);
        }
    }
    target.role = "link".into();
    assert!(can_click("keyed-link", &target));
    target.role = "image".into();
    assert!(can_click("keyed-image", &target));
    assert!(accepted.is_empty(), "accepted stale targets: {accepted:?}");
}

#[test]
fn cancelling_mid_click_releases_pressed_pointer_without_running_late_steps() {
    #[derive(Default)]
    struct ClickState {
        presses: usize,
    }
    fn view(_s: &ClickState, _cx: &mut Cx<ClickState>) -> El {
        el().key("btn")
            .size(100.0, 40.0)
            .role("button")
            .label("Action")
            .fill(Color {
                r: 0.2,
                g: 0.3,
                b: 0.5,
                a: 1.0,
            })
            .on_press(|s: &mut ClickState| s.presses += 1)
    }

    let mut rt = Runtime::new(
        ClickState::default(),
        view,
        (200.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let (tx, _rx) = mpsc::sync_channel(1);
    let mut job = LiveJob::new(
        LiveCommand::Pointer(LivePointerAction::Click {
            target: LiveTarget {
                ref_id: "e1".into(),
                role: "button".into(),
                key: Some("btn".into()),
                slot_name: None,
                disabled: false,
                bounds: Some([0.0, 0.0, 100.0, 40.0]),
                in_modal: false,
            },
            right_button: false,
        }),
        tx,
    );
    let cancel = job.cancel_token();

    // Step 1 sends PrimaryDown and records pressed state.
    assert_eq!(advance_live_job(&mut rt, &mut job).unwrap(), None);
    assert!(job.pressed.is_some());
    rt.frame(1.0 / 60.0);

    // Cancel before PrimaryUp: job releases pointer off-target without firing `on_press`.
    cancel.store(true, Ordering::Release);
    assert_eq!(
        advance_live_job(&mut rt, &mut job).unwrap(),
        Some(LiveOutcome::Done)
    );
    rt.frame(1.0 / 60.0);
    assert!(job.pressed.is_none());
    assert!(job.steps.is_empty());
    assert_eq!(
        rt.state.presses, 0,
        "cancelled mid-click must never fire on_press"
    );
}

#[test]
fn cancelling_mid_drag_uses_cancel_pointer_and_live_mode_refuses_host_popup_menus() {
    use rune::{Drag, Phase, PopupItem, PopupMenu, Tx};

    #[derive(Default)]
    struct DragPopupState {
        drag_cancelled: bool,
        popup_picked: bool,
    }
    fn view(_s: &DragPopupState, _cx: &mut Cx<DragPopupState>) -> El {
        rune::row()
            .child(
                el().key("drag")
                    .size(100.0, 40.0)
                    .role("button")
                    .label("Draggable")
                    .fill(Color {
                        r: 0.2,
                        g: 0.3,
                        b: 0.5,
                        a: 1.0,
                    })
                    .on_drag(|s: &mut DragPopupState, d: &mut Drag, _| {
                        if d.phase == Phase::Up && d.cancelled() {
                            s.drag_cancelled = true;
                        }
                    })
                    .on_press(|_s: &mut DragPopupState, tx: &mut Tx| {
                        let menu = PopupMenu::new().item(PopupItem::new("a", "Alpha"));
                        tx.popup_menu(menu, "drag", |st: &mut DragPopupState, _, _| {
                            st.popup_picked = true;
                        });
                    }),
            )
            .child(el().key("drop").size(80.0, 40.0).role("region"))
    }

    let mut rt = Runtime::new(
        DragPopupState::default(),
        view,
        (300.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let from = LiveTarget {
        ref_id: "e1".into(),
        role: "button".into(),
        key: Some("drag".into()),
        slot_name: None,
        disabled: false,
        bounds: Some([0.0, 0.0, 100.0, 40.0]),
        in_modal: false,
    };
    let to = LiveTarget {
        ref_id: "e2".into(),
        role: "region".into(),
        key: Some("drop".into()),
        slot_name: None,
        disabled: false,
        bounds: Some([150.0, 0.0, 80.0, 40.0]),
        in_modal: false,
    };
    let (tx, _rx) = mpsc::sync_channel(1);
    let mut drag_job = LiveJob::new(
        LiveCommand::Pointer(LivePointerAction::Drag { from, to }),
        tx,
    );
    let cancel = drag_job.cancel_token();
    // Down + first Move enter an active drag.
    assert_eq!(advance_live_job(&mut rt, &mut drag_job).unwrap(), None);
    rt.frame(1.0 / 60.0);
    assert_eq!(advance_live_job(&mut rt, &mut drag_job).unwrap(), None);
    rt.frame(1.0 / 60.0);
    // Cancel mid-drag: `cancel_pointer()` emits cancelled Phase::Up without dropping offscreen.
    cancel.store(true, Ordering::Release);
    assert_eq!(
        advance_live_job(&mut rt, &mut drag_job).unwrap(),
        Some(LiveOutcome::Done)
    );
    rt.frame(1.0 / 60.0);
    assert!(rt.state.drag_cancelled);
    assert!(!rt.pressing());

    // Open a host popup menu and verify live mode (`allow_headless_popup = false`) refuses
    // without calling `rt.resolve_popup` or disturbing the popup queue.
    rt.pointer_move(20.0, 20.0);
    rt.pointer_down(20.0, 20.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(20.0, 20.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.popup_menu().is_some());

    let (ptx, _prx) = mpsc::sync_channel(1);
    let mut popup_job = LiveJob::new(
        LiveCommand::ResolvePopup {
            wanted: vec!["Alpha".into()],
            dismiss_on_miss: true,
        },
        ptx,
    );
    let err = advance_live_job_with_mode(&mut rt, &mut popup_job, false).unwrap_err();
    assert!(err.contains("host popup menu"));
    assert!(
        rt.popup_menu().is_some(),
        "live refusal must not call resolve_popup or disturb the native popup queue"
    );
    assert!(!rt.state.popup_picked);
}
