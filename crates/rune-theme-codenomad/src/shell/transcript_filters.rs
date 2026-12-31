//! Conversation header "Message content" icon trigger, anchored popover, and filter rows.
use super::popover::{
    PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, non_blocking_surface,
    overlay_chrome,
};
use crate::{
    Length, Space,
    icon_button::IconButton,
    layout::{self, Layout},
    select::Select,
    tokens,
};
use rune::{El, Icon, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use rune_kit::Placement;

const POPOVER_WIDTH: f32 = 320.0;
const MIN_POPOVER_WIDTH: f32 = 220.0;
const ROW_BUTTON_SIZE: f32 = 24.0;
const ROW_ICON_SIZE: f32 = 16.0;
// Match Solid's 4px vertical row padding (24px control + 2*4px padding + 1px divider = 33px).
const ROW_PAD_Y: f32 = 4.0;
const TOGGLE_DISABLED_OPACITY: f32 = 0.35;
const DEFAULT_LIST_MAX_HEIGHT: f32 = 676.0;
const LIST_VIEWPORT_OVERHEAD: f32 = 124.0;
const MIN_LIST_MAX_HEIGHT: f32 = 200.0;

pub use crate::icons::LIST_FILTER;
use crate::icons::{
    BOOK_OPEN, BRAIN, CHECK_SQUARE, CODE, COINS, GLOBE, GRADUATION_CAP, HELP_CIRCLE, INFO, LAYERS,
    LAYOUT_GRID, LOG_IN, PAPERCLIP, STETHOSCOPE, TERMINAL, X_MARK,
};

pub static EYE: Icon = Icon {
    name: "lucide-eye",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/></g>"#,
};

static EYE_OFF: Icon = Icon {
    name: "lucide-eye-off",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/></g>"#,
};

static TIMELINE_MARKER_ON: Icon = Icon {
    name: "timeline-marker-on",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"><circle cx="12" cy="12" r="2.5"/><line x1="12" x2="12" y1="2" y2="8.5"/><line x1="12" x2="12" y1="15.5" y2="22"/></g>"#,
};

static TIMELINE_MARKER_OFF: Icon = Icon {
    name: "timeline-marker-off",
    view: 24.0,
    body: r#"<line x1="12" x2="12" y1="2" y2="22" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

static FILE_EDIT: Icon = Icon {
    name: "lucide-file-pen",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 22h6a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v10"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10.4 12.6a2 2 0 1 1 3 3L8 21l-4 1 1-4Z"/></g>"#,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RowIcon {
    Thinking,
    Diagnostics,
    Inputs,
    Usage,
    System,
    Groups,
    Bash,
    Read,
    Write,
    Edit,
    Patch,
    Web,
    Search,
    Task,
    Code,
    Skill,
    Question,
    Invalid,
    Other,
}

impl RowIcon {
    fn glyph(self) -> &'static Icon {
        match self {
            Self::Thinking => &BRAIN,
            Self::Diagnostics => &STETHOSCOPE,
            Self::Inputs => &LOG_IN,
            Self::Usage => &COINS,
            Self::System => &INFO,
            Self::Groups => &LAYERS,
            Self::Bash => &TERMINAL,
            Self::Read => &BOOK_OPEN,
            Self::Write => &FILE_EDIT,
            Self::Edit => &super::icons::PENCIL,
            Self::Patch => &PAPERCLIP,
            Self::Web => &GLOBE,
            Self::Search => &super::icons::SEARCH,
            Self::Task => &CHECK_SQUARE,
            Self::Code => &CODE,
            Self::Skill => &GRADUATION_CAP,
            Self::Question => &HELP_CIRCLE,
            Self::Invalid => &X_MARK,
            Self::Other => &LAYOUT_GRID,
        }
    }
}

pub fn trigger<S: 'static>(
    label: &'static str,
    open: bool,
    touch: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut button = IconButton::disclosure(&LIST_FILTER, label, open)
        .profile(crate::icon_button::IconButtonProfile::Header { touch })
        .activate_on_space(false)
        .on_press_tx(press);
    if open {
        button = button.no_help();
    }
    button.build()
}

pub fn empty_controls_placeholder() -> El {
    rune::el().h(0.0).a11y_hidden()
}

pub fn clamped_width(max_width: f32) -> f32 {
    if max_width > 0.0 {
        (max_width - 16.0).clamp(MIN_POPOVER_WIDTH, POPOVER_WIDTH)
    } else {
        POPOVER_WIDTH
    }
}

