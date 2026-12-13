//! Shared Info (`i`) trigger for pinned tips and help links.
use crate::{
    Length,
    icon_button::IconButton,
    icons::INFO,
    layout,
    primitives::{TxAction, enter_space_or_escape_action},
    status_panel::overlays,
    tokens,
};
use rune::{El, Tx, icon};
use std::rc::Rc;

const DESKTOP_SIZE: f32 = 20.0;
const ICON_SIZE: f32 = 12.0;

fn trigger_side() -> f32 {
    let t = tokens(layout::dark());
    if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        DESKTOP_SIZE
    }
}

fn build_button<S: 'static>(
    glyph: &'static rune::Icon,
    size: f32,
    label: &str,
    description: &str,
    open: Option<bool>,
    anchor_key: Option<&str>,
    press: TxAction<S>,
) -> El {
    let mut button = match open {
        Some(open) => IconButton::disclosure(glyph, label, open).neutral_treatment(),
        None => IconButton::action(glyph, label),
    };
    button = match anchor_key {
        Some(key) => button.custom_glyph(icon(glyph, size).key(key).a11y_hidden()),
        None => button.icon_size(size),
    };
    button
        .no_help()
        .description(description)
        .size(trigger_side())
        .on_press_rc(press)
        .build()
}

/// Pins Rune's shared anchored help tooltip to an info trigger's glyph while open.
/// Enter and Space toggle the trigger; Escape and focus loss (including clicks outside) dismiss it.
fn pin_help<S: 'static>(btn: El, help: &str, anchor_key: &str, toggle: TxAction<S>) -> El {
    let dismiss = toggle.clone();
    btn.help(help)
        .help_anchor(anchor_key)
        .help_open(true)
        .on_key(enter_space_or_escape_action(toggle.clone(), Some(toggle)))
        .on_focus_change(move |s: &mut S, focused, tx| {
            if !focused {
                dismiss(s, tx);
            }
        })
}

/// Info (`i`) trigger that reveals a pinned plain-text explanation on click, Enter or Space.
pub fn tip<S: 'static>(
    label: &str,
    help: &str,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    if overlays::in_status() {
        let paragraphs: Vec<_> = std::iter::once((label, ""))
            .chain(help.lines().map(|line| ("", line)))
            .collect();
        return structured_tip(label, &paragraphs, open, toggle);
    }
    icon_tip(&INFO, ICON_SIZE, label, help, open, toggle)
}

pub(crate) fn icon_tip<S: 'static>(
    glyph: &'static rune::Icon,
    size: f32,
    label: &str,
    help: &str,
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let toggle: TxAction<S> = Rc::new(move |s, _| toggle(s));
    let btn = build_button(glyph, size, label, help, Some(open), None, toggle.clone());
    if open {
        pin_help(btn, help, "icon", toggle)
    } else {
        btn
    }
}

/// Info (`i`) trigger for structured `(heading, body)` paragraphs (for example Status permissions).
/// Inside a Status overlay scope, attaches a scrollable anchored popover outside the scroll clip;
/// elsewhere pins Rune's shared tooltip with identical keyboard and outside dismissal.
pub fn structured_tip<S: 'static>(
    label: &str,
    paragraphs: &[(&str, &str)],
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let description = paragraphs
        .iter()
        .flat_map(|&(term, body)| [term, body])
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    // Keep the caller's key on the button and anchor the tooltip to its icon.
    let anchor_key = format!("status-hint-{label}");
    let hints = overlays::current_hints();
    let open = hints
        .as_ref()
        .map_or(open, |hints| hints.pinned(&anchor_key));
    let activate: TxAction<S> = {
        let hints = hints.clone();
        let anchor_key = anchor_key.clone();
        Rc::new(move |s: &mut S, _: &mut Tx| match &hints {
            Some(hints) => hints.toggle(&anchor_key),
            None => toggle(s),
        })
    };
    let button = build_button(
        &INFO,
        ICON_SIZE,
        label,
        &description,
        Some(open),
        Some(&anchor_key),
        activate.clone(),
    );
    match hints {
        Some(hints) => {
            overlays::attach_info_popover(&anchor_key, button, &hints, paragraphs, open, activate)
        }
        None if open => pin_help(button, &description, &anchor_key, activate),
        None => button,
    }
}

