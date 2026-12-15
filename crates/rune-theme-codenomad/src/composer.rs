//! Composer container, single-row context footer, and icon action buttons matching Solid PromptInput.
#[path = "composer_aside.rs"]
pub mod aside;
#[path = "composer_model_picker.rs"]
pub mod model_picker;
#[path = "composer_prompt_picker.rs"]
pub mod prompt_picker;
use crate::{
    Length, Space,
    icon_button::IconButton,
    layout::{self, Layout},
    tokens,
};
use rune::{El, KeyEvent, TextStyle, Tx, col, el, row, text};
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

    pub use crate::icons::CHEVRON_DOWN;

    pub const MIC: Icon = crate::icons::lucide_24("composer-mic", crate::icons::svg::MIC);

    pub use crate::icons::LOADER_CIRCLE as LOADER;

    pub const COPY: Icon = crate::icons::lucide_24("composer-copy", crate::icons::svg::COPY);

    pub const PAPERCLIP: Icon =
        crate::icons::lucide_24("composer-paperclip", crate::icons::svg::PAPERCLIP);

    pub const CHECK_SQUARE: Icon =
        crate::icons::lucide_24("composer-check-square", crate::icons::svg::CHECK_SQUARE);

    pub const SQUARE: Icon = crate::icons::lucide_24("composer-square", crate::icons::svg::SQUARE);

    // Lucide Expand, matching Solid PromptAttachmentsBar's pasted-text action.
    pub const EXPAND: Icon = crate::icons::lucide_24(
        "composer-expand",
        r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m15 15 6 6"/><path d="m15 9 6-6"/><path d="M21 16v5h-5"/><path d="M21 8V3h-5"/><path d="M3 16v5h5"/><path d="m3 21 6-6"/><path d="M3 8V3h5"/><path d="M9 9 3 3"/></g>"#,
    );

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

    pub const ARROW_UP: Icon = Icon {
        name: "composer-arrow-up",
        view: 24.0,
        body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="m5 12 7-7 7 7M12 19V5"/>"#,
    };

    pub const ARROW_DOWN: Icon = Icon {
        name: "composer-arrow-down",
        view: 24.0,
        body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M12 5v14M19 12l-7 7-7-7"/>"#,
    };

    pub const CLOSE_X: Icon = Icon {
        name: "composer-close-x",
        view: 24.0,
        body: r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M18 6 6 18M6 6l12 12"/>"#,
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
    let t = tokens(layout::dark());
    t.length(if layout::touch_controls() {
        Length::TouchTarget
    } else {
        Length::Control
    })
    .px()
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

pub fn context_divider() -> El {
    crate::primitives::vertical_divider().h(bar_height())
}

/// Full-width composer container with `--surface-field` background and a single 1 px top hairline
/// on the container edge so attachments or permission banners above the editor stay below
/// the resting hairline directly under the overlaid resize handle.
pub fn container_base(label: &str) -> El {
    let t = tokens(layout::dark());
    col()
        .key("session-composer")
        .role("group")
        .label(label)
        .w_full()
        .fill(t.color("surface-field"))
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
}

/// Fine keyboard/assistive step in points for the composer top resize handle.
const COMPOSER_RESIZE_STEP: f32 = 24.0;

/// Overlaid zero-flow-height horizontal resize handle along the top edge of the composer
/// (matching Solid `prompt-input.css` `.prompt-resize-handle`):
/// - At rest: transparent (zero flow height, single composer top hairline).
/// - On hover or drag: full-width 4 px `--accent-primary` bar (`inset-inline: 0`).
pub fn resize_handle<S: 'static>(
    title: &str,
    disabled: bool,
    resizing: bool,
    current: f32,
    min: f32,
    max: f32,
    on_resize: impl Fn(&mut S, crate::shell::Resize, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let mut bar = el()
        .key("composer-resize-bar")
        .w_full()
        .h(4.0)
        .fill(t.color("accent-primary"))
        .a11y_hidden();
    bar = if disabled {
        bar.opacity(0.0)
    } else {
        bar.group_opacity(if resizing { 1.0 } else { 0.0 }, 1.0)
    };
    let base = col()
        .absolute(0.0, -5.0)
        .w_full()
        .h(9.0)
        .justify_center()
        .hover_group()
        .motion(rune::Spring::NONE)
        .child(bar)
        .focus_ring(1.0, -1.0, kit.c.border_focus);
    crate::shell::splitter::attach_splitter(
        base,
        crate::shell::splitter::SplitterSpec {
            key: "composer-resize-handle",
            label: title,
            help: Some(title),
            axis: crate::shell::splitter::SplitterAxis::Vertical,
            direction: rune_kit::headless::split_drag::DragDirection::Reversed,
            value: current,
            min,
            max,
            fine_step: COMPOSER_RESIZE_STEP,
            coarse_step: COMPOSER_RESIZE_STEP * crate::shell::splitter::COARSE_STEP_MULTIPLIER,
            disabled,
            touch_drags_at_once: false,
        },
        on_resize,
    )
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
        .child(crate::primitives::horizontal_divider())
}

/// Bordered writing-area wrapper around the prompt editor matching Solid's compact ~104 px
/// input field height, 1 px edge border, and blue focus border.
pub fn editor_slot_focusable<S: 'static>(
    editor: El,
    focused: bool,
    shell_mode: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let border_color = if shell_mode {
        t.color("status-success-ring")
    } else if focused {
        t.color("accent-primary")
    } else {
        t.color("border-base")
    };
    let mut slot = col()
        .key("composer-editor-slot")
        .w_full()
        .content_direction()
        .motion(rune::Spring::NONE)
        .on_press(on_press)
        .role("none")
        .child(editor);
    if shell_mode || focused {
        slot = slot.border(1.0, border_color).border_layout();
    } else {
        // Container supplies the single resting top hairline.
        slot = slot
            .border_sides([0.0, 1.0, 1.0, 1.0], border_color)
            .border_layout();
    }
    slot
}

