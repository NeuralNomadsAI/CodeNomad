//! Live Voice Conversation floating dock, consent dialog, and Classic Conversation Mode bar,
//! matching `live-voice-conversation-window.tsx` and `styles/components/live-voice-conversation.css`.
use crate::{
    Space, composer as theme_composer,
    floating_window::{self, FloatingWindow, WindowDrag},
    layout::{self, Layout},
    tokens, window_control,
};
use rune::{El, Icon, Key, KeyEvent, Mods, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use std::rc::Rc;

type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

pub mod icons {
    use rune::Icon;

    pub const VOLUME_2: Icon = Icon {
        name: "live-voice-volume-2",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/></g>"#,
    };

    pub const MIC_OFF: Icon = Icon {
        name: "live-voice-mic-off",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><line x1="2" x2="22" y1="2" y2="22"/><path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2"/><path d="M5 10v2a7 7 0 0 0 12 5"/><path d="M15 9.34V5a3 3 0 0 0-5.68-1.33"/><path d="M9 9v3a3 3 0 0 0 5.12 2.12"/><line x1="12" x2="12" y1="19" y2="22"/></g>"#,
    };

    pub const VOLUME_X: Icon = Icon {
        name: "live-voice-volume-x",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/></g>"#,
    };

    pub const SETTINGS: Icon = Icon {
        name: "live-voice-settings",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></g>"#,
    };

    pub const PAUSE: Icon =
        crate::icons::lucide_24("classic-voice-pause", crate::icons::svg::PAUSE);
}

pub struct TranscriptItem<'a> {
    pub id: u64,
    pub role_label: &'a str,
    pub text: &'a str,
    pub muted: bool,
}

pub struct DockProps<'a> {
    pub title: &'a str,
    pub stop_label: &'a str,
    pub close_label: &'a str,
    pub target_prefix: &'a str,
    pub target_label: &'a str,
    pub status_label: &'a str,
    pub transcript_label: &'a str,
    pub mute_label: &'a str,
    pub interrupt_label: &'a str,
    pub settings_label: &'a str,
    pub active: bool,
    pub live: bool,
    pub failed: bool,
    pub muted: bool,
    pub can_interrupt: bool,
    pub activity_level: f32,
    pub compact: bool,
    pub viewport: [f32; 2],
    pub rows: &'a [TranscriptItem<'a>],
}

pub struct ConsentProps<'a> {
    pub title: &'a str,
    pub target_prefix: &'a str,
    pub target_label: &'a str,
    pub audio_line: &'a str,
    pub text_line: &'a str,
    pub send_line: &'a str,
    pub billing_line: &'a str,
    pub unavailable_line: Option<&'a str>,
    pub cancel_label: &'a str,
    pub confirm_label: &'a str,
    pub compact: bool,
    pub viewport: [f32; 2],
}

pub struct ClassicBarProps<'a> {
    pub title: &'a str,
    pub status: &'a str,
    pub pause_or_resume_label: &'a str,
    pub stop_label: &'a str,
    pub disable_label: &'a str,
    pub paused: bool,
    pub has_active_playback: bool,
    pub compact: bool,
}

fn label_style() -> TextStyle {
    crate::primitives::secondary_label_style()
}

fn title_style() -> TextStyle {
    crate::primitives::secondary_title_style()
}

fn small_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-medium").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

fn divider() -> El {
    crate::primitives::horizontal_divider()
}

fn activate_key<S: 'static>(
    action: Action<S>,
    close: Option<Action<S>>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    crate::primitives::enter_space_or_escape_action(action, close)
}

fn text_action<S: 'static>(
    key: &'static str,
    label: &str,
    primary: bool,
    disabled: bool,
    press: Action<S>,
    close: Option<Action<S>>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let fg = if disabled {
        t.color("text-muted")
    } else if primary {
        t.color("text-inverted")
    } else {
        t.color("text-primary")
    };
    let bg = if primary && !disabled {
        t.color("accent-primary")
    } else {
        t.color("surface-control")
    };
    let min_h = t
        .length(if layout::touch_controls() {
            crate::Length::TouchTarget
        } else {
            crate::Length::Control
        })
        .px();
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .min_h(min_h)
        .px(t.space(Space::Sm).px())
        .center_y()
        .fill(bg)
        .border(1.0, t.color("border-base"))
        .motion(rune::Spring::NONE)
        .child(text(label).font(label_style()).color(fg).a11y_hidden());
    if disabled {
        btn = btn.opacity(t.metric("actionMenuDisabled", "opacity").px());
    } else {
        let click = press.clone();
        btn = btn
            .hover(if primary {
                t.color("accent-hover")
            } else {
                t.color("surface-interactive-hover")
            })
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(activate_key(press, close));
    }
    btn.focus_ring(1.0, -1.0, kit.c.border_focus)
}

