use super::*;
use crate::shell::{CONTEXT_METER_KEY, ContextMeterDensity, context_meter_button};
use rune::{Direction, Env, Key, Mods, Runtime, TouchPhase};

#[derive(Default)]
struct App {
    open: bool,
    info_open: bool,
    refreshes: usize,
    cancels: usize,
    closes: usize,
    hovered_prompt: Option<usize>,
    hovered_delta: Option<usize>,
    rtl: bool,
    touch: bool,
}

fn settle(rt: &mut Runtime<App>) {
    rt.frame(0.016);
    rt.frame(0.016);
}

fn sample_body(
    info_open: bool,
    hovered_prompt: Option<usize>,
    hovered_delta: Option<usize>,
) -> InspectorBody<'static> {
    InspectorBody::Ready {
        loading_banner: None,
        error_banner: None,
        window: WindowSummaryView {
            section_title: "Window",
            progress_label: "Measured last prompt",
            progress_value_text: Some("21%".into()),
            ratio: Some(0.21),
            rows: vec![
                ("Measured last prompt", "41,500".into()),
                ("Context limit", "200,000".into()),
            ],
        },
        breakdown: BreakdownView {
            section_title: "Estimated breakdown",
            estimated_total_chip: "Estimated total: 42,000".into(),
            info_label: "About estimated breakdown",
            info_tip: "Measured and estimated totals can differ.",
            info_open,
            empty_label: "No breakdown categories",
            buckets: vec![
                BucketRowView {
                    label: "Files".into(),
                    literal_label: false,
                    count_label: "4 items".into(),
                    tokens_label: "15,000".into(),
                    share: Some(0.36),
                    share_label: Some("36%".into()),
                },
                BucketRowView {
                    label: "future_category".into(),
                    literal_label: true,
                    count_label: "1 item".into(),
                    tokens_label: "500".into(),
                    share: Some(0.01),
                    share_label: Some("1%".into()),
                },
            ],
        },
        cache_compaction: CacheCompactionView {
            section_title: "Cache & compaction",
            compaction_badge: "2 compactions".into(),
            compacted: true,
            rows: vec![
                (
                    "Last prompt",
                    "Read 39,000 · Write 1,500 · Input 1,000".into(),
                ),
                ("Cache misses", "3".into()),
            ],
        },
        steps: StepsView {
            section_title: "Recent steps",
            prompt_series_label: "Prompt",
            delta_series_label: "Delta",
            empty_label: "No step history recorded",
            latest_summary: Some("Latest: 25,000 (-5,000)".into()),
            tail_note: None,
            points: vec![
                StepPointView {
                    label: "#10".into(),
                    prompt: 30_000.0,
                    delta: 30_000.0,
                },
                StepPointView {
                    label: "#12".into(),
                    prompt: 25_000.0,
                    delta: -5_000.0,
                },
            ],
            hovered_prompt,
            hovered_delta,
            locale: "en",
        },
    }
}