/// Info (`i`) trigger that opens the relevant help section on click, Enter or Space.
pub fn link<S: 'static>(label: &str, help: &str, open: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    build_button(&INFO, ICON_SIZE, label, help, None, None, Rc::new(open))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime, col};
    use serde_json::Value;

    fn find_a11y<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn a11y_states(node: &Value) -> Vec<&str> {
        node["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }

    fn send_key<S: 'static>(rt: &mut Runtime<S>, key: Key, now: &mut f64) {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(event.clone());
        *now += 0.02;
        rt.frame(*now);
        rt.key_up(event);
        *now += 0.02;
        rt.frame(*now);
    }

    #[test]
    fn tip_structured_tip_and_link_share_glyph_sizing_and_accessible_state() {
        #[derive(Default)]
        struct State {
            tip_open: bool,
            structured_open: bool,
            link_hits: usize,
            touch: bool,
            parent_escapes: usize,
        }

        let mut rt = Runtime::new(
            State::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    layout::with_touch_controls(s.touch, || {
                        col()
                            .child(
                                tip(
                                    "Setting",
                                    "Explains the setting.",
                                    s.tip_open,
                                    |s: &mut State| {
                                        s.tip_open = !s.tip_open;
                                    },
                                )
                                .key("info-tip"),
                            )
                            .child(
                                structured_tip(
                                    "Modes",
                                    &[("Supervised", "Asks first.")],
                                    s.structured_open,
                                    |s: &mut State| s.structured_open = !s.structured_open,
                                )
                                .key("info-structured"),
                            )
                            .child(
                                link(
                                    "Open docs",
                                    "Opens documentation for this setting.",
                                    |s: &mut State, _| s.link_hits += 1,
                                )
                                .key("info-link"),
                            )
                            .child(layout::button("Other", false, |_: &mut State| {}).key("other"))
                    })
                })
            },
            (320.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.on_key = Some(|s, event, _| {
            if event.key == Key::Escape {
                s.parent_escapes += 1;
                return true;
            }
            false
        });
        let mut now = 0.0;
        rt.frame(now);

        let elements = rt.elements();
        let find_el = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
        };
        for key in ["info-tip", "info-structured", "info-link"] {
            let btn = find_el(key);
            assert_eq!(btn.rect[2], DESKTOP_SIZE, "{key} desktop width");
            assert_eq!(btn.rect[3], DESKTOP_SIZE, "{key} desktop height");
            assert_eq!(btn.radius, 0.0, "{key} must stay square");
            assert_eq!(btn.help, None, "{key} must have no hover tooltip at rest");
            let prefix = format!("{}/", btn.path);
            let glyph = elements
                .iter()
                .find(|el| el.path.starts_with(&prefix) && el.rect[2] > 0.0)
                .unwrap_or_else(|| panic!("missing glyph child under {key}"));
            assert_eq!(glyph.text, None, "{key} must use vector icon, not text");
            assert!(
                (glyph.rect[2] - ICON_SIZE).abs() <= 0.5
                    && (glyph.rect[3] - ICON_SIZE).abs() <= 0.5,
                "{key} glyph must be {ICON_SIZE}x{ICON_SIZE}, got {:?}",
                glyph.rect
            );
        }

        let tree = rt.accessibility_json();
        let tip_states = a11y_states(find_a11y(&tree, "info-tip").unwrap());
        assert!(tip_states.contains(&"collapsed"));
        let structured_states = a11y_states(find_a11y(&tree, "info-structured").unwrap());
        assert!(structured_states.contains(&"collapsed"));
        let link_node = find_a11y(&tree, "info-link").unwrap();
        assert_eq!(link_node["name"], "Open docs");
        let link_states = a11y_states(link_node);
        assert!(
            !link_states
                .iter()
                .any(|s| matches!(*s, "collapsed" | "expanded" | "checked" | "unchecked")),
            "help link must be a plain Action without disclosure or toggle state: {link_states:?}"
        );

        // Keyboard activation (Enter, Space), Escape and outside dismissal on tip and structured_tip.
        for (key, read_open) in [
            ("info-tip", (|s: &State| s.tip_open) as fn(&State) -> bool),
            ("info-structured", |s: &State| s.structured_open),
        ] {
            let escapes_before = rt.state.parent_escapes;
            rt.update(|_, tx| tx.focus(key, true));
            now += 0.02;
            rt.frame(now);
            send_key(&mut rt, Key::Escape, &mut now);
            assert_eq!(
                rt.state.parent_escapes,
                escapes_before + 1,
                "{key}: Escape passes through while closed"
            );

            send_key(&mut rt, Key::Enter, &mut now);
            assert!(read_open(&rt.state), "{key}: Enter opens");
            let (active_bg, _) = tokens(true).icon_toggle_active_fills();
            let open_el = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap();
            assert_ne!(
                open_el.fill, active_bg,
                "{key}: neutral treatment when open"
            );
            assert!(
                open_el.help.is_some(),
                "{key}: pinned help attached when open"
            );
            let open_tree = rt.accessibility_json();
            assert!(
                a11y_states(find_a11y(&open_tree, key).unwrap()).contains(&"expanded"),
                "{key}: expanded when open"
            );

            send_key(&mut rt, Key::Escape, &mut now);
            assert!(!read_open(&rt.state), "{key}: Escape closes pinned tip");
            assert_eq!(
                rt.state.parent_escapes,
                escapes_before + 1,
                "{key}: Escape consumed while open"
            );

            send_key(&mut rt, Key::Text(" ".into()), &mut now);
            assert!(read_open(&rt.state), "{key}: Space opens once");
            send_key(&mut rt, Key::Text(" ".into()), &mut now);
            assert!(!read_open(&rt.state), "{key}: Space closes once");

            send_key(&mut rt, Key::Enter, &mut now);
            assert!(read_open(&rt.state));
            rt.update(|_, tx| tx.focus("other", true));
            now += 0.02;
            rt.frame(now);
            assert!(
                !read_open(&rt.state),
                "{key}: focus loss dismisses pinned tip"
            );
        }

        // Help link activates once on click, Enter and Space.
        let (lx, ly) = rt.find("info-link").unwrap();
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        now += 0.02;
        rt.frame(now);
        assert_eq!(rt.state.link_hits, 1);
        rt.update(|_, tx| tx.focus("info-link", true));
        now += 0.02;
        rt.frame(now);
        send_key(&mut rt, Key::Enter, &mut now);
        assert_eq!(rt.state.link_hits, 2);
        send_key(&mut rt, Key::Text(" ".into()), &mut now);
        assert_eq!(rt.state.link_hits, 3);

        // Touch controls use TouchTarget sizing tier on all variants.
        rt.update(|s, _| s.touch = true);
        now += 0.02;
        rt.frame(now);
        let touch_target = tokens(true).length(Length::TouchTarget).px();
        for key in ["info-tip", "info-structured", "info-link"] {
            let btn = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap();
            assert_eq!(btn.rect[2], touch_target, "{key} touch width");
            assert_eq!(btn.rect[3], touch_target, "{key} touch height");
        }
    }

    #[test]
    fn pinned_tip_anchors_to_info_glyph_without_hover_tooltip_at_rest() {
        #[derive(Default)]
        struct State {
            open: bool,
        }

        let mut rt = Runtime::new(
            State::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    col().padding(32.0).child(
                        tip(
                            "Setting",
                            "Explains the setting.",
                            s.open,
                            |s: &mut State| {
                                s.open = !s.open;
                            },
                        )
                        .key("info-tip"),
                    )
                })
            },
            (320.0, 240.0),
            Env::new(true, 1.0),
        );
        // Hovering a closed info trigger never opens a rollover tooltip.
        rt.frame(0.0);
        let (hx, hy) = rt.find("info-tip").expect("info trigger");
        rt.pointer_move(hx, hy);
        rt.frame(rt.help_delay + 0.2);
        assert!(
            rt.help_tooltip().is_none(),
            "closed info trigger must not show a rollover tooltip"
        );

        // Activating the touch-sized trigger pins Rune's HelpLook tooltip anchored to the 12x12 INFO glyph.
        rt.set_touch_controls(true);
        let mut now = 0.0;
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("info-tip", true));
        now += 0.02;
        rt.frame(now);
        send_key(&mut rt, Key::Enter, &mut now);
        assert!(rt.state.open);

        let elements = rt.elements();
        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("info-tip"))
            .expect("info trigger");
        let glyph_prefix = format!("{}/", btn.path);
        let glyph = elements
            .iter()
            .find(|el| el.path.starts_with(&glyph_prefix) && el.rect[2] > 0.0)
            .expect("info glyph");
        let (tip_text, tip_rect) = rt.help_tooltip().expect("pinned tooltip draws");
        assert_eq!(tip_text, "Explains the setting.");
        let expected_top = glyph.rect[1] + glyph.rect[3] + 6.0;
        assert!(
            (tip_rect[1] - expected_top).abs() <= 0.5,
            "pinned tip {tip_rect:?} must anchor to 12x12 glyph {:?} (expected y={expected_top}), not outer touch button {:?}",
            glyph.rect,
            btn.rect
        );
    }
}
