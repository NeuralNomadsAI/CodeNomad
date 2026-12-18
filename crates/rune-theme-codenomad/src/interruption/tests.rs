use super::bounds::non_expanded_layout_with_height;
use super::{history, reference_viewport_height, session_layout, session_surface};
use crate::{
    Space,
    layout::{self, Layout},
};
use rune::{Cx, El};

#[test]
fn short_chat_keeps_send_reachable_with_queue_notices_or_classic_voice() {
    use crate::{composer, live_voice, timeline};
    type Scene = &'static str;
    fn noop(_: &mut Scene, _: &mut rune::Tx) {}
    const SIZE: (f32, f32) = (208.0, 105.0);
    fn view(&extra: &Scene, cx: &mut Cx<Scene>) -> El {
        layout::render(cx, |cx| {
            let t = |key| crate::catalogue::message("de", key).unwrap();
            let recovery = extra == "queued-edit-recovery";
            let error = extra == "queued-prompt-error";
            let bounds =
                session_layout(cx, false, false, false, false, recovery, error, None, None);
            let mut stack = session_surface(bounds);
            if recovery {
                let edit = t("promptQueue.actions.edit");
                let actions = [
                    edit,
                    t("messageItem.actions.copy"),
                    t("promptQueue.actions.cancelEdit"),
                ]
                .map(|label| layout::button_tx(label, false, noop));
                stack = stack.child(
                    rune::col()
                        .key(extra)
                        .w_full()
                        .separate(Space::Xs)
                        .child(crate::form_controls::field_description(&format!(
                            "{edit} · Draft"
                        )))
                        .child(layout::action_row().children(actions)),
                );
            } else if error {
                stack = stack.child(
                    crate::feedback::inline_error(t("promptQueue.error.message")).key(extra),
                );
            }
            let viewport = layout::thin_scroll_bar(history(bounds).child(rune::text("Message")));
            let conversation = timeline::conversation(bounds)
                .child(timeline::transcript_lane_with_controls(viewport, None));
            let editor = layout::composer_field_with_status(
                layout::composer_input(&rune::TextEdit::new("Draft"), ""),
                bounds,
                false,
                |_, _| {},
                None,
                None,
                false,
                None,
            )
            .key("composer");
            let send = composer::send_button("Send", None, "Send".into(), false, false, noop);
            let body = composer::container_base("Prompt")
                .child(composer::editor_slot_focusable(editor, false, false, noop))
                .child(composer::footer_bar(composer::context_row(), send));
            let voice = (extra == "voice").then(|| {
                live_voice::classic_bar(
                    live_voice::ClassicBarProps {
                        title: t("voice.command.conversation"),
                        status: t("voice.live.status.listening"),
                        pause_or_resume_label: "Pause",
                        stop_label: "Stop",
                        disable_label: "Close",
                        paused: false,
                        has_active_playback: false,
                        compact: true,
                    },
                    noop,
                    noop,
                    noop,
                )
            });
            let stack = stack
                .child(timeline::panel(bounds, None, conversation))
                .child(live_voice::stack_above_composer(voice, body));
            timeline::session_with_rail(stack, None)
        })
    }

    let mut rt = rune::Runtime::new("", view, SIZE, rune::Env::default());
    for state in [
        "",
        "queued-edit-recovery",
        "",
        "queued-prompt-error",
        "",
        "voice",
    ] {
        for _ in 0..5 {
            rt.update(|s, tx| {
                *s = state;
                tx.instant();
            });
            rt.frame(0.016);
        }
        rt.update(|_, tx| tx.scroll_to_bottom_instant("session-stack"));
        rt.frame(0.016);
        let elements = rt.elements();
        let send = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("send"))
            .unwrap();
        let [_, y, _, h] = send.visible;
        assert!(
            send.rect[3] > 0.0 && h >= send.rect[3] - 0.5 && y >= -0.5 && y + h <= SIZE.1 + 0.5,
            "{state}: Send {:?}, visible {:?}",
            send.rect,
            send.visible
        );
    }
}

#[test]
fn web_preview_makes_a_short_session_scroll_before_the_guest_disappears() {
    let reader_minimum = Some(crate::web_preview::minimum_session_height(false));
    let short =
        non_expanded_layout_with_height(200.0, 0.0, 400.0, 64.0, 27.0, None, reader_minimum);
    assert!(short.scrolls_stack());

    let roomy =
        non_expanded_layout_with_height(360.0, 0.0, 400.0, 160.0, 27.0, None, reader_minimum);
    assert!(!roomy.scrolls_stack());
    assert!(160.0 - roomy.composer_max >= reader_minimum.unwrap());
}