fn window_icon_dimensions(t: &crate::Tokens) -> (f32, f32) {
    if layout::touch_controls() {
        let side = t.length(Length::TouchTarget).px();
        (side, side)
    } else {
        (
            t.metric("windowIcon", "width").px(),
            t.metric("windowIcon", "height").px(),
        )
    }
}

/// Pasted-text chip action restoring the text into the editor.
pub fn expand_icon_button<S: 'static>(
    key: impl Into<String>,
    label: &str,
    help: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (w, h) = window_icon_dimensions(t);
    IconButton::action(&icons::EXPAND, label)
        .key(key)
        .help(help)
        .dimensions(w, h)
        .icon_size(t.number("font-size-xs").px())
        .radius(t.metric("windowIcon", "borderRadius").px())
        .on_press_tx(press)
        .build()
}

/// Vertically centered pair of inline icon actions inside an attachment chip.
pub fn chip_actions(first: El, second: El) -> El {
    row().center_y().child(first).child(second)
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

/// Dismissable inline notice slot pairing a validation/error alert with an accessible close button.
pub fn dismissible_notice_slot<S: 'static>(
    key: &'static str,
    content: El,
    dismiss_key: &'static str,
    dismiss_label: &str,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    notice_action_slot(
        key,
        content,
        crate::window_control::close_button(
            crate::window_control::CloseKind::Dismiss,
            dismiss_label,
            on_dismiss,
        )
        .key(dismiss_key),
    )
}

pub fn notice_action_slot(key: &'static str, content: El, action: El) -> El {
    notice_slot(
        key,
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .separate(Space::Xs)
            .child(content.grow(1.0).shrink().min_w(0.0))
            .child(action),
    )
}

/// Terse dictation recovery banner matching Legacy `DictationNotice.tsx` (`.composer-notice`):
/// inset surface, 1px base border, 3px warning left accent, status label, bounded preview,
/// and Insert / Discard actions.
#[allow(clippy::too_many_arguments)]
pub fn dictation_recovery_banner<S: 'static>(
    status_label: &str,
    preview: &str,
    insert_label: &str,
    insert_help: Option<&str>,
    can_insert: bool,
    discard_label: &str,
    on_insert: impl Fn(&mut S, &mut Tx) + 'static,
    on_discard: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let title_style = TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-medium").px(),
    );
    let preview_style = TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-regular").px(),
    );
    let mut insert_btn = crate::button::Button::secondary(insert_label)
        .disabled(!can_insert)
        .focusable_when_disabled(!can_insert && insert_help.is_some())
        .on_press_tx(on_insert)
        .build()
        .key("composer-dictation-recovery-insert");
    if let Some(help) = insert_help {
        insert_btn = insert_btn.description(help).help(help);
    }
    let discard_btn = layout::button_tx(discard_label, false, on_discard)
        .key("composer-dictation-recovery-discard");
    crate::card::Card::inset()
        .key("composer-dictation-recovery")
        .pad_style(crate::card::CardPadding::None)
        .no_gap()
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .flex_wrap()
                .gap(t.space(Space::Sm).px())
                .px(t.space(Space::Md).px())
                .py(t.space(Space::Xs).px())
                .border_sides([0.0, 0.0, 0.0, 3.0], t.color("status-warning"))
                .border_layout()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(t.space(Space::Xxs).px())
                        .child(
                            text(status_label)
                                .font(title_style)
                                .color(t.color("text-primary"))
                                .role("status"),
                        )
                        .child(
                            text(preview)
                                .font(preview_style)
                                .color(t.color("text-secondary"))
                                .wrap_anywhere(),
                        ),
                )
                .child(
                    row()
                        .center_y()
                        .gap(t.space(Space::Xs).px())
                        .child(insert_btn)
                        .child(discard_btn),
                ),
        )
        .build()
}

