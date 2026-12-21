use crate::{
    Space, TextRole, layout,
    layout::Layout,
    shell::popover::{
        PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, overlay_chrome,
    },
    tokens,
};
use rune::{El, Key, Mods, Span, Tx, col, text};
use rune_kit::{Placement, popover};
use std::{cell::RefCell, rc::Rc, time::Duration};

const MOUSE_HOLD_SECONDS: f64 = 0.5;

#[derive(Clone, Default)]
pub struct Hints(Rc<RefCell<ActiveHints>>);

#[derive(Default)]
struct ActiveHints {
    hover: Option<String>,
    surface_hover: Option<String>,
    focus: Option<String>,
    focus_wins: bool,
    pinned: Option<String>,
    mouse_press: Option<(String, f64)>,
}

impl Hints {
    pub fn dismiss(&self) -> bool {
        let mut hints = self.0.borrow_mut();
        let shown = hints.hover.is_some()
            || hints.surface_hover.is_some()
            || hints.focus.is_some()
            || hints.pinned.is_some();
        *hints = ActiveHints::default();
        shown
    }

    pub(crate) fn pinned(&self, key: &str) -> bool {
        self.0.borrow().pinned.as_deref() == Some(key)
    }

    pub(crate) fn toggle(&self, key: &str) {
        if self.pinned(key) {
            self.dismiss();
        } else {
            self.pin(key);
        }
    }

    fn pin(&self, key: &str) {
        self.0.borrow_mut().pinned = Some(key.to_owned());
    }
}

struct Layer {
    hints: Hints,
    surfaces: Vec<El>,
}

thread_local! {
    static STATUS_LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
}

/// Attach status popovers outside the panel's scroll clip, including in the floating drawer.
pub fn collect_overlays(hints: &Hints, view: impl FnOnce() -> El) -> (El, Vec<El>) {
    struct Restore(Option<Layer>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STATUS_LAYER.replace(self.0.take());
        }
    }
    let _restore = Restore(STATUS_LAYER.replace(Some(Layer {
        hints: hints.clone(),
        surfaces: Vec::new(),
    })));
    let panel = view();
    let surfaces = STATUS_LAYER
        .take()
        .map_or_else(Vec::new, |layer| layer.surfaces);
    (panel, surfaces)
}

pub(crate) fn push(surface: El) {
    STATUS_LAYER.with_borrow_mut(|layer| {
        if let Some(layer) = layer {
            layer.surfaces.push(surface);
        }
    });
}

fn set_active(slot: &mut Option<String>, key: &str, active: bool) {
    if active {
        *slot = Some(key.to_owned());
    } else if slot.as_deref() == Some(key) {
        *slot = None;
    }
}