fn icon_action<S: 'static>(
    key: &'static str,
    label: &str,
    glyph: &'static Icon,
    pressed: bool,
    disabled: bool,
    press: Action<S>,
    close: Option<Action<S>>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let size = t
        .length(if layout::touch_controls() {
            crate::Length::TouchTarget
        } else {
            crate::Length::Control
        })
        .px();
    let active = pressed && !disabled;
    let fg = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let (bg, hover) = if active {
        t.icon_toggle_active_fills()
    } else {
        (t.color("surface-control"), t.color("surface-hover"))
    };
    let mut btn = el()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .checked(pressed)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .w(size)
        .h(size)
        .center()
        .fill(bg)
        .border(1.0, t.color("border-base"))
        .motion(rune::Spring::NONE)
        .child(icon(glyph, 14.0).color(fg).a11y_hidden());
    if disabled {
        btn = btn.opacity(t.metric("actionMenuDisabled", "opacity").px());
    } else {
        let click = press.clone();
        btn = btn
            .hover(hover)
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(activate_key(press, close));
    }
    btn.focus_ring(1.0, -1.0, kit.c.border_focus)
}

/// Square composer footer toggle button for Voice Conversation (Live or Classic),
/// matching `composer::voice_button` geometry.
pub fn conversation_button<S: 'static>(
    label: &str,
    help: String,
    active: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let size = crate::composer::bar_height();
    let action: Action<S> = Rc::new(press);
    let click = action.clone();
    let active_on = active && !disabled;
    let fg = if disabled {
        t.color("text-muted")
    } else if active_on {
        t.color("text-primary")
    } else {
        t.color("text-secondary")
    };
    let mut btn = el()
        .key("composer-conversation")
        .role("button")
        .label(label)
        .help(help)
        .checked(active)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .w(size)
        .h(size)
        .center()
        .motion(rune::Spring::NONE)
        .child(icon(&icons::VOLUME_2, 16.0).color(fg).a11y_hidden());
    let (active_bg, active_hover) = t.icon_toggle_active_fills();
    if active_on {
        btn = btn.fill(active_bg);
    }
    if disabled {
        btn = btn.opacity(t.metric("actionMenuDisabled", "opacity").px());
    } else {
        btn = btn
            .hover(if active_on {
                active_hover
            } else {
                t.color("surface-hover")
            })
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(activate_key(action, None));
    }
    btn.focus_ring(1.0, -1.0, kit.c.border_focus)
}

fn activity_meter(level: f32) -> El {
    let t = tokens(layout::dark());
    let clamped = level.clamp(0.0, 1.0);
    let weights = [0.45f32, 0.8, 1.0, 0.75, 0.5];
    let mut bars = row().center_y().gap(2.0).a11y_hidden();
    for w in weights {
        let h = (4.0 + clamped * 12.0 * w).clamp(4.0, 16.0);
        bars = bars.child(el().w(2.0).h(h).fill(t.color("accent-primary")));
    }
    bars
}

