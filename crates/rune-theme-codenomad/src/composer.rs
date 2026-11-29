//! Composer container, single-row context footer, and icon action buttons matching Solid PromptInput.
#[path = "composer_aside.rs"]
pub mod aside;
use crate::{
    Length, Space,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Key, KeyEvent, Mods, ScrollSpec, TextStyle, Tx, col, el, row, text};
use std::rc::Rc;

type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

pub mod icons {
    use rune::Icon;

    pub const SEND_PLAY: Icon = Icon {
        name: "composer-send-play",
        view: 24.0,
        body: r#"<polygon fill="currentColor" stroke="none" points="6,4 20,12 6,20"/>"#,
    };

    pub const STOP_SQUARE: Icon = Icon {
        name: "composer-stop-square",
        view: 20.0,
        body: r#"<rect fill="currentColor" stroke="none" x="4" y="4" width="12" height="12"/>"#,
    };

    pub const SHELL_PROMPT: Icon = Icon {
        name: "composer-shell-prompt",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 7l5 4-5 4"/><path d="M13 16h6"/></g>"#,
    };

    pub const MORE_HORIZONTAL: Icon = Icon {
        name: "composer-more-horizontal",
        view: 24.0,
        body: r#"<g fill="currentColor" stroke="none"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></g>"#,
    };

    pub const CHEVRON_DOWN: Icon = Icon {
        name: "composer-chevron-down",
        view: 24.0,
        body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="m6 9 6 6 6-6"/>"#,
    };

    pub const MIC: Icon = Icon {
        name: "composer-mic",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/></g>"#,
    };

    pub const COPY: Icon = Icon {
        name: "composer-copy",
        view: 24.0,
        body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></g>"#,
    };

    pub const SCROLL_TO_FIRST: Icon = Icon {
        name: "composer-scroll-first",
        view: 10.0,
        body: r#"<path fill="currentColor" stroke="none" d="M0 0h10v1.6H0zM5 3l5 7H0z"/>"#,
    };

    pub const SCROLL_TO_LATEST: Icon = Icon {
        name: "composer-scroll-latest",
        view: 10.0,
        body: r#"<path fill="currentColor" stroke="none" d="M0 8.4h10V10H0zM5 7 0 0h10z"/>"#,
    };
}

pub const PREFIX_HIDE_BREAKPOINT: f32 = 640.0;
pub const COMPACT_PADDING_BREAKPOINT: f32 = 460.0;

#[derive(Clone, Debug)]
pub struct WorktreeBarContext {
    pub prefix: String,
    pub workspace_label: String,
    pub is_root: bool,
    pub show_prefix: bool,
    pub compact_icon_only: bool,
}

thread_local! {
    static WORKTREE_BAR: std::cell::RefCell<Option<(WorktreeBarContext, bool)>> =
        const { std::cell::RefCell::new(None) };
}