pub(crate) fn current_hints() -> Option<Hints> {
    STATUS_LAYER.with_borrow(|scope| scope.as_ref().map(|scope| scope.hints.clone()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HintKind {
    Info,
    Summary,
    Command,
}

fn transient_or_pinned(state: &ActiveHints, key: &str) -> bool {
    let hovered = state.surface_hover.as_ref().or(state.hover.as_ref());
    let transient = if state.focus_wins {
        state.focus.as_ref().or(hovered)
    } else {
        hovered.or(state.focus.as_ref())
    };
    state
        .pinned
        .as_ref()
        .or(transient)
        .is_some_and(|id| id == key)
}

fn hint<S: 'static>(
    key: &str,
    trigger: El,
    hints: &Hints,
    paragraphs: &[(&str, &str)],
    kind: HintKind,
) -> (El, Option<String>) {
    let shown = {
        let state = hints.0.borrow();
        if kind == HintKind::Info {
            // "i" buttons reveal their text on click only, never on hover or focus.
            state.pinned.as_deref() == Some(key)
        } else {
            transient_or_pinned(&state, key)
        }
    };
    let content_key = format!("{key}-content");
    if shown {
        let dark = layout::dark();
        let t = tokens(dark);
        let paragraphs = col()
            .padding(t.space(Space::Md).px())
            .gap(t.space(Space::Xs).px())
            .children(paragraphs.iter().enumerate().map(|(index, &(term, body))| {
                let paragraph = match (term, body) {
                    ("", body) => body.to_owned(),
                    (term, "") => term.to_owned(),
                    (term, body) => format!("{term} - {body}"),
                };
                let paragraph = text(paragraph);
                let paragraph = if term.is_empty() {
                    paragraph
                } else {
                    paragraph.spans(vec![Span::new(0, term.len()).bold()])
                };
                let paragraph = if kind == HintKind::Command && index == 0 {
                    paragraph.dir(rune::Direction::Ltr)
                } else {
                    paragraph
                };
                paragraph
                    .font(t.text(TextRole::Small))
                    .color(t.color("text-primary"))
                    .wrap_anywhere()
            }));
        let hover = hints.clone();
        let hover_key = key.to_owned();
        let content = overlay_chrome(
            col()
                .key(&content_key)
                .max_w(if kind == HintKind::Command {
                    512.0
                } else {
                    320.0
                })
                .shrink()
                .min_w(0.0)
                .min_h(0.0)
                .role("tooltip")
                .preserve_focus_on_press(true)
                .on_background_press(|_: &mut S, tx: &mut Tx| tx.live_only())
                .child(
                    popover::fit_scroll(paragraphs)
                        .key(format!("{content_key}-scroll"))
                        .preserve_focus_on_press(true)
                        .hover_scrollbar(),
                )
                .on_hover_change_any(move |inside, _| {
                    set_active(&mut hover.0.borrow_mut().surface_hover, &hover_key, inside);
                }),
            dark,
            PopoverBorder::Base,
            true,
        );
        push(anchor_surface(
            content,
            key,
            if kind == HintKind::Summary && key == super::goal::SUMMARY_KEY {
                Placement::BottomStart
            } else {
                Placement::Top
            },
            t.popover_gap(),
            None,
            PopoverElevation::Floating,
            PopoverTransition::Identity,
        ));
    }
    let hover_key = key.to_owned();
    let focus_key = key.to_owned();
    let hover = hints.clone();
    let focus = hints.clone();
    // A closed "i" keeps no transient state, so Escape still reaches the surface beneath.
    let transient = kind != HintKind::Info;
    let mut trigger = trigger
        .hover_delays(Duration::from_millis(200), Duration::from_millis(180))
        .on_hover_change_any(move |inside, _| {
            if !transient {
                return;
            }
            let mut state = hover.0.borrow_mut();
            if inside {
                state.focus_wins = false;
            }
            set_active(&mut state.hover, &hover_key, inside);
        })
        .on_focus_change_any(move |inside, tx| {
            let mut state = focus.0.borrow_mut();
            let keyboard_focus = transient && inside && tx.focus_visible();
            if keyboard_focus {
                state.focus_wins = true;
            }
            set_active(&mut state.focus, &focus_key, keyboard_focus);
            if !inside && state.pinned.as_deref() == Some(focus_key.as_str()) {
                set_active(&mut state.pinned, &focus_key, false);
                set_active(&mut state.hover, &focus_key, false);
                set_active(&mut state.surface_hover, &focus_key, false);
            }
        });
    if shown {
        trigger = trigger.described_by(&content_key);
    }
    (trigger, shown.then(|| format!("{content_key}-scroll")))
}

fn scroll_key(scroll: Option<&str>, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    let Some(key) = scroll.filter(|_| event.mods == Mods::default()) else {
        return false;
    };
    match event.key {
        Key::Up | Key::PageUp => tx.scroll_page(key, -1),
        Key::Down | Key::PageDown => tx.scroll_page(key, 1),
        Key::Home => tx.scroll_to_y(key, 0.0),
        Key::End => tx.scroll_to_bottom_instant(key),
        _ => return false,
    }
    true
}

fn summary_hint<S: 'static>(
    key: &str,
    trigger: El,
    body: &str,
    reason: &str,
) -> Result<(El, Hints, Option<String>), El> {
    let Some(hints) = current_hints() else {
        let trigger = trigger.help(body);
        return Err(if reason.is_empty() {
            trigger
        } else {
            trigger.help_row(reason)
        });
    };
    let paragraphs = [("", body), ("", reason)];
    let count = if reason.is_empty() { 1 } else { 2 };
    let (trigger, scroll) = hint::<S>(
        key,
        trigger,
        &hints,
        &paragraphs[..count],
        HintKind::Summary,
    );
    Ok((trigger, hints, scroll))
}

pub(super) fn passive_summary<S: 'static>(key: &str, trigger: El, body: &str, reason: &str) -> El {
    match summary_hint::<S>(key, trigger, body, reason) {
        Ok((trigger, _, scroll)) => {
            trigger.on_key(move |_: &mut S, event, tx| scroll_key(scroll.as_deref(), event, tx))
        }
        Err(fallback) => fallback,
    }
}