/// Floating draggable Live Voice Conversation window over the application window.
#[allow(clippy::too_many_arguments)]
pub fn dock<S: 'static>(
    props: DockProps<'_>,
    floating: &FloatingWindow,
    on_drag: impl Fn(&mut S, WindowDrag, &mut Tx) + 'static,
    on_stop: impl Fn(&mut S, &mut Tx) + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
    on_mute: impl Fn(&mut S, &mut Tx) + 'static,
    on_interrupt: impl Fn(&mut S, &mut Tx) + 'static,
    on_settings: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let close_rc: Action<S> = Rc::new(on_close);
    let header_close = close_rc.clone();

    let drag_title = floating_window::drag_surface(
        row()
            .key("live-voice-drag")
            .grow(1.0)
            .min_w(0.0)
            .min_h(28.0)
            .center_y()
            .child(
                text(props.title)
                    .font(title_style())
                    .color(t.color("text-primary"))
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            ),
        on_drag,
    );

    let header = row()
        .key("live-voice-header")
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(drag_title)
        .child(
            row()
                .center_y()
                .separate(Space::Xs)
                .child(text_action(
                    "live-voice-stop",
                    props.stop_label,
                    false,
                    !props.active,
                    Rc::new(on_stop),
                    Some(close_rc.clone()),
                ))
                .child(
                    window_control::close_button(dark, false)
                        .key("live-voice-close")
                        .role("button")
                        .label(props.close_label)
                        .help(props.close_label)
                        .focusable(true)
                        .hover(t.color("surface-hover"))
                        .on_press_tx(move |s, tx| header_close(s, tx))
                        .on_key(activate_key(close_rc.clone(), Some(close_rc.clone()))),
                ),
        );

    let mut status_row = row().center_y().separate(Space::Xs).min_w(0.0);
    if props.live && !props.muted {
        status_row = status_row.child(activity_meter(props.activity_level));
    }
    status_row = status_row.child(
        text(props.status_label)
            .font(label_style())
            .color(if props.failed {
                t.color("status-error")
            } else {
                t.color("text-secondary")
            })
            .role("status")
            .key("live-voice-status"),
    );

    let toolbar = row()
        .key("live-voice-toolbar")
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(
            col()
                .min_w(0.0)
                .grow(1.0)
                .separate(Space::Xs)
                .child(
                    row()
                        .center_y()
                        .separate(Space::Xs)
                        .child(
                            text(props.target_prefix)
                                .font(small_style())
                                .color(t.color("text-muted")),
                        )
                        .child(
                            text(props.target_label)
                                .font(small_style())
                                .color(t.color("text-primary")),
                        ),
                )
                .child(status_row),
        )
        .child(
            row()
                .center_y()
                .separate(Space::Xs)
                .child(icon_action(
                    "live-voice-mute",
                    props.mute_label,
                    &icons::MIC_OFF,
                    props.muted,
                    !props.live,
                    Rc::new(on_mute),
                    Some(close_rc.clone()),
                ))
                .child(icon_action(
                    "live-voice-interrupt",
                    props.interrupt_label,
                    &icons::VOLUME_X,
                    false,
                    !props.can_interrupt,
                    Rc::new(on_interrupt),
                    Some(close_rc.clone()),
                ))
                .child(icon_action(
                    "live-voice-settings",
                    props.settings_label,
                    &icons::SETTINGS,
                    false,
                    false,
                    Rc::new(on_settings),
                    Some(close_rc.clone()),
                )),
        );

    let mut list = col()
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Xs);
    for item in props.rows {
        let mut entry = col()
            .key(format!("live-voice-row-{}", item.id))
            .w_full()
            .min_w(0.0)
            .child(
                text(item.role_label)
                    .font(small_style())
                    .color(t.color("text-muted")),
            );
        if !item.text.is_empty() {
            entry = entry.child(
                text(item.text)
                    .font(label_style())
                    .color(if item.muted {
                        t.color("text-secondary")
                    } else {
                        t.color("text-primary")
                    })
                    .wrap(),
            );
        }
        list = list.child(entry);
    }

    let max_transcript_h = if props.compact { 140.0 } else { 200.0 };
    let transcript = col()
        .key("live-voice-transcript")
        .role("region")
        .label(props.transcript_label)
        .w_full()
        .min_w(0.0)
        .min_h(48.0)
        .max_h(max_transcript_h)
        .fill(t.color("surface-inset"))
        .scroll(ScrollSpec { stick_bottom: true })
        .child(list);

    let margin = t.space(Space::Md).px();
    let vw = if props.viewport[0].is_finite() && props.viewport[0] > 0.0 {
        props.viewport[0]
    } else {
        960.0
    };
    let vh = if props.viewport[1].is_finite() && props.viewport[1] > 0.0 {
        props.viewport[1]
    } else {
        720.0
    };
    let max_width = 30.0 * t.number("font-size-base").px();
    let width = max_width.min((vw - 2.0 * margin).max(0.0));
    let default_top = (vh * 0.12).round().max(margin);
    let default_left = (vw - width - margin).max(margin);
    let [left, top] = floating.pin_in([default_left, default_top], [vw, vh], width, margin);
    let max_height = (vh - 2.0 * margin).max(0.0);
    let panel_escape = close_rc.clone();
    let panel_on_escape = close_rc;
    let panel = floating
        .track_frame::<S>(
            col()
                .key("live-voice-conversation")
                .role("dialog")
                .label(props.title)
                .focus_return("composer-conversation")
                .w(width)
                .max_w(width)
                .max_h(max_height)
                .min_w(0.0)
                .min_h(0.0)
                .fill(t.color("surface-overlay"))
                .border(1.0, t.color("border-base"))
                .on_press(|_: &mut S| {})
                .on_mount(|_: &mut S, tx| tx.focus("live-voice-close", tx.focus_visible()))
                .on_escape(move |s: &mut S, tx| panel_on_escape(s, tx))
                .on_key_preview(move |s: &mut S, event, tx| {
                    if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                        if !tx.key_repeat() {
                            panel_escape(s, tx);
                        }
                        return true;
                    }
                    false
                }),
        )
        .child(header)
        .child(divider())
        .child(toolbar)
        .child(divider())
        .child(transcript);

    k.elevate(panel, &k.elevation.floating)
        .pin(Some(left), Some(top), None, None)
        .unmirrored()
}