pub fn with_worktree_bar(context: WorktreeBarContext, render: impl FnOnce() -> El) -> Option<El> {
    struct Restore(Option<(WorktreeBarContext, bool)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            WORKTREE_BAR.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let previous = WORKTREE_BAR.with(|slot| slot.borrow_mut().replace((context, false)));
    let _restore = Restore(previous);
    let el = render();
    let rendered = WORKTREE_BAR.with(|slot| slot.borrow().as_ref().is_some_and(|(_, used)| *used));
    rendered.then_some(el)
}

pub const WORKTREE_TRIGGER: &str = "session-worktree-trigger";
pub const WORKTREE_MENU: &str = "session-worktree-menu";
pub const WORKTREE_CREATE: &str = "session-worktree-create";

pub fn in_worktree_bar() -> bool {
    WORKTREE_BAR.with(|slot| slot.borrow().is_some())
}

pub(crate) fn worktree_bar_context() -> Option<WorktreeBarContext> {
    WORKTREE_BAR.with(|slot| {
        let mut guard = slot.borrow_mut();
        let (ctx, used) = guard.as_mut()?;
        *used = true;
        Some(ctx.clone())
    })
}

pub(crate) fn bar_height() -> f32 {
    tokens(layout::dark()).length(Length::Control).px()
}

fn disabled_opacity() -> f32 {
    tokens(layout::dark())
        .metric("actionMenuDisabled", "opacity")
        .px()
}

fn xs_regular() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-regular").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

fn horizontal_rule(color_token: &str) -> El {
    let t = tokens(layout::dark());
    el().w_full().h(1.0).fill(t.color(color_token))
}

pub fn context_divider() -> El {
    let t = tokens(layout::dark());
    el().w(1.0).h(bar_height()).fill(t.color("border-divider"))
}

/// Full-width composer container with a 1 px top border and `--surface-field` background.
pub fn container(label: &str) -> El {
    container_with_top(
        label,
        horizontal_rule("border-base").key("composer-top-rule"),
    )
}

/// Full-width composer container topped by a custom resize handle.
pub fn container_with_resize(label: &str, handle: El) -> El {
    container_with_top(label, handle)
}

fn container_with_top(label: &str, top: El) -> El {
    let t = tokens(layout::dark());
    col()
        .key("session-composer")
        .role("group")
        .label(label)
        .w_full()
        .fill(t.color("surface-field"))
        .child(top)
}

/// Pointer drag lifecycle delivered by `resize_handle` without exposing raw Rune drag types.
#[derive(Clone, Copy, Debug)]
pub enum ResizeGesture {
    Down { clicks: u32 },
    Move { dy: f32 },
    Up { cancelled: bool },
}

/// Interactive horizontal resize handle above the composer input (`CO5`).
pub fn resize_handle<S: 'static>(
    title: &str,
    disabled: bool,
    resizing: bool,
    on_resize: impl Fn(&mut S, ResizeGesture, &mut f32, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let grip_color = if resizing {
        t.color("accent-primary")
    } else {
        t.color("border-strong")
    };
    let rule_color = if resizing {
        t.color("accent-primary")
    } else {
        t.color("border-base")
    };
    let mut handle = col()
        .key("composer-resize-handle")
        .role("separator")
        .label(title)
        .help(title)
        .w_full()
        .h(7.0)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .motion(rune::Spring::NONE)
        .child(el().w_full().h(1.0).fill(rule_color))
        .child(
            row().w_full().grow(1.0).center().child(
                el().w(if resizing { 48.0 } else { 32.0 })
                    .h(2.0)
                    .fill(grip_color)
                    .opacity(if disabled {
                        disabled_opacity()
                    } else if resizing {
                        1.0
                    } else {
                        0.7
                    })
                    .a11y_hidden(),
            ),
        );
    if !disabled {
        handle = handle
            .cursor(rune::Cursor::ResizeNs)
            .hover(t.color("surface-interactive-hover"))
            .on_drag(move |s: &mut S, drag: &mut rune::Drag, tx: &mut Tx| {
                let gesture = match drag.phase {
                    rune::Phase::Down => ResizeGesture::Down {
                        clicks: drag.clicks,
                    },
                    rune::Phase::Move => ResizeGesture::Move { dy: drag.dy },
                    rune::Phase::Up => ResizeGesture::Up {
                        cancelled: drag.cancelled(),
                    },
                };
                on_resize(s, gesture, &mut drag.data, tx);
            })
            .on_key(on_key);
    }
    handle.focus_ring(1.0, -1.0, kit.c.border_focus)
}

/// Wrapped attachments bar placed above the text input field.
pub fn attachments_bar() -> El {
    let t = tokens(layout::dark());
    row()
        .key("composer-attachments")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Xs)
}

pub fn attachments_section(bar: El) -> El {
    col()
        .key("composer-attachments-section")
        .w_full()
        .child(bar)
        .child(horizontal_rule("border-divider"))
}

/// Padded writing-area wrapper around the prompt editor matching Solid's input breathing room
/// and preserving `interruption::session_layout`'s composer chrome reserve.
pub fn editor_slot_focusable<S: 'static>(
    editor: El,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    col()
        .key("composer-editor-slot")
        .w_full()
        .content_direction()
        .px(t.space(Space::Md).px())
        .pt(t.space(Space::Xxs).px())
        .pb(t.space(Space::Lg).px() + t.space(Space::Xxs).px())
        .on_press_tx(on_press)
        .child(editor)
}

/// Compact stably keyed wrapper for inline notices and validation errors.
pub fn notice_slot(key: &'static str, content: El) -> El {
    let t = tokens(layout::dark());
    col()
        .key(key)
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .child(content)
}