/// Summary hint that opens on hover or keyboard focus like `passive_summary` and also supports
/// touch tap, click, Enter, Space and Escape while reusing `scroll_key` for both focus and pin.
pub(super) fn interactive_summary<S: 'static>(
    key: &str,
    trigger: El,
    body: &str,
    reason: &str,
) -> El {
    let (trigger, hints, scroll) = match summary_hint::<S>(key, trigger, body, reason) {
        Ok(parts) => parts,
        Err(fallback) => return fallback,
    };
    let press_key = key.to_owned();
    let press_hints = hints.clone();
    let key_id = key.to_owned();
    let key_hints = hints.clone();
    let toggle: crate::primitives::TxAction<S> = Rc::new(move |_: &mut S, _: &mut Tx| {
        key_hints.toggle(&key_id);
    });
    let dismiss: Option<crate::primitives::TxAction<S>> = scroll.is_some().then(|| {
        let dismiss_hints = hints.clone();
        Rc::new(move |_: &mut S, _: &mut Tx| {
            dismiss_hints.dismiss();
        }) as crate::primitives::TxAction<S>
    });
    let key_handler = crate::primitives::enter_space_or_escape_action(toggle, dismiss);
    trigger
        .on_press(move |_: &mut S, tx: &mut Tx| {
            press_hints.toggle(&press_key);
            if press_hints.pinned(&press_key) {
                tx.focus(&press_key, false);
            }
        })
        .on_key(move |s: &mut S, event, tx| {
            scroll_key(scroll.as_deref(), event, tx) || key_handler(s, event, tx)
        })
}

/// A rich description for a row whose primary action already opens its own detail view.
pub(crate) fn row_hint<S: 'static>(
    key: &str,
    trigger: El,
    heading: &str,
    details: &str,
    activate: Rc<impl Fn(&mut S, &mut Tx) + 'static>,
    kind: HintKind,
) -> El {
    let Some(hints) = current_hints() else {
        return trigger
            .help(format!("{heading}\n{details}"))
            .on_key(crate::primitives::enter_or_space_action(activate));
    };
    let paragraphs: Vec<_> = std::iter::once((heading, ""))
        .chain(details.lines().map(|line| ("", line)))
        .collect();
    let (mut trigger, scroll) = hint::<S>(key, trigger, &hints, &paragraphs, kind);
    if kind == HintKind::Command {
        let secondary_key = key.to_owned();
        let secondary = hints.clone();
        let watch = hints.clone();
        let press_key = key.to_owned();
        trigger = trigger
            .on_secondary_press(move |_: &mut S, _, tx| {
                secondary.toggle(&secondary_key);
                tx.focus(&secondary_key, false);
            })
            .on_any_press(move |_: &mut S, button, point, tx| {
                if button == rune::PointerButton::Primary
                    && (0.0..point.w).contains(&point.x)
                    && (0.0..point.h).contains(&point.y)
                {
                    watch.0.borrow_mut().mouse_press = Some((press_key.clone(), tx.clock()));
                }
            });
    }
    let press_key = key.to_owned();
    let keyboard_key = key.to_owned();
    let shortcut_hints = hints.clone();
    let activate = Rc::new(move |s: &mut S, tx: &mut Tx| {
        let press = hints.0.borrow_mut().mouse_press.take();
        if kind == HintKind::Command
            && tx.press_point().is_some()
            && !tx.touch_tap()
            && press.is_some_and(|(key, start)| {
                key == press_key && tx.clock() - start >= MOUSE_HOLD_SECONDS
            })
        {
            hints.pin(&press_key);
            return;
        }
        hints.dismiss();
        activate(s, tx);
    });
    let activate_key = crate::primitives::enter_or_space_action(activate.clone());
    let trigger = trigger.on_press(move |s: &mut S, tx: &mut rune::Tx| activate(s, tx));
    trigger.on_key(move |s, event, tx| {
        if kind == HintKind::Command
            && event.key == Key::Down
            && event.mods
                == (Mods {
                    alt: true,
                    ..Mods::default()
                })
        {
            shortcut_hints.pin(&keyboard_key);
            return true;
        }
        scroll_key(scroll.as_deref(), event, tx) || activate_key(s, event, tx)
    })
}