/// First-use Live Voice consent confirmation floating window.
pub fn consent_dialog<S: 'static>(
    props: ConsentProps<'_>,
    floating: &FloatingWindow,
    on_drag: impl Fn(&mut S, WindowDrag, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let cancel_rc: Action<S> = Rc::new(on_cancel);
    let body_cancel = cancel_rc.clone();
    let mut body = col()
        .key("live-voice-consent-body")
        .role("region")
        .label(props.title)
        .focusable(true)
        .focus_ring(1.0, -1.0, k.c.border_focus)
        .on_key(move |s: &mut S, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            match event.key {
                Key::Up | Key::PageUp => {
                    tx.scroll_page("live-voice-consent-body", -1);
                    true
                }
                Key::Down | Key::PageDown => {
                    tx.scroll_page("live-voice-consent-body", 1);
                    true
                }
                Key::Home => {
                    tx.scroll_to_y("live-voice-consent-body", 0.0);
                    true
                }
                Key::End => {
                    tx.scroll_to_bottom_instant("live-voice-consent-body");
                    true
                }
                Key::Escape => {
                    body_cancel(s, tx);
                    true
                }
                _ => false,
            }
        })
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .shrink()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Xs)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .center_y()
                .separate(Space::Xs)
                .child(
                    text(props.target_prefix)
                        .font(small_style())
                        .color(t.color("text-muted")),
                )
                .child(
                    text(props.target_label)
                        .font(small_style())
                        .color(t.color("text-primary")),
                ),
        )
        .child(
            text(props.audio_line)
                .font(label_style())
                .color(t.color("text-primary"))
                .wrap(),
        )
        .child(
            text(props.text_line)
                .font(label_style())
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(
            text(props.send_line)
                .font(label_style())
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(
            text(props.billing_line)
                .font(label_style())
                .color(t.color("text-secondary"))
                .wrap(),
        );
    if let Some(unavail) = props.unavailable_line {
        body = body.child(
            text(unavail)
                .font(label_style())
                .color(t.color("status-error"))
                .role("status")
                .wrap(),
        );
    }

    let header = floating_window::drag_surface(
        row()
            .key("live-voice-consent-drag")
            .w_full()
            .min_w(0.0)
            .min_h(28.0)
            .px(t.space(Space::Md).px())
            .py(t.space(Space::Xs).px())
            .center_y()
            .child(
                text(props.title)
                    .font(title_style())
                    .color(t.color("text-primary"))
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            ),
        on_drag,
    );

    let panel_escape = cancel_rc.clone();
    let modal_cancel = cancel_rc.clone();
    let footer = row()
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .justify_end()
        .center_y()
        .separate(Space::Sm)
        .child(
            text_action(
                "live-voice-consent-cancel",
                props.cancel_label,
                false,
                false,
                cancel_rc.clone(),
                Some(cancel_rc.clone()),
            )
            .autofocus(),
        )
        .child(text_action(
            "live-voice-consent-confirm",
            props.confirm_label,
            true,
            false,
            Rc::new(on_confirm),
            Some(cancel_rc),
        ));

    let margin = t.space(Space::Md).px();
    let vw = if props.viewport[0].is_finite() && props.viewport[0] > 0.0 {
        props.viewport[0]
    } else {
        960.0
    };
    let vh = if props.viewport[1].is_finite() && props.viewport[1] > 0.0 {
        props.viewport[1]
    } else {
        720.0
    };
    let max_width = 30.0 * t.number("font-size-base").px();
    let width = max_width.min((vw - 2.0 * margin).max(0.0));
    let default_top = (vh * 0.12).round().max(margin);
    let default_left = (vw - width - margin).max(margin);
    let [left, top] = floating.pin_in([default_left, default_top], [vw, vh], width, margin);
    let max_height = (vh - 2.0 * margin).max(0.0);
    let panel = floating
        .track_frame::<S>(
            col()
                .key("live-voice-consent")
                .role("dialog")
                .label(props.title)
                .focus_return("composer-conversation")
                .modal_tx(true, move |s: &mut S, tx| modal_cancel(s, tx))
                .w(width)
                .max_w(width)
                .max_h(max_height)
                .min_w(0.0)
                .min_h(0.0)
                .shrink()
                .fill(t.color("surface-overlay"))
                .border(1.0, t.color("border-base"))
                .on_press(|_: &mut S| {})
                .on_key_preview(move |s: &mut S, event, tx| {
                    if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                        if !tx.key_repeat() {
                            panel_escape(s, tx);
                        }
                        return true;
                    }
                    false
                }),
        )
        .child(header)
        .child(divider())
        .child(body)
        .child(divider())
        .child(footer);

    k.elevate(panel, &k.elevation.floating)
        .pin(Some(left), Some(top), None, None)
        .unmirrored()
}