/// Single-row bottom control bar (`--surface-chrome`) separated by a 1 px `--border-divider`.
pub fn footer_bar(context: El, trailing: El) -> El {
    let t = tokens(layout::dark());
    let h = bar_height();
    col()
        .key("composer-footer-section")
        .w_full()
        .child(horizontal_rule("border-divider"))
        .child(
            row()
                .key("composer-footer")
                .w_full()
                .min_w(0.0)
                .min_h(h)
                .center_y()
                .fill(t.color("surface-chrome"))
                .motion(rune::Spring::NONE)
                .child(context)
                .child(context_divider())
                .child(trailing),
        )
}

/// Left single-row strip holding worktree, agent, model, thinking, and optional inline recovery controls.
pub fn context_row() -> El {
    row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(bar_height())
        .center_y()
        .clip_soft(0.0)
        .motion(rune::Spring::NONE)
}

/// Configuration for an inline selector trigger inside the composer footer.
pub struct Selector<'a> {
    pub key: &'static str,
    pub role: &'static str,
    pub aria_label: String,
    pub help: &'a str,
    pub prefix: &'a str,
    pub value: &'a str,
    pub show_prefix: bool,
    pub open: bool,
    pub disabled: bool,
    pub weight: f32,
    pub compact: bool,
}

/// Compact inline selector cell in the composer footer with custom keyboard handling
/// (used by the Agent and Thinking comboboxes for arrow navigation, Enter selection, and Escape dismissal).
pub fn selector_trigger_with_keys<S: 'static>(
    props: Selector<'_>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let pad_x = t
        .space(if props.compact { Space::Xs } else { Space::Sm })
        .px();
    let style = xs_regular();
    let value_ink = if props.disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let mut trigger = row()
        .key(props.key)
        .role(props.role)
        .label(props.aria_label)
        .help(props.help)
        .expanded(props.open)
        .disabled(props.disabled)
        .focusable(!props.disabled)
        .grow(props.weight)
        .shrink()
        .min_w(0.0)
        .h(h)
        .px(pad_x)
        .separate(Space::Xs)
        .center_y()
        .motion(rune::Spring::NONE);
    if props.show_prefix && !props.prefix.is_empty() {
        trigger = trigger.child(
            text(props.prefix)
                .key(format!("{}:prefix", props.key))
                .font(style.clone())
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    }
    trigger = trigger
        .child(
            text(props.value)
                .key(format!("{}:value", props.key))
                .font(style)
                .color(value_ink)
                .grow(1.0)
                .shrink()
                .truncate()
                .a11y_hidden(),
        )
        .child(
            rune::icon(&icons::CHEVRON_DOWN, 12.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    if props.disabled {
        trigger = trigger.opacity(disabled_opacity());
    } else {
        trigger = trigger
            .hover(t.color("surface-interactive-hover"))
            .on_press_tx(press)
            .on_key(on_key);
    }
    trigger.focus_ring(1.0, -1.0, kit.c.border_focus)
}

/// Compact inline button-style selector cell in the composer footer (Enter / Space toggle).
pub fn selector_trigger<S: 'static>(
    props: Selector<'_>,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let action: Action<S> = Rc::new(toggle);
    let click = action.clone();
    selector_trigger_with_keys(props, move |s, tx| click(s, tx), icon_action_key(action))
}

/// Flush `…` overflow trigger for the composer footer (32×28, transparent, hover overlay).
pub fn more_trigger(label: &str) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    el().role("button")
        .label(label)
        .focusable(true)
        .w(h + t.space(Space::Xs).px())
        .h(h)
        .center()
        .hover(t.color("surface-hover-overlay"))
        .focus_ring(1.0, -1.0, kit.c.border_focus)
        .motion(rune::Spring::NONE)
        .child(
            rune::icon(&icons::MORE_HORIZONTAL, 15.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
}

/// Square microphone button matching Solid `.prompt-input-footer .voice-button` (28×28, flush).
pub fn voice_button<S: 'static>(
    label: &str,
    help: String,
    disabled: bool,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let action: Action<S> = Rc::new(press);
    let click = action.clone();
    let (fill, ink) = if active {
        (t.color("status-error-bg"), t.color("status-error-fg"))
    } else {
        (rune::Color::TRANSPARENT, t.color("text-secondary"))
    };
    let mut button = el()
        .key("composer-voice")
        .role("button")
        .label(label)
        .help(help)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .w(h)
        .h(h)
        .center()
        .fill(fill)
        .motion(rune::Spring::NONE)
        .child(rune::icon(&icons::MIC, 15.0).color(ink).a11y_hidden());
    if active {
        button = button.checked(true);
    }
    if disabled {
        button = button.opacity(disabled_opacity());
    } else {
        button = button
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(icon_action_key(action));
    }
    button.focus_ring(1.0, -1.0, kit.c.border_focus)
}

/// Compact two-button scroll corner (`⤒` / `⤓`) at the far right of the composer footer,
/// matching Solid `.session-scroll-corner` (`packages/ui/src/styles/messaging/session-timeline-rail.css`).
#[allow(clippy::too_many_arguments)]
pub fn scroll_corner<S: 'static>(
    first_label: &'static str,
    first_reached: bool,
    first_disabled: bool,
    on_first: impl Fn(&mut S, &mut Tx) + 'static,
    latest_label: &'static str,
    latest_reached: bool,
    on_latest: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let corner_button = |key: &'static str,
                         label: &'static str,
                         icon: &'static rune::Icon,
                         reached: bool,
                         disabled: bool,
                         pad_left: f32,
                         pad_right: f32,
                         action: Action<S>| {
        let click = action.clone();
        let ink = if reached {
            t.color("text-muted")
        } else {
            t.color("accent-primary")
        };
        let mut button = el()
            .key(key)
            .role("button")
            .label(label)
            .help(label)
            .disabled(disabled)
            .focusable(!disabled)
            .w(20.0)
            .h(h)
            .center()
            .pl(pad_left)
            .pr(pad_right)
            .fill(rune::Color::TRANSPARENT)
            .motion(rune::Spring::NONE)
            .child(rune::icon(icon, 9.0).color(ink).a11y_hidden());
        if reached {
            button = button.opacity(0.25);
        } else if disabled {
            button = button.opacity(disabled_opacity());
        } else {
            button = button.hover(t.color("surface-hover-overlay"));
        }
        if !disabled {
            button = button
                .on_press_tx(move |s, tx| click(s, tx))
                .on_key(icon_action_key(action));
        }
        button.focus_ring(1.0, -1.0, kit.c.border_focus)
    };
    row()
        .key("composer-scroll-corner")
        .center_y()
        .w(40.0)
        .h(h)
        .child(corner_button(
            "composer-scroll-first",
            first_label,
            &icons::SCROLL_TO_FIRST,
            first_reached,
            first_disabled,
            0.0,
            2.0,
            Rc::new(on_first),
        ))
        .child(corner_button(
            "composer-scroll-latest",
            latest_label,
            &icons::SCROLL_TO_LATEST,
            latest_reached,
            false,
            2.0,
            0.0,
            Rc::new(on_latest),
        ))
}