pub(crate) fn attach_info_popover<S: 'static>(
    key: &str,
    button: El,
    hints: &Hints,
    paragraphs: &[(&str, &str)],
    open: bool,
    activate: crate::primitives::TxAction<S>,
) -> El {
    let (button, scroll) = hint::<S>(key, button, hints, paragraphs, HintKind::Info);
    let dismiss = open.then(|| {
        let hints = hints.clone();
        Rc::new(move |_: &mut S, _: &mut Tx| {
            hints.dismiss();
        }) as crate::primitives::TxAction<S>
    });
    let key_handler = crate::primitives::enter_space_or_escape_action(activate, dismiss);
    button.on_key(move |s, event, tx| {
        scroll_key(scroll.as_deref(), event, tx) || key_handler(s, event, tx)
    })
}

pub(crate) fn in_status() -> bool {
    STATUS_LAYER.with_borrow(Option::is_some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    #[test]
    fn info_opens_only_on_activation_and_dismisses() {
        #[derive(Default)]
        struct State {
            hints: Hints,
            underlying_escape: bool,
        }
        let mut rt = Runtime::new(
            State::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    let (panel, overlays) = collect_overlays(&s.hints, || {
                        col()
                            .child(
                                crate::info_trigger::structured_tip(
                                    "Permissions",
                                    &[("Supervised", "Asks first.")],
                                    false,
                                    |_: &mut State| {},
                                )
                                .key("info"),
                            )
                            .child(
                                layout::button("Next", false, |_: &mut State| {})
                                    .key("next")
                                    .on_key(|s: &mut State, event, _| {
                                        if event.key == Key::Escape {
                                            s.underlying_escape = true;
                                        }
                                        false
                                    }),
                            )
                    });
                    layout::with_overlays(
                        panel.on_key_preview(|s: &mut State, event, _| {
                            event.key == Key::Escape && s.hints.dismiss()
                        }),
                        overlays,
                    )
                })
            },
            (360.0, 300.0),
            Env::new(false, 1.0),
        );
        rt.on_key = Some(|s, event, _| event.key == Key::Escape && s.hints.dismiss());
        let tooltip = "status-hint-Permissions-content";
        let shown = |rt: &Runtime<State>| {
            rt.elements()
                .iter()
                .any(|element| !element.exiting && element.key.as_deref() == Some(tooltip))
        };
        let key = |key| KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("info", true));
        rt.frame(0.1);
        assert!(!shown(&rt), "keyboard focus alone does not show the hint");
        assert!(
            !rt.state.hints.dismiss(),
            "a focused closed hint holds no state for Escape to dismiss"
        );
        rt.key(key(Key::Enter));
        rt.frame(0.2);
        assert!(rt.state.hints.pinned("status-hint-Permissions"));
        assert!(shown(&rt), "activation shows the hint");
        rt.key(key(Key::Enter));
        rt.frame(0.25);
        assert!(!shown(&rt), "a second activation closes the hint");
        rt.key(key(Key::Text(" ".into())));
        rt.frame(0.26);
        assert!(shown(&rt), "Space activation shows the hint");
        rt.key(key(Key::Text(" ".into())));
        rt.frame(0.265);
        assert!(!shown(&rt), "a second Space activation closes the hint");
        rt.key(key(Key::Enter));
        rt.frame(0.27);
        rt.key(key(Key::Escape));
        rt.frame(0.3);
        assert!(!shown(&rt));

        rt.pointer_down(10.0, 10.0);
        rt.pointer_up(10.0, 10.0);
        rt.frame(0.4);
        assert!(rt.state.hints.pinned("status-hint-Permissions"));
        rt.pointer_down(300.0, 250.0);
        rt.pointer_up(300.0, 250.0);
        rt.frame(0.5);
        assert!(!shown(&rt), "clicking outside dismisses the pinned hint");
        rt.update(|_, tx| tx.focus("next", true));
        rt.frame(0.6);
        rt.pointer_move(10.0, 10.0);
        rt.frame(1.0);
        rt.frame(1.4);
        assert!(!shown(&rt), "pointer hover does not show the hint");
        assert!(!rt.state.underlying_escape);
    }

    #[test]
    fn long_shell_details_scroll_from_the_focused_trigger() {
        type State = (Hints, bool);
        let mut rt = Runtime::new(
            State::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    let (panel, overlays) = collect_overlays(&s.0, || {
                        let command = "printf 'line'\n".repeat(80);
                        col().child(row_hint(
                            "shell",
                            layout::button("Shell", false, |_: &mut State| {}).key("shell"),
                            &command,
                            "Exit code: 0",
                            Rc::new(|s: &mut State, _: &mut Tx| s.1 = true),
                            HintKind::Command,
                        ))
                    });
                    layout::with_overlays(panel, overlays)
                })
            },
            (360.0, 240.0),
            Env::new(false, 1.0),
        );
        let detail_y = |rt: &Runtime<State>| {
            rt.elements()
                .iter()
                .find(|e| e.text.as_deref() == Some("Exit code: 0"))
                .unwrap()
                .rect[1]
        };
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("shell", true));
        rt.frame(0.1);
        let original_y = detail_y(&rt);
        rt.key(KeyEvent {
            key: Key::End,
            mods: Mods::default(),
        });
        rt.frame(0.2);
        assert!(detail_y(&rt) < original_y && detail_y(&rt) < 240.0);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("shell") && e.focused)
        );

        let [x, y, w, h] = rt.presented("shell").unwrap().0;
        let (x, y) = (x + w * 0.5, y + h * 0.5);
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.3);
        rt.frame(0.9);
        rt.touch(1, rune::TouchPhase::Ended, x, y, 1.0);
        rt.frame(1.0);
        assert!(rt.state.0.pinned("shell"));
        assert!(
            !rt.state.1,
            "a long press shows details without opening output"
        );

        rt.touch(2, rune::TouchPhase::Started, x, y, 1.2);
        rt.touch(2, rune::TouchPhase::Ended, x, y, 1.25);
        rt.frame(1.25);
        assert!(rt.state.1, "a tap still opens output");
        assert!(!rt.state.0.pinned("shell"));
    }

    #[test]
    fn pinned_info_preserves_focus_on_surface_press_and_hover_hands_off_to_keyboard() {
        #[derive(Default)]
        struct State {
            hints: Hints,
        }

        let mut rt = Runtime::new(
            State::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    let (panel, overlays) = collect_overlays(&s.hints, || {
                        col()
                            .size(360.0, 260.0)
                            .gap(24.0)
                            .child(
                                crate::info_trigger::structured_tip(
                                    "Details",
                                    &[("Heading", "Scrollable hint body.")],
                                    false,
                                    |_: &mut State| {},
                                )
                                .key("info-btn"),
                            )
                            .child(
                                passive_summary::<State>(
                                    "summary-btn",
                                    layout::button("Summary", false, |_: &mut State| {})
                                        .key("summary-btn"),
                                    "Summary explanation",
                                    "",
                                )
                                .absolute(10.0, 210.0),
                            )
                            .child(
                                layout::button("Outside", false, |_: &mut State| {})
                                    .key("outside-btn")
                                    .absolute(250.0, 210.0),
                            )
                    });
                    layout::with_overlays(
                        panel.on_key_preview(|s: &mut State, event, _| {
                            event.key == Key::Escape && s.hints.dismiss()
                        }),
                        overlays,
                    )
                })
            },
            (360.0, 260.0),
            Env::new(false, 1.0),
        );
        rt.on_key = Some(|s, event, _| event.key == Key::Escape && s.hints.dismiss());
        let shown = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some(key))
        };
        let mut now = 0.0;
        rt.frame(now);

        // Open pinned info popover, press inside it (must stay open), then click outside.
        let (ix, iy) = rt.find("info-btn").expect("info button");
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        now += 0.1;
        rt.frame(now);
        assert!(shown(&rt, "status-hint-Details-content"));

        let (px, py) = rt
            .find("status-hint-Details-content")
            .expect("pinned hint surface");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        now += 0.1;
        rt.frame(now);
        assert!(
            shown(&rt, "status-hint-Details-content"),
            "pressing inside the pinned hint surface must keep focus on its trigger and keep it open"
        );

        let (ox, oy) = rt.find("outside-btn").expect("outside button");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        now += 0.1;
        rt.frame(now);
        assert!(!shown(&rt, "status-hint-Details-content"));

        // Hover opens passive summary tooltip, then keyboard focus keeps it open until Escape.
        let (sx, sy) = rt.find("summary-btn").expect("summary button");
        rt.pointer_move(sx, sy);
        now += 0.05;
        rt.frame(now);
        now += 0.3;
        rt.frame(now);
        assert!(shown(&rt, "summary-btn-content"));

        rt.update(|_, tx| tx.focus("summary-btn", true));
        rt.pointer_move(ox, oy);
        now += 0.05;
        rt.frame(now);
        now += 0.3;
        rt.frame(now);
        assert!(
            shown(&rt, "summary-btn-content"),
            "keyboard focus must keep summary tooltip open after pointer leaves"
        );
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        now += 0.05;
        rt.frame(now);
        assert!(!shown(&rt, "summary-btn-content"));
    }
}