/// Compact Classic Conversation Mode bar with global Pause/Resume & Stop playback controls.
pub fn classic_bar<S: 'static>(
    props: ClassicBarProps<'_>,
    on_pause_resume: impl Fn(&mut S, &mut Tx) + 'static,
    on_stop: impl Fn(&mut S, &mut Tx) + 'static,
    on_disable: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let disable_rc: Action<S> = Rc::new(on_disable);
    let close_action = disable_rc.clone();
    let pause_glyph = if props.paused {
        &theme_composer::icons::SEND_PLAY
    } else {
        &icons::PAUSE
    };
    let bar = row()
        .key("classic-conversation-bar")
        .role("region")
        .label(props.title)
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .child(
            row()
                .center_y()
                .separate(Space::Sm)
                .min_w(0.0)
                .grow(1.0)
                .child(
                    icon(&icons::VOLUME_2, 14.0)
                        .color(t.color("accent-primary"))
                        .a11y_hidden(),
                )
                .child(
                    text(props.title)
                        .font(title_style())
                        .color(t.color("text-primary")),
                )
                .child(
                    text(props.status)
                        .font(label_style())
                        .color(t.color("text-secondary"))
                        .role("status")
                        .key("classic-conversation-status"),
                ),
        )
        .child(
            row()
                .center_y()
                .separate(Space::Xs)
                .child(icon_action(
                    "classic-conversation-pause",
                    props.pause_or_resume_label,
                    pause_glyph,
                    props.paused,
                    false,
                    Rc::new(on_pause_resume),
                    Some(disable_rc.clone()),
                ))
                .child(icon_action(
                    "classic-conversation-stop",
                    props.stop_label,
                    &theme_composer::icons::STOP_SQUARE,
                    false,
                    !props.has_active_playback,
                    Rc::new(on_stop),
                    Some(disable_rc.clone()),
                ))
                .child(
                    window_control::close_button(dark, false)
                        .key("classic-conversation-close")
                        .role("button")
                        .label(props.disable_label)
                        .help(props.disable_label)
                        .focusable(true)
                        .hover(t.color("surface-hover"))
                        .on_press_tx(move |s, tx| close_action(s, tx))
                        .on_key(activate_key(disable_rc.clone(), Some(disable_rc))),
                ),
        );

    let pad_x = t
        .space(if props.compact { Space::Sm } else { Space::Md })
        .px();
    col()
        .key("classic-conversation-anchor")
        .w_full()
        .min_w(0.0)
        .px(pad_x)
        .pt(t.space(Space::Xs).px())
        .pb(t.space(Space::Xs).px())
        .child(bar)
}

pub fn stack_above_composer(voice_dock: Option<El>, composer: El) -> El {
    match voice_dock {
        Some(panel) => col()
            .key("composer-with-voice")
            .w_full()
            .min_w(0.0)
            .child(panel)
            .child(composer),
        None => composer,
    }
}