#[test]
fn reference_viewport_height_tracks_overlay_resizes_content_safe_area_and_zoom() {
    use std::cell::Cell;

    struct Probe {
        visible_height: Option<f32>,
        subtract_safe_bottom: bool,
        zoom: f32,
        out: Cell<Option<f32>>,
    }

    fn view(s: &Probe, cx: &mut Cx<Probe>) -> El {
        if (s.zoom - 1.0).abs() > 1e-4 {
            cx.zoom(s.zoom);
        }
        s.out.set(reference_viewport_height(
            cx,
            s.visible_height,
            s.subtract_safe_bottom,
        ));
        rune::el().size(10.0, 10.0)
    }

    fn sample(
        size: (f32, f32),
        visible_height: Option<f32>,
        subtract_safe_bottom: bool,
        zoom: f32,
        configure: impl FnOnce(&mut rune::Runtime<Probe>),
    ) -> Option<f32> {
        let mut rt = rune::Runtime::new(
            Probe {
                visible_height,
                subtract_safe_bottom,
                zoom,
                out: Cell::new(None),
            },
            view,
            size,
            rune::Env::default(),
        );
        configure(&mut rt);
        rt.frame(0.0);
        rt.state.out.get()
    }

    // Desktop / closed keyboard keeps visible height unchanged.
    assert_eq!(
        sample((390.0, 844.0), Some(764.0), false, 1.0, |_| {}),
        Some(764.0)
    );
    assert_eq!(sample((390.0, 844.0), None, false, 1.0, |_| {}), None);

    // Overlay keyboard (iOS Safari / Chrome Android resizes-visual): 340 px inset.
    assert_eq!(
        sample((390.0, 844.0), Some(424.0), false, 1.0, |rt| {
            rt.set_keyboard_inset(340.0);
        }),
        Some(764.0)
    );
    // Frame 0 before session-shell lays out falls back to unoccluded viewport height.
    assert_eq!(
        sample((390.0, 844.0), None, false, 1.0, |rt| {
            rt.set_keyboard_inset(340.0);
        }),
        Some(844.0)
    );
    // Stale pre-shrink layout height never overshoots unoccluded viewport height.
    assert_eq!(
        sample((390.0, 844.0), Some(764.0), false, 1.0, |rt| {
            rt.set_keyboard_inset(340.0);
        }),
        Some(844.0)
    );

    // Overlay keyboard with visualViewport.offsetTop pan (y = 20, h = 504 -> bottom = 524, loss = 320).
    assert_eq!(
        sample((390.0, 844.0), Some(444.0), false, 1.0, |rt| {
            rt.set_visible_viewport(Some([0.0, 20.0, 390.0, 504.0]));
        }),
        Some(764.0)
    );

    // resizes-content (Firefox Android PWA / Chrome Android resizes-content):
    // window shrinks from 845 to 475, keyboard_inset stays 0, unoccluded retains 845.
    assert_eq!(
        sample((390.0, 475.0), Some(420.0), false, 1.0, |rt| {
            rt.set_unoccluded_viewport_size(Some((390.0, 845.0)));
            rt.set_keyboard_resizes_viewport(true);
        }),
        Some(790.0)
    );
    assert_eq!(
        sample((390.0, 475.0), None, false, 1.0, |rt| {
            rt.set_unoccluded_viewport_size(Some((390.0, 845.0)));
            rt.set_keyboard_resizes_viewport(true);
        }),
        Some(845.0)
    );

    // Native mobile safe_area pads by safe_bottom.max(keyboard_inset): only excess over safe_bottom is added back.
    assert_eq!(
        sample((411.0, 890.0), Some(450.0), true, 1.0, |rt| {
            rt.set_safe_area([48.0, 0.0, 34.0, 0.0]);
            rt.set_keyboard_inset(312.0);
        }),
        Some(728.0)
    );
    assert_eq!(
        sample((411.0, 890.0), Some(728.0), true, 1.0, |rt| {
            rt.set_safe_area([48.0, 0.0, 34.0, 0.0]);
            rt.set_keyboard_inset(20.0);
        }),
        Some(728.0)
    );

    // View zoom divides unoccluded and visible viewports together.
    assert_eq!(
        sample((600.0, 800.0), Some(210.0), false, 2.0, |rt| {
            rt.set_keyboard_inset(300.0);
        }),
        Some(360.0)
    );
}