/// Single-row bottom control bar (`--surface-chrome`) separated by a 1 px `--border-divider`.
pub fn footer_bar(context: El, trailing: El) -> El {
    let t = tokens(layout::dark());
    let h = bar_height();
    let mut footer = col()
        .key("composer-footer-section")
        .w_full()
        .child(crate::primitives::horizontal_divider())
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
        );
    if layout::touch_controls() {
        footer = footer
            .fill(t.color("surface-chrome"))
            .pb(t.space(Space::Sm).px());
    }
    footer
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
    crate::select::inline_trigger_with_keys(
        crate::select::InlineTrigger {
            key: props.key,
            role: props.role,
            aria_label: props.aria_label,
            help: props.help,
            prefix: props.prefix,
            value: props.value,
            show_prefix: props.show_prefix,
            open: props.open,
            disabled: props.disabled,
            weight: props.weight,
            compact: props.compact,
            height: bar_height(),
            font: xs_regular(),
        },
        press,
        on_key,
    )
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
pub fn more_trigger(label: &str) -> crate::action_menu::MenuTrigger {
    let t = tokens(layout::dark());
    let h = bar_height();
    crate::action_menu::MenuTrigger::compact(label)
        .dimensions(h + t.space(Space::Xs).px(), h)
        .icon_size(15.0)
        .no_motion()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceButtonState {
    #[default]
    Idle,
    Recording,
    Transcribing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceHoldKey {
    Space,
    Enter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceHoldEvent {
    PointerDown,
    PointerUp { cancelled: bool },
    KeyDown(VoiceHoldKey),
    KeyUp(VoiceHoldKey),
    Blur,
    Escape,
}

pub enum VoiceButtonAction<S> {
    Disabled,
    Press(Action<S>),
    Hold(Rc<dyn Fn(&mut S, VoiceHoldEvent, &mut Tx) -> bool>),
}

fn voice_hold_key(key: &rune::Key) -> Option<VoiceHoldKey> {
    match key {
        rune::Key::Enter => Some(VoiceHoldKey::Enter),
        rune::Key::Text(ch) if ch == " " => Some(VoiceHoldKey::Space),
        _ => None,
    }
}

/// Square microphone button matching Solid `.prompt-input-footer .voice-button` (28×28, flush).
pub fn voice_button<S: 'static>(
    label: &str,
    help: String,
    state: VoiceButtonState,
    action: VoiceButtonAction<S>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = bar_height();
    let disabled = matches!(action, VoiceButtonAction::Disabled);
    let recording = state == VoiceButtonState::Recording;
    let transcribing = state == VoiceButtonState::Transcribing;
    let mut button = if !recording {
        let mut builder = IconButton::<S>::action(
            if transcribing {
                &icons::LOADER
            } else {
                &icons::MIC
            },
            label,
        )
        .key("composer-voice")
        .help(help)
        .size(h)
        .icon_size(15.0)
        .disabled(disabled)
        .focusable_when_disabled(true)
        .disabled_opacity(disabled_opacity());
        if transcribing {
            builder = builder.custom_glyph(
                crate::loading::LoadingIndicator::spinner()
                    .size(crate::loading::LoaderSize::Control)
                    .key("composer-voice-spinner")
                    .build(),
            );
        }
        builder
            .build()
            .aria_disabled(disabled)
            .motion(rune::Spring::NONE)
    } else {
        let (fill, ink) = (t.color("status-error-bg"), t.color("status-error-fg"));
        let glyph = rune::icon(&icons::MIC, 15.0).color(ink).a11y_hidden();
        let mut custom = el()
            .key("composer-voice")
            .role("button")
            .label(label)
            .checked(true)
            .help(help)
            .disabled(disabled)
            .aria_disabled(disabled)
            .focusable(!disabled)
            .w(h)
            .h(h)
            .center()
            .fill(fill)
            .motion(rune::Spring::NONE)
            .child(glyph)
            .focus_ring(1.0, -1.0, kit.c.border_focus);
        if disabled {
            custom = custom.opacity(disabled_opacity());
        }
        custom
    };
    match action {
        VoiceButtonAction::Disabled => {}
        VoiceButtonAction::Press(press) => {
            let click = press.clone();
            let key = press;
            button = button
                .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
                .on_key(move |s, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    let activate = voice_hold_key(&event.key).is_some()
                        || (transcribing && event.key == rune::Key::Escape);
                    if activate {
                        if !tx.key_repeat() {
                            key(s, tx);
                        }
                        return true;
                    }
                    false
                });
        }
        VoiceButtonAction::Hold(on_event) => {
            let on_drag = on_event.clone();
            let on_key = on_event.clone();
            let on_key_up = on_event.clone();
            let on_blur = on_event.clone();
            let on_focus_lost = on_event;
            button = button
                .preserve_focus_on_press(true)
                .touch_drags_at_once()
                .on_drag(move |s, drag, tx| match drag.phase {
                    rune::Phase::Down => {
                        on_drag(s, VoiceHoldEvent::PointerDown, tx);
                    }
                    rune::Phase::Move => {}
                    rune::Phase::Up => {
                        on_drag(
                            s,
                            VoiceHoldEvent::PointerUp {
                                cancelled: drag.cancelled(),
                            },
                            tx,
                        );
                    }
                })
                .on_key(move |s, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    if let Some(key) = voice_hold_key(&event.key) {
                        if !tx.key_repeat() {
                            on_key(s, VoiceHoldEvent::KeyDown(key), tx);
                        }
                        return true;
                    }
                    if event.key == rune::Key::Escape {
                        if tx.key_repeat() {
                            return false;
                        }
                        return on_key(s, VoiceHoldEvent::Escape, tx);
                    }
                    false
                })
                .on_key_up(move |s, event, tx| {
                    let Some(key) = voice_hold_key(&event.key) else {
                        return false;
                    };
                    on_key_up(s, VoiceHoldEvent::KeyUp(key), tx)
                })
                .on_focus_change(move |s, focused, tx| {
                    if !focused {
                        on_blur(s, VoiceHoldEvent::Blur, tx);
                    }
                })
                .on_focus_lost(move |s, tx| {
                    on_focus_lost(s, VoiceHoldEvent::Blur, tx);
                });
        }
    }
    button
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
    crate::primitives::scroll_corner(
        crate::primitives::ScrollCornerLayout::Centered { width: 40.0 },
        first_label,
        first_reached,
        first_disabled,
        on_first,
        latest_label,
        latest_reached,
        on_latest,
    )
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
    crate::primitives::enter_or_space_action(action)
}