/// Trailing footer actions block: optional status badge, optional voice button, `…` menu, divider, Stop, divider, Send, optional scroll corner.
pub fn trailing_actions(
    reading_badge: Option<El>,
    voice: Option<El>,
    more: El,
    stop: El,
    send: El,
    scroll_corner: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let mut actions = row().center_y().motion(rune::Spring::NONE);
    if let Some(badge) = reading_badge {
        actions = actions.child(el().px(t.space(Space::Xs).px()).child(badge));
    }
    if let Some(mic) = voice {
        actions = actions.child(mic).child(context_divider());
    }
    actions = actions
        .child(more)
        .child(context_divider())
        .child(stop)
        .child(context_divider())
        .child(send);
    if let Some(corner) = scroll_corner {
        actions = actions.child(context_divider()).child(corner);
    }
    actions
}

fn icon_action_key<S: 'static>(
    action: Action<S>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        let activate = event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " ");
        if activate {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
        false
    }
}

/// Square red Stop icon button (`■`), always present beside Send (disabled opacity when idle).
pub fn stop_button<S: 'static>(
    label: &str,
    description: &'static str,
    help: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let action: Action<S> = Rc::new(press);
    let click = action.clone();
    let mut button = el()
        .key("composer-stop")
        .role("button")
        .label(label)
        .description_static(description)
        .help(help)
        .disabled(disabled)
        .focusable(!disabled)
        .w(h)
        .h(h)
        .center()
        .fill(t.color("button-danger-bg"))
        .motion(rune::Spring::NONE)
        .child(
            rune::icon(&icons::STOP_SQUARE, 14.0)
                .color(t.color("button-danger-text"))
                .a11y_hidden(),
        );
    if disabled {
        button = button.opacity(disabled_opacity());
    } else {
        button = button
            .hover(t.color("button-danger-hover-bg"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(icon_action_key(action));
    }
    button.focus_ring(1.0, -1.0, kit.c.border_focus)
}

fn srgb_channel(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_luminance(c: rune::Color) -> f32 {
    0.2126 * srgb_channel(c.r) + 0.7152 * srgb_channel(c.g) + 0.0722 * srgb_channel(c.b)
}

fn contrast_ratio(a: rune::Color, b: rune::Color) -> f32 {
    let l1 = linear_luminance(a);
    let l2 = linear_luminance(b);
    (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
}

/// Square Send icon button (`▶` in `--accent-primary`, or `>_` in `--status-success` for shell mode).
pub fn send_button<S: 'static>(
    label: &str,
    description: Option<&'static str>,
    help: String,
    shell_mode: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let (fill, hover_fill, icon, icon_size, ink) = if shell_mode {
        let fill = t.color("status-success");
        let on_accent = t.color("text-on-accent");
        let primary = t.color("text-primary");
        let inverted = t.color("text-inverted");
        let ink = [on_accent, inverted, primary]
            .into_iter()
            .max_by(|a, b| {
                contrast_ratio(*a, fill)
                    .partial_cmp(&contrast_ratio(*b, fill))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(on_accent);
        (fill, fill, &icons::SHELL_PROMPT, 15.0, ink)
    } else {
        (
            t.color("accent-primary"),
            t.color("accent-hover"),
            &icons::SEND_PLAY,
            13.0,
            t.color("text-inverted"),
        )
    };
    let action: Action<S> = Rc::new(press);
    let click = action.clone();
    let mut button = el()
        .key("send")
        .role("button")
        .label(label)
        .help(help)
        .disabled(disabled)
        .focusable(!disabled)
        .w(h)
        .h(h)
        .center()
        .fill(fill)
        .motion(rune::Spring::NONE)
        .child(rune::icon(icon, icon_size).color(ink).a11y_hidden());
    if let Some(description) = description {
        button = button.description_static(description);
    }
    if disabled {
        button = button.opacity(disabled_opacity());
    } else {
        button = button
            .hover(hover_fill)
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(icon_action_key(action));
    }
    button.focus_ring(1.0, -1.0, kit.c.border_focus)
}

/// Anchored popup list for the Thinking / Variant selector.
pub fn thinking_menu<S: 'static>(
    anchor: &str,
    label: &str,
    active: Option<usize>,
    items: impl IntoIterator<Item = (String, String)>,
) -> rune_kit::PopupList<S> {
    rune_kit::PopupList::new("composer-thinking-menu", anchor)
        .label(label)
        .active(active)
        .items(
            items
                .into_iter()
                .map(|(id, name)| rune_kit::PopupItem::new(id, name)),
        )
}

/// Anchored popup list for the Agent selector with optional descriptions.
pub fn agent_menu<S: 'static>(
    anchor: &str,
    label: &str,
    active: Option<usize>,
    items: impl IntoIterator<Item = (String, String, String)>,
) -> rune_kit::PopupList<S> {
    rune_kit::PopupList::new("composer-agent-menu", anchor)
        .label(label)
        .active(active)
        .items(items.into_iter().map(|(id, name, desc)| {
            let item = rune_kit::PopupItem::new(id, name);
            if desc.is_empty() {
                item
            } else {
                item.description(desc)
            }
        }))
}

/// Compact section heading for model picker groups (Recents / Models).
pub fn model_section_heading(label: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .w_full()
        .px(t.space(Space::Xs).px())
        .pt(t.space(Space::Xs).px())
        .child(
            text(label)
                .font(xs_regular())
                .color(t.color("text-muted"))
                .truncate(),
        )
}

/// Flat inline worktree trigger matching the composer footer strip (`CO3`/`CO4`).
pub(crate) fn worktree_bar_trigger<S: 'static>(
    ctx: &WorktreeBarContext,
    labels: &[String],
    current: Option<&str>,
    unavailable: &str,
    open: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let display_value = if ctx.is_root && current.is_some() {
        ctx.workspace_label.as_str()
    } else {
        current.unwrap_or(unavailable)
    };
    let aria_label = if ctx.prefix.is_empty() {
        display_value.to_owned()
    } else {
        format!("{} {display_value}", ctx.prefix)
    };
    let toggle_action: Action<S> = Rc::new(move |s, _| toggle(s));
    let click = toggle_action.clone();
    let trigger = if ctx.compact_icon_only {
        let mut cell = el()
            .key("session-worktree-trigger")
            .role("combobox")
            .label(aria_label.clone())
            .help(aria_label)
            .expanded(open)
            .disabled(disabled)
            .focusable(!disabled)
            .w(h)
            .h(h)
            .center()
            .motion(rune::Spring::NONE)
            .child(
                rune::icon(&icons::CHEVRON_DOWN, 12.0)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            );
        if disabled {
            cell = cell.opacity(disabled_opacity());
        } else {
            cell = cell
                .hover(t.color("surface-interactive-hover"))
                .on_press_tx(move |s, tx| click(s, tx))
                .on_key(icon_action_key(toggle_action));
        }
        cell.focus_ring(1.0, -1.0, kit.c.border_focus)
    } else {
        selector_trigger(
            Selector {
                key: "session-worktree-trigger",
                role: "combobox",
                aria_label: aria_label.clone(),
                help: &aria_label,
                prefix: &ctx.prefix,
                value: display_value,
                show_prefix: ctx.show_prefix,
                open,
                disabled,
                weight: 1.1,
                compact: false,
            },
            move |s, tx| click(s, tx),
        )
    };
    if open && !disabled {
        let active = current.and_then(|cur| labels.iter().position(|entry| entry == cur));
        let items = labels.iter().map(|raw| {
            let shown = if ctx.is_root && current == Some(raw.as_str()) {
                ctx.workspace_label.clone()
            } else {
                raw.clone()
            };
            rune_kit::PopupItem::new(raw.clone(), shown)
        });
        rune_kit::PopupList::new("session-worktree-menu", "session-worktree-trigger")
            .label(if ctx.prefix.is_empty() {
                display_value
            } else {
                &ctx.prefix
            })
            .active(active)
            .items(items)
            .on_close(close)
            .on_choose(move |s, id, tx| choose(s, &id, tx))
            .build(kit, overlays);
    }
    trigger
}

pub struct WorktreeMenuEntry<'a> {
    pub slug: &'a str,
    pub label: &'a str,
    pub directory: &'a str,
    pub selected: bool,
    pub removable: bool,
    pub selectable: bool,
}