pub fn preset_picker(key: &str, label: &str, options: &[&str], popup_width: f32) -> Select {
    let t = tokens(layout::dark());
    let width = (popup_width - t.space(Space::Sm).px() * 2.0).max(160.0);
    Select::new(key, options)
        .label(label)
        .width(width)
        .height(28.0)
        .trigger_font(TextStyle::new(11.5, t.number("font-weight-regular").px()).lh(16.0))
}

/// Builds the Message content preset selector with compact 11.5px trigger text matching Solid.
pub fn build_preset_picker(control: Select, layers: &mut Vec<El>) -> El {
    control.build(layers)
}

pub fn preset_section(picker: El) -> El {
    let t = tokens(layout::dark());
    col()
        .w_full()
        .px(t.space(Space::Sm).px())
        .pt(t.space(Space::Sm).px())
        .pb(t.space(Space::Xs).px())
        .child(picker)
}

pub fn load_error(message: &str, retry: El) -> El {
    row()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .items_center()
        .child(
            crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Error, message)
                .wrap_anywhere()
                .build()
                .remaining()
                .shrink()
                .min_w(0.0),
        )
        .child(retry)
}

#[allow(clippy::too_many_arguments)]
pub fn popup<S: 'static>(
    anchor: &str,
    bounds: Option<&str>,
    label: &str,
    description: &str,
    top: El,
    rows: El,
    popup_width: f32,
    viewport_height: f32,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let list_max_height = if viewport_height > 0.0 {
        (viewport_height - LIST_VIEWPORT_OVERHEAD).max(MIN_LIST_MAX_HEIGHT)
    } else {
        DEFAULT_LIST_MAX_HEIGHT
    };
    let header = row()
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], crate::card::subtle_border_color(dark))
        .child(
            crate::section_header::heading(label, crate::section_header::HeaderScale::Label)
                .key("transcript-filters-title"),
        );
    let body = overlay_chrome(
        non_blocking_surface(anchor, dismiss)
            .key("transcript-filters")
            .role("dialog")
            .label(label)
            .description(description)
            // Apply after `on_background_press`, which sets `focusable(false)`, so the
            // dialog container can receive programmatic focus when inner controls are disabled.
            .focusable(true)
            .tab_index(-1)
            .w(popup_width)
            .min_h(0.0)
            .child(header)
            .child(top)
            .child(
                col()
                    .w_full()
                    .min_h(0.0)
                    .shrink()
                    .max_h(list_max_height)
                    .pad(Space::Xs)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rows)
                    .hover_scrollbar(),
            ),
        dark,
        PopoverBorder::Subtle,
        false,
    );
    anchor_surface(
        body,
        anchor,
        Placement::BottomEnd,
        t.popover_panel_gap(),
        bounds,
        PopoverElevation::None,
        PopoverTransition::FadeOut,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn filter_row<S: 'static>(
    kind: RowIcon,
    label: &str,
    visibility: (&str, bool, impl Fn(&mut S, &mut Tx) + 'static),
    expansion: (&str, bool, impl Fn(&mut S, &mut Tx) + 'static),
    timeline: Option<El>,
    disabled: bool,
    disabled_tag: &str,
    is_last: bool,
    decorate: impl Fn(El, bool) -> El,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let (visibility_name, visible, set_visibility) = visibility;
    let (expansion_name, expanded, set_expansion) = expansion;
    let label_size = t.number("font-size-sm").px();
    let label_font = TextStyle::new(label_size, t.number("font-weight-regular").px())
        .lh(label_size * t.number("line-height-normal").px());
    let row_divider = t.color("border-base").alpha(0.25);

    let line = row()
        .role("group")
        .label(label)
        .full_width()
        .center_y()
        .px(t.space(Space::Xs).px())
        .py(ROW_PAD_Y)
        .gap(t.space(Space::Sm).px())
        .child(
            icon(kind.glyph(), ROW_ICON_SIZE)
                .color(t.color("text-secondary"))
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(label_font)
                .color(t.color("text-secondary"))
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        )
        .child(decorate(
            toggle_cell(
                crate::icon_button::IconButton::toggle(
                    if visible { &EYE } else { &EYE_OFF },
                    visibility_name,
                    visible,
                )
                .icon_size(t.length(Length::Icon).px().min(15.0)),
                disabled,
                disabled_tag,
                set_visibility,
            )
            .key("visibility"),
            false,
        ))
        .child(decorate(
            toggle_cell(
                crate::disclosure::button(
                    expansion_name,
                    expanded,
                    t.length(Length::Icon).px().min(15.0),
                ),
                disabled || !visible,
                disabled_tag,
                set_expansion,
            )
            .key("expansion"),
            true,
        ))
        .child(timeline.unwrap_or_else(|| rune::el().w(ROW_BUTTON_SIZE).a11y_hidden()));
    if is_last {
        line.min_h(33.0)
    } else {
        line.border_sides([0.0, 0.0, 1.0, 0.0], row_divider)
            .border_layout()
    }
}

pub fn timeline_toggle<S: 'static>(
    label: &str,
    on: bool,
    disabled: bool,
    disabled_tag: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let glyph = if on {
        &TIMELINE_MARKER_ON
    } else {
        &TIMELINE_MARKER_OFF
    };
    let button = IconButton::toggle(glyph, label, on)
        .neutral_treatment()
        .icon_size(ROW_BUTTON_SIZE);
    toggle_cell(button, disabled, disabled_tag, press).key("timeline-visibility")
}

fn toggle_cell<S: 'static>(
    button: crate::icon_button::IconButton<S>,
    disabled: bool,
    disabled_tag: &str,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let cell = button
        .size(ROW_BUTTON_SIZE)
        .disabled(disabled)
        .disabled_opacity(TOGGLE_DISABLED_OPACITY)
        .activate_on_space(false)
        .on_press_tx(press);
    #[cfg(target_arch = "wasm32")]
    let cell = if disabled {
        cell.description(disabled_tag)
    } else {
        cell
    };
    #[cfg(not(target_arch = "wasm32"))]
    let _ = disabled_tag;
    cell.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn trigger_omits_help_tooltip_while_open_and_preserves_label_and_expanded() {
        let mut rt = Runtime::new(
            false,
            |open, _| {
                layout::with_appearance(true, || {
                    trigger("Message content", *open, false, |_: &mut bool, _| {}).key("trigger")
                })
            },
            (120.0, 60.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let closed = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("trigger"))
            .expect("closed trigger");
        assert_eq!(closed.label.as_deref(), Some("Message content"));
        assert_eq!(closed.help.as_deref(), Some("Message content"));
        assert!(
            rt.accessibility_json().to_string().contains("collapsed"),
            "closed trigger must report collapsed state"
        );

        rt.update(|open, _| *open = true);
        rt.frame(0.02);
        let opened = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("trigger"))
            .expect("open trigger");
        assert_eq!(opened.label.as_deref(), Some("Message content"));
        assert_eq!(
            opened.help, None,
            "open trigger must omit hover tooltip so it does not float over the popover"
        );
        assert!(
            rt.accessibility_json().to_string().contains("expanded"),
            "open trigger must keep expanded state"
        );
    }

    #[test]
    fn popup_returns_focus_on_unmount_and_clamps_inside_bounds() {
        #[derive(Default)]
        struct State {
            open: bool,
            outside_hits: usize,
        }

        let mut rt = Runtime::new(
            State {
                open: true,
                outside_hits: 0,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    let mut overlays = Vec::new();
                    if s.open {
                        overlays.push(popup(
                            "filters-trigger",
                            Some("filters-bounds"),
                            "Message content",
                            "Filter transcript rows",
                            layout::button("Preset", false, |_: &mut State| {})
                                .key("filters-inner"),
                            col().w_full(),
                            POPOVER_WIDTH,
                            360.0,
                            |s: &mut State, _| s.open = false,
                        ));
                    }
                    let scene = col()
                        .key("filters-bounds")
                        .size(360.0, 360.0)
                        .child(
                            trigger("Message content", s.open, false, |s: &mut State, _| {
                                s.open = !s.open;
                            })
                            .key("filters-trigger"),
                        )
                        .child(
                            layout::button("Outside", false, |s: &mut State| s.outside_hits += 1)
                                .key("outside")
                                .absolute(240.0, 300.0),
                        );
                    layout::with_overlays(scene, overlays)
                })
            },
            (360.0, 360.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(0.02);

        let bounds = rt.presented("filters-bounds").expect("bounds").0;
        let pop = rt.presented("transcript-filters").expect("popup").0;
        assert!(
            pop[0] >= bounds[0] - 0.5 && pop[0] + pop[2] <= bounds[0] + bounds[2] + 0.5,
            "popup {pop:?} must stay clamped inside {bounds:?}"
        );

        // Unmounting while inner control is focused returns focus to the trigger anchor.
        rt.update(|_, tx| tx.focus("filters-inner", true));
        rt.frame(0.02);
        rt.update(|s, _| s.open = false);
        rt.frame(0.02);
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("filters-trigger"));

        // Re-open via trigger, then clicking outside dismisses and passes through.
        let (tx, ty) = rt.find("filters-trigger").expect("trigger");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.02);
        assert!(rt.state.open);
        let (ox, oy) = rt.find("outside").expect("outside");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.02);
        assert!(!rt.state.open);
        assert_eq!(rt.state.outside_hits, 1);
    }
}