/// Disabled opacity for the Stop button (Solid visual parity; distinct from neutral 0.5 and submit 0.4).
const STOP_DISABLED_OPACITY: f32 = 0.6;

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
        button = button.opacity(STOP_DISABLED_OPACITY);
    } else {
        button = button
            .hover(t.color("button-danger-hover-bg"))
            .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
            .on_key(icon_action_key(action));
    }
    button.focus_ring(1.0, -1.0, kit.c.border_focus)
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
    let h = bar_height();
    let (fill, hover_fill, icon, icon_size, ink) = if shell_mode {
        let (fill, ink) = layout::shell_send_colors(t);
        (fill, fill, &icons::SHELL_PROMPT, 15.0, ink)
    } else {
        (
            t.color("accent-primary"),
            t.color("accent-hover"),
            &icons::SEND_PLAY,
            13.0,
            t.color("text-on-accent"),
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
        let submit_disabled =
            rune_kit::ButtonSkin::for_variant(&crate::kit(dark), rune_kit::ButtonVariant::Submit)
                .disabled_opacity;
        button = button.opacity(submit_disabled);
    } else {
        button = button
            .hover(hover_fill)
            .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
            .on_key(icon_action_key(action));
    }
    button.focus_ring(2.0, -2.0, ink)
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
    let focus_target = (!open && !labels.is_empty()).then(|| {
        let idx = current
            .and_then(|cur| labels.iter().position(|raw| raw.as_str() == cur))
            .unwrap_or(0);
        format!("option{idx}")
    });
    let toggle_action: Action<S> = Rc::new(move |s, tx| {
        toggle(s);
        if let Some(target) = &focus_target {
            tx.focus(target.clone(), tx.focus_visible() || tx.by_keys());
        }
    });
    let click = toggle_action.clone();
    let trigger = if ctx.compact_icon_only {
        crate::select::inline_icon_trigger(
            WORKTREE_TRIGGER,
            aria_label,
            &crate::icons::GIT_BRANCH,
            h,
            open,
            disabled,
            move |s, tx| click(s, tx),
            icon_action_key(toggle_action),
        )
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
                open,
                disabled,
                weight: 1.1,
                compact: false,
            },
            move |s, tx| click(s, tx),
        )
    };
    if open && !disabled {
        let items: Vec<crate::select::SelectOption> = labels
            .iter()
            .map(|raw| {
                let shown = if ctx.is_root && current == Some(raw.as_str()) {
                    ctx.workspace_label.clone()
                } else {
                    raw.clone()
                };
                crate::select::SelectOption::new(raw.clone(), shown)
            })
            .collect();
        crate::select::Select::options("session-worktree", items)
            .trigger_key(WORKTREE_TRIGGER)
            .popover_key(WORKTREE_MENU)
            .label(if ctx.prefix.is_empty() {
                display_value
            } else {
                &ctx.prefix
            })
            .current(current)
            .placement(rune_kit::Placement::TopStart)
            .open(true)
            .on_close(close)
            .on_choose(choose)
            .build_overlay(overlays);
    }
    trigger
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
                VoiceButtonState::Idle,
                if s.disabled {
                    VoiceButtonAction::Disabled
                } else {
                    VoiceButtonAction::Press(Rc::new(|_: &mut Demo, _| {}))
                },
            )),
            more_trigger("More").build(false, None),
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
        container_base("Prompt").child(footer_bar(context, trailing))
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

    #[test]
    fn voice_button_renders_spinner_when_transcribing_and_emits_hold_events() {
        #[derive(Default)]
        struct VoiceDemo {
            state: VoiceButtonState,
            events: Vec<VoiceHoldEvent>,
        }
        fn voice_view(s: &VoiceDemo, _: &mut Cx<VoiceDemo>) -> El {
            let state = s.state;
            container_base("Prompt").child(footer_bar(
                context_row(),
                trailing_actions(
                    None,
                    Some(voice_button(
                        "Dictate",
                        "Hold to dictate".into(),
                        state,
                        VoiceButtonAction::Hold(Rc::new(|s: &mut VoiceDemo, ev, _| {
                            s.events.push(ev);
                            true
                        })),
                    )),
                    more_trigger("More").build(false, None),
                    stop_button("Stop", "Stop", "Stop", true, |_: &mut VoiceDemo, _| {}),
                    send_button(
                        "Send",
                        None,
                        "Send".into(),
                        false,
                        true,
                        |_: &mut VoiceDemo, _| {},
                    ),
                    None,
                ),
            ))
        }

        let mut rt = Runtime::new(
            VoiceDemo::default(),
            voice_view,
            (600.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("composer-voice").is_some());
        assert!(rt.find("composer-voice-spinner").is_none());

        // Pointer down -> cancel -> PointerUp { cancelled: true }
        let (x, y) = rt.find("composer-voice").expect("voice button");
        rt.pointer_down(x, y);
        rt.frame(0.02);
        rt.cancel_pointer();
        rt.frame(0.02);
        assert_eq!(
            rt.state.events,
            vec![
                VoiceHoldEvent::PointerDown,
                VoiceHoldEvent::PointerUp { cancelled: true },
            ]
        );

        // Keyboard Space down -> repeat ignored -> key_up -> in-window blur
        rt.state.events.clear();
        rt.update(|_, tx| tx.focus("composer-voice", true));
        rt.frame(0.0);
        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        rt.key(space.clone());
        rt.frame(0.02);
        rt.repeat_key(space.clone());
        rt.frame(0.02);
        rt.key_up(space);
        rt.frame(0.02);
        rt.update(|_, tx| tx.blur());
        rt.frame(0.02);
        assert_eq!(
            rt.state.events.get(..2),
            Some(
                [
                    VoiceHoldEvent::KeyDown(VoiceHoldKey::Space),
                    VoiceHoldEvent::KeyUp(VoiceHoldKey::Space),
                ]
                .as_slice()
            )
        );
        assert!(
            rt.state.events[2..]
                .iter()
                .all(|ev| *ev == VoiceHoldEvent::Blur)
                && !rt.state.events[2..].is_empty(),
            "in-window blur must emit VoiceHoldEvent::Blur, got {:?}",
            rt.state.events
        );

        // OS window deactivation (`window_focus(false)`) during Enter hold must emit Blur.
        rt.state.events.clear();
        rt.update(|_, tx| tx.focus("composer-voice", true));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        rt.window_focus(false);
        rt.frame(0.02);
        assert_eq!(
            rt.state.events,
            vec![
                VoiceHoldEvent::KeyDown(VoiceHoldKey::Enter),
                VoiceHoldEvent::Blur,
            ]
        );
        rt.window_focus(true);
        rt.frame(0.0);

        // Transcribing state renders animated spinner glyph instead of mic icon.
        rt.update(|s, _| s.state = VoiceButtonState::Transcribing);
        rt.frame(0.02);
        assert!(rt.find("composer-voice-spinner").is_some());
    }

    fn find_a11y_by_key<'a>(
        node: &'a serde_json::Value,
        key: &str,
    ) -> Option<&'a serde_json::Value> {
        if node.get("key").and_then(serde_json::Value::as_str) == Some(key) {
            return Some(node);
        }
        node.get("children")
            .and_then(serde_json::Value::as_array)?
            .iter()
            .find_map(|child| find_a11y_by_key(child, key))
    }

    #[test]
    fn editor_slot_preserves_focus_enter_shift_enter_ime_and_active_descendant() {
        struct EditorDemo {
            draft: rune::TextEdit,
            sends: usize,
            active_item: Option<&'static str>,
        }

        fn editor_view(s: &EditorDemo, cx: &mut Cx<EditorDemo>) -> El {
            layout::render(cx, |_| {
                let mut input = layout::composer_input(&s.draft, "Write a prompt")
                    .key("input")
                    .label("Prompt")
                    .on_edit(|s: &mut EditorDemo| &mut s.draft)
                    .on_input_key(|s: &mut EditorDemo, ev, _| {
                        if s.draft.is_composing() {
                            return false;
                        }
                        if ev.key == Key::Enter {
                            if ev.mods.shift {
                                s.draft.insert("\n");
                            } else {
                                s.sends += 1;
                            }
                            return true;
                        }
                        false
                    });
                if let Some(active) = s.active_item {
                    input = input.active_descendant(active);
                }
                let field = layout::composer_field_with_status(
                    input,
                    crate::interruption::SessionLayout::default(),
                    s.draft.focused,
                    |_, _| {},
                    None,
                    None,
                    false,
                    None,
                )
                .key("composer");
                col()
                    .w_full()
                    .child(container_base("Prompt").child(editor_slot_focusable(
                        field,
                        s.draft.focused,
                        false,
                        |_: &mut EditorDemo, tx| tx.focus("composer", false),
                    )))
                    .children(s.active_item.map(|active| {
                        col()
                            .role("listbox")
                            .label("Suggestions")
                            .child(el().key(active).role("option").label("Item 0"))
                    }))
            })
        }

        let mut rt = Runtime::new(
            EditorDemo {
                draft: rune::TextEdit::new(""),
                sends: 0,
                active_item: Some("picker-item-0"),
            },
            editor_view,
            (640.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        // Clicking the editor slot focuses the composer input.
        let (x, y) = rt.find("composer-editor-slot").expect("editor slot");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.draft.focused);

        // Shift+Enter inserts a newline without submitting; plain typing appends text.
        rt.key(KeyEvent {
            key: Key::Text("hello".into()),
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.key(KeyEvent {
            key: Key::Text("world".into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(rt.state.draft.text, "hello\nworld");
        assert_eq!(rt.state.sends, 0);

        // Active IME preedit guards Enter so composition is not hijacked as submit.
        rt.ime(rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
        rt.frame(0.0);
        assert!(rt.state.draft.is_composing());
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(rt.state.sends, 0);

        // Clearing IME preedit restores normal Enter submit.
        rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
        rt.frame(0.0);
        assert!(!rt.state.draft.is_composing());
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(rt.state.sends, 1);

        // Accessibility tree exposes container group and activeDescendant on the composer input.
        let tree = rt.accessibility_json();
        let container = find_a11y_by_key(&tree, "session-composer").expect("composer container");
        assert_eq!(container["role"], "group");
        assert_eq!(container["name"], "Prompt");
        let input = find_a11y_by_key(&tree, "input").expect("composer input");
        assert_eq!(input["activeDescendant"], "picker-item-0");
    }
}