pub struct WorktreeMenuProps<'a> {
    pub entries: &'a [WorktreeMenuEntry<'a>],
    pub current_label: Option<&'a str>,
    pub unavailable: &'a str,
    pub create_label: &'a str,
    pub create_description: &'a str,
    pub create_disabled: bool,
    pub delete_label: &'a str,
    pub open: bool,
    pub disabled: bool,
}

/// Composer footer `Worktree:` selector with Solid-aligned dropdown menu containing
/// `+ Create worktree`, selectable worktree rows, and inline delete buttons on secondary worktrees.
#[allow(clippy::too_many_arguments)]
pub fn session_worktree_bar<S: 'static>(
    props: WorktreeMenuProps<'_>,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
    on_create: impl Fn(&mut S, &mut Tx) + 'static,
    on_delete: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> Option<El> {
    let ctx = worktree_bar_context()?;
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let display_value = if ctx.is_root && props.current_label.is_some() {
        ctx.workspace_label.as_str()
    } else {
        props.current_label.unwrap_or(props.unavailable)
    };
    let aria_label = if ctx.prefix.is_empty() {
        display_value.to_owned()
    } else {
        format!("{} {display_value}", ctx.prefix)
    };
    let toggle_action: Action<S> = Rc::new(move |s, _| toggle(s));
    let click = toggle_action.clone();
    let trigger = if ctx.compact_icon_only {
        let mut cell = el()
            .key(WORKTREE_TRIGGER)
            .role("combobox")
            .label(aria_label.clone())
            .help(aria_label)
            .expanded(props.open)
            .disabled(props.disabled)
            .focusable(!props.disabled)
            .w(h)
            .h(h)
            .center()
            .motion(rune::Spring::NONE)
            .child(
                rune::icon(&icons::CHEVRON_DOWN, 12.0)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            );
        if props.disabled {
            cell = cell.opacity(disabled_opacity());
        } else {
            cell = cell
                .hover(t.color("surface-interactive-hover"))
                .on_press_tx(move |s, tx| click(s, tx))
                .on_key(icon_action_key(toggle_action));
        }
        cell.focus_ring(1.0, -1.0, kit.c.border_focus)
    } else {
        selector_trigger(
            Selector {
                key: WORKTREE_TRIGGER,
                role: "combobox",
                aria_label: aria_label.clone(),
                help: &aria_label,
                prefix: &ctx.prefix,
                value: display_value,
                show_prefix: ctx.show_prefix,
                open: props.open,
                disabled: props.disabled,
                weight: 1.1,
                compact: false,
            },
            move |s, tx| click(s, tx),
        )
    };

    if props.open && !props.disabled {
        let style = xs_regular();
        let on_create: Action<S> = Rc::new(on_create);
        let create_click = on_create.clone();
        let mut create_row = col()
            .key(WORKTREE_CREATE)
            .w_full()
            .min_w(0.0)
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .gap(t.space(Space::Xxs).px())
            .role("option")
            .label(props.create_label)
            .help(props.create_description)
            .disabled(props.create_disabled)
            .focusable(!props.create_disabled)
            .focus_ring(1.0, -1.0, kit.c.border_focus)
            .child(
                text(props.create_label)
                    .font(style.clone())
                    .color(t.color(if props.create_disabled {
                        "text-muted"
                    } else {
                        "text-primary"
                    }))
                    .truncate()
                    .a11y_hidden(),
            )
            .child(
                text(props.create_description)
                    .font(style.clone())
                    .color(t.color("text-muted"))
                    .truncate()
                    .a11y_hidden(),
            );
        if props.create_disabled {
            create_row = create_row.opacity(disabled_opacity());
        } else {
            create_row = create_row
                .hover(t.color("menu-item-hover-bg"))
                .on_press_tx(move |s, tx| create_click(s, tx))
                .on_key(icon_action_key(on_create));
        }

        let mut list = col()
            .w_full()
            .min_w(0.0)
            .max_h(240.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .padding(t.space(Space::Xxs).px())
            .gap(t.space(Space::Xxs).px());

        for entry in props.entries {
            let slug = entry.slug.to_owned();
            let choose_entry = choose.clone();
            let choose_action: Action<S> = Rc::new(move |s, tx| choose_entry(s, slug.clone(), tx));
            let choose_click = choose_action.clone();
            let mut label_col = col()
                .key(format!("session-worktree-option-{}", entry.slug))
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .gap(t.space(Space::Xxs).px())
                .role("option")
                .label(entry.label)
                .focus_selected(entry.selected)
                .disabled(!entry.selectable)
                .focusable(entry.selectable)
                .focus_ring(1.0, -1.0, kit.c.border_focus)
                .child(
                    text(entry.label)
                        .font(style.clone())
                        .color(t.color(if entry.selectable || entry.selected {
                            "text-primary"
                        } else {
                            "text-muted"
                        }))
                        .truncate()
                        .a11y_hidden(),
                );
            if !entry.directory.is_empty() {
                label_col = label_col.child(
                    text(entry.directory)
                        .font(style.clone())
                        .color(t.color("text-muted"))
                        .truncate()
                        .a11y_hidden(),
                );
            }
            if entry.selectable {
                label_col = label_col
                    .on_press_tx(move |s, tx| choose_click(s, tx))
                    .on_key(icon_action_key(choose_action));
            } else if !entry.selected {
                label_col = label_col.opacity(disabled_opacity());
            }

            let mut item_row = row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .gap(t.space(Space::Xs).px())
                .pr(t.space(Space::Xs).px())
                .fill(if entry.selected {
                    t.color("menu-item-selected-bg")
                } else {
                    Color::TRANSPARENT
                })
                .hover(if entry.selected {
                    t.color("menu-item-selected-bg")
                } else {
                    t.color("menu-item-hover-bg")
                })
                .child(label_col);

            if entry.removable {
                let del_slug = entry.slug.to_owned();
                let del_cb = on_delete.clone();
                let del_action: Action<S> = Rc::new(move |s, tx| del_cb(s, del_slug.clone(), tx));
                let del_click = del_action.clone();
                let delete_btn = row()
                    .key(format!("session-worktree-delete-{}", entry.slug))
                    .role("button")
                    .label(props.delete_label)
                    .help(props.delete_label)
                    .focusable(true)
                    .size(24.0, 24.0)
                    .center()
                    .fill(Color::TRANSPARENT)
                    .hover(t.color("status-error").alpha(0.12))
                    .focus_ring(1.0, -1.0, kit.c.border_focus)
                    .on_press_tx(move |s, tx| del_click(s, tx))
                    .on_key(icon_action_key(del_action))
                    .child(
                        rune::icon(&crate::shell::icons::TRASH, 12.0)
                            .color(t.color("text-secondary"))
                            .a11y_hidden(),
                    );
                item_row = item_row.child(delete_btn);
            }

            list = list.child(item_row);
        }

        let menu_label = if ctx.prefix.is_empty() {
            display_value
        } else {
            ctx.prefix.as_str()
        };
        let surface = col()
            .key(WORKTREE_MENU)
            .role("listbox")
            .label(menu_label)
            .focus_group()
            .focusable(true)
            .tab_index(-1)
            .focus_return(WORKTREE_TRIGGER)
            .modal_tx(true, move |s, _| close(s))
            .min_w(260.0)
            .max_w(420.0)
            .fill(t.color("surface-overlay"))
            .border(1.0, t.color("border-base"))
            .border_layout()
            .child(create_row)
            .child(horizontal_rule("border-divider"))
            .child(list);
        let surface = kit.elevate(surface, &kit.elevation.floating);
        let anchored = rune_kit::popover::anchored(
            kit,
            surface,
            WORKTREE_TRIGGER,
            rune_kit::Placement::TopStart,
            0.0,
        )
        .transition(rune::Transition::identity());
        overlays.push(anchored);
    }

    Some(trigger)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

    #[derive(Default)]
    struct Demo {
        sends: usize,
        stops: usize,
        toggles: usize,
        disabled: bool,
    }

    fn demo_view(s: &Demo, _cx: &mut Cx<Demo>) -> El {
        let context = context_row().child(selector_trigger(
            Selector {
                key: "composer-model-selector",
                role: "button",
                aria_label: "Model: Test".into(),
                help: "Model",
                prefix: "Model:",
                value: "Test",
                show_prefix: true,
                open: false,
                disabled: s.disabled,
                weight: 1.0,
                compact: false,
            },
            |s: &mut Demo, _| s.toggles += 1,
        ));
        let trailing = trailing_actions(
            None,
            Some(voice_button(
                "Dictate",
                "Dictate".into(),
                s.disabled,
                false,
                |_: &mut Demo, _| {},
            )),
            more_trigger("More"),
            stop_button(
                "Stop",
                "Stop session",
                "Stop session",
                s.disabled,
                |s: &mut Demo, _| {
                    s.stops += 1;
                },
            ),
            send_button(
                "Send",
                Some("Send message"),
                "Send message".into(),
                false,
                s.disabled,
                |s: &mut Demo, _| s.sends += 1,
            ),
            None,
        );
        container("Prompt").child(footer_bar(context, trailing))
    }

    fn press(rt: &mut Runtime<Demo>, key: Key) {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(0.02);
    }

    fn click(rt: &mut Runtime<Demo>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    }

    #[test]
    fn footer_icon_actions_and_selector_activate_once_and_respect_disabled() {
        let mut rt = Runtime::new(
            Demo::default(),
            demo_view,
            (800.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        click(&mut rt, "send");
        rt.update(|_, tx| tx.focus("send", true));
        rt.frame(0.0);
        press(&mut rt, Key::Enter);
        press(&mut rt, Key::Text(" ".into()));
        assert_eq!(rt.state.sends, 3);

        click(&mut rt, "composer-stop");
        rt.update(|_, tx| tx.focus("composer-stop", true));
        rt.frame(0.0);
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.stops, 2);

        click(&mut rt, "composer-model-selector");
        rt.update(|_, tx| tx.focus("composer-model-selector", true));
        rt.frame(0.0);
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.toggles, 2);

        rt.update(|s, _| s.disabled = true);
        rt.frame(0.0);
        click(&mut rt, "send");
        click(&mut rt, "composer-stop");
        click(&mut rt, "composer-model-selector");
        assert_eq!(
            (rt.state.sends, rt.state.stops, rt.state.toggles),
            (3, 2, 2)
        );
    }
}