#[test]
fn context_meter_button_opens_dialog_and_escape_restores_focus() {
    let mut rt = Runtime::new(
        App::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let trigger = context_meter_button(
                    "Used",
                    "42K",
                    "Avail",
                    "200K",
                    Some(0.21),
                    ContextMeterDensity::Full,
                    "Used: 41,500 / Avail: 200,000 (21%)",
                    "Inspect context usage",
                    s.open,
                    s.touch,
                    |s: &mut App, tx| {
                        s.open = true;
                        tx.focus_when_shown(CLOSE_KEY, tx.focus_visible());
                    },
                );
                let mut layers = Vec::new();
                if s.open {
                    layers.push(dialog(
                        InspectorDialogProps {
                            title: "Context usage",
                            close_label: "Close context usage",
                            refresh_label: "Refresh",
                            cancel_label: "Cancel",
                            loading: false,
                            touch: s.touch,
                            viewport: (360.0, 640.0),
                            focus_return: CONTEXT_METER_KEY,
                            body: sample_body(s.info_open, s.hovered_prompt, s.hovered_delta),
                        },
                        InspectorActions {
                            on_close: Box::new(|s: &mut App, tx| {
                                s.open = false;
                                s.closes += 1;
                                tx.return_focus(CONTEXT_METER_KEY, tx.focus_visible());
                            }),
                            on_refresh: Box::new(|s: &mut App, _| s.refreshes += 1),
                            on_cancel: Box::new(|s: &mut App, _| s.cancels += 1),
                            on_toggle_info: Box::new(|s: &mut App| s.info_open = !s.info_open),
                            on_hover_prompt: Box::new(|s: &mut App, i| s.hovered_prompt = i),
                            on_hover_delta: Box::new(|s: &mut App, i| s.hovered_delta = i),
                            on_key: Box::new(|s: &mut App, event, tx| {
                                if event.mods == Mods::default() && event.key == Key::Escape {
                                    if s.info_open {
                                        s.info_open = false;
                                    } else {
                                        s.open = false;
                                        s.closes += 1;
                                        tx.return_focus(CONTEXT_METER_KEY, tx.focus_visible());
                                    }
                                    return true;
                                }
                                false
                            }),
                        },
                    ));
                }
                let root = col().full_width().full_height().child(trigger);
                let root = if s.rtl {
                    root.dir(Direction::Rtl)
                } else {
                    root
                };
                layout::with_overlays(root, layers)
            })
        },
        (360.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    // Keyboard Enter on focused context meter opens the dialog (focusable via cx.web_focus()).
    rt.update(|_, tx| tx.focus(CONTEXT_METER_KEY, true));
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(CONTEXT_METER_KEY) && el.focused),
        "context-meter must be keyboard-focusable under shared web_focus"
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.state.open, "Enter on context meter must open dialog");

    // Dialog mounts with dialog role and signed delta chart band accessibility.
    let elements = rt.elements();
    let dlg = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(DIALOG_KEY))
        .expect("dialog mounted");
    assert_eq!(dlg.role, "dialog");
    let delta_band = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-inspector-steps-delta-band-1"))
        .expect("signed delta chart band 1 mounted");
    assert_eq!(delta_band.role, "listitem");
    assert!(
        delta_band
            .label
            .as_deref()
            .is_some_and(|l| l.contains("-5K")),
        "negative step delta must remain signed in chart accessibility label: {:?}",
        delta_band.label
    );

    // Escape closes and returns focus to context-meter.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(!rt.state.open);
    assert_eq!(rt.state.closes, 1);
    assert_eq!(rt.presented_focus_key(), Some(CONTEXT_METER_KEY));

    // Reopen via real touch tap in touch RTL mode and verify charts, refresh and close taps.
    rt.set_touch_controls(true);
    rt.update(|s, _| {
        s.rtl = true;
        s.touch = true;
    });
    settle(&mut rt);
    let (mx, my) = rt.find(CONTEXT_METER_KEY).expect("touch context meter");
    rt.touch(1, TouchPhase::Started, mx, my, 0.1);
    rt.touch(1, TouchPhase::Ended, mx, my, 0.12);
    settle(&mut rt);
    assert!(rt.touch_controls(), "touch tap must keep touch mode active");
    assert!(rt.state.open, "touch tap on context meter must open dialog");
    assert!(rt.find(STEPS_PROMPT_CHART_KEY).is_some());
    assert!(rt.find(STEPS_DELTA_CHART_KEY).is_some());

    let (rx, ry) = rt.find(REFRESH_KEY).expect("touch refresh button");
    rt.touch(2, TouchPhase::Started, rx, ry, 0.2);
    rt.touch(2, TouchPhase::Ended, rx, ry, 0.22);
    settle(&mut rt);
    assert_eq!(rt.state.refreshes, 1);
    assert!(rt.state.open, "refresh tap must keep dialog open");

    let (cx, cy) = rt.find(CLOSE_KEY).expect("touch close button");
    rt.touch(3, TouchPhase::Started, cx, cy, 0.3);
    rt.touch(3, TouchPhase::Ended, cx, cy, 0.32);
    settle(&mut rt);
    assert!(
        !rt.state.open,
        "touch tap on close button must close dialog"
    );
    assert_eq!(rt.state.closes, 2);
}

#[test]
fn narrow_mobile_twelve_step_delta_chart_preserves_accessible_steps() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            let points: Vec<StepPointView> = (1..=12)
                .map(|seq| StepPointView {
                    label: format!("#{seq}"),
                    prompt: 10_000.0 + seq as f32 * 1_000.0,
                    delta: if seq % 4 == 0 { -4_000.0 } else { 2_500.0 },
                })
                .collect();
            layout::render(cx, |_| {
                let mut body = sample_body(false, None, None);
                if let InspectorBody::Ready { steps, .. } = &mut body {
                    steps.points = points;
                }
                let dlg = dialog(
                    InspectorDialogProps {
                        title: "Context usage",
                        close_label: "Close context usage",
                        refresh_label: "Refresh",
                        cancel_label: "Cancel",
                        loading: false,
                        touch: true,
                        viewport: (360.0, 640.0),
                        focus_return: CONTEXT_METER_KEY,
                        body,
                    },
                    InspectorActions {
                        on_close: Box::new(|_: &mut (), _| {}),
                        on_refresh: Box::new(|_: &mut (), _| {}),
                        on_cancel: Box::new(|_: &mut (), _| {}),
                        on_toggle_info: Box::new(|_: &mut ()| {}),
                        on_hover_prompt: Box::new(|_: &mut (), _| {}),
                        on_hover_delta: Box::new(|_: &mut (), _| {}),
                        on_key: Box::new(|_: &mut (), _, _| false),
                    },
                );
                layout::with_overlays(col().full_width().full_height(), vec![dlg])
            })
        },
        (360.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    rt.frame(0.016);
    rt.frame(0.016);

    let elements = rt.elements();
    for idx in 0..12 {
        let key = format!("context-inspector-steps-delta-band-{idx}");
        let band = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("missing accessible delta band {key}"));
        assert_eq!(band.role, "listitem");
        let expected_seq = format!("#{}", idx + 1);
        assert!(
            band.label
                .as_deref()
                .is_some_and(|l| l.contains(&expected_seq)),
            "delta band {idx} missing sequence label {expected_seq}: {:?}",
            band.label
        );
    }
    let neg = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-inspector-steps-delta-band-3"))
        .expect("negative delta band 3");
    assert!(
        neg.label.as_deref().is_some_and(|l| l.contains("-4K")),
        "negative delta missing from accessible label: {:?}",
        neg.label
    );
}
