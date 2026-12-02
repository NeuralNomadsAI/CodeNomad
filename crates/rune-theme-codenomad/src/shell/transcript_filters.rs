//! Conversation header "Message content" icon trigger, anchored popover, and filter rows.
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{Color, El, Icon, Key, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Placement, Select, SelectAppearance};
use std::rc::Rc;

pub const POPOVER_WIDTH: f32 = 288.0;
const MIN_POPOVER_WIDTH: f32 = 220.0;
const ROW_BUTTON_SIZE: f32 = 24.0;
const ROW_ICON_SIZE: f32 = 16.0;
// Match Solid's 4px vertical row padding (24px control + 2*4px padding + 1px divider = 33px).
const ROW_PAD_Y: f32 = 4.0;
const DEFAULT_LIST_MAX_HEIGHT: f32 = 676.0;
const LIST_VIEWPORT_OVERHEAD: f32 = 124.0;
const MIN_LIST_MAX_HEIGHT: f32 = 200.0;

use crate::icons::{
    BOOK_OPEN, BRAIN, CHECK_SQUARE, CODE, COINS, GLOBE, GRADUATION_CAP, HELP_CIRCLE, INFO, LAYERS,
    LAYOUT_GRID, LOG_IN, PAPERCLIP, STETHOSCOPE, TERMINAL, X_MARK,
};
pub use crate::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, LIST_FILTER};

pub static EYE: Icon = Icon {
    name: "lucide-eye",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/></g>"#,
};

pub static EYE_OFF: Icon = Icon {
    name: "lucide-eye-off",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/></g>"#,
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
    let dark = layout::dark();
    let kit = crate::shell::icon_toggle_kit(dark, open);
    let press = Rc::new(press);
    let click = press.clone();
    let mut button = IconButton::new(&LIST_FILTER)
        .label(label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
        .expanded(open)
        .on_press_tx(move |s, tx| click(s, tx));
    if !open {
        button = button.help(label);
    }
    button.build(&kit).on_key(enter_action(press))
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
        .appearance(SelectAppearance::Field)
        .width(width)
}

/// Builds the Message content preset selector with compact 11.5px trigger text matching Solid.
pub fn build_preset_picker(control: Select, layers: &mut Vec<El>) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let mut k = crate::kit(dark).clone();
    k.c.bg_base = t.color("surface-control");
    k.c.layer_01 = t.color("surface-overlay");
    k.ty.ui_compact = TextStyle::new(11.5, t.number("font-weight-regular").px()).lh(16.0);
    k.elevation = k.elevation.with_input(vec![rune::Shadow {
        inset: true,
        spread: 1.0,
        color: t.color("border-base"),
        ..Default::default()
    }]);
    control
        .appearance(SelectAppearance::Field)
        .build(&k, layers)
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
            text(message)
                .remaining()
                .shrink()
                .min_w(0.0)
                .wrap_anywhere()
                .role("alert"),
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
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base").alpha(0.5))
        .child(
            text(label)
                .role("heading")
                .key("transcript-filters-title")
                .font(t.text(TextRole::Label))
                .color(t.color("text-secondary")),
        );
    let trigger = anchor.to_owned();
    let dismiss = Rc::new(dismiss);
    let body = col()
        .key("transcript-filters")
        .role("dialog")
        .label(label)
        .description(description)
        // The surface occludes controls beneath its padding and non-interactive text.
        .preserve_focus_on_press(true)
        .on_background_press_tx(|_: &mut S, tx| tx.live_only())
        // Apply after `on_background_press_tx`, which sets `focusable(false)`, so the
        // dialog container can receive programmatic focus when inner controls are disabled.
        .focusable(true)
        .tab_index(-1)
        .on_secondary_press(|_: &mut S, _, tx| tx.live_only())
        .on_any_press(move |_: &mut S, _, point, tx| {
            if (0.0..point.w).contains(&point.x) && (0.0..point.h).contains(&point.y) {
                tx.live_only();
                return;
            }
            let dismiss = dismiss.clone();
            tx.element_at_in(
                &trigger,
                point.window_x,
                point.window_y,
                move |s: &mut S, hit, tx| {
                    if hit.is_none() {
                        dismiss(s, tx);
                    }
                },
            );
        })
        .w(popup_width)
        .min_h(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base").alpha(0.5))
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
                .child(rows),
        );
    let pop = rune_kit::popover::anchored(
        &crate::kit(dark),
        body,
        anchor,
        Placement::BottomEnd,
        t.popover_panel_gap(),
    );
    if let Some(container) = bounds {
        pop.anchored_in(container)
    } else {
        pop
    }
}

#[allow(clippy::too_many_arguments)]
pub fn filter_row<S: 'static>(
    kind: RowIcon,
    label: &str,
    visibility: (&str, bool, impl Fn(&mut S, &mut Tx) + 'static),
    expansion: (&str, bool, impl Fn(&mut S, &mut Tx) + 'static),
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
                .truncate(),
        )
        .child(decorate(
            toggle_cell(
                icon(
                    if visible { &EYE } else { &EYE_OFF },
                    t.length(Length::Icon).px().min(15.0),
                )
                .a11y_hidden(),
                visibility_name,
                disabled,
                disabled_tag,
                visible,
                set_visibility,
            )
            .key("visibility"),
            false,
        ))
        .child(decorate(
            toggle_cell(
                crate::disclosure::chevron(expanded, t.length(Length::Icon).px().min(15.0)),
                expansion_name,
                disabled || !visible,
                disabled_tag,
                expanded && visible,
                set_expansion,
            )
            .key("expansion"),
            true,
        ));
    if is_last {
        line.min_h(33.0)
    } else {
        line.border_sides([0.0, 0.0, 1.0, 0.0], row_divider)
            .border_layout()
    }
}

fn toggle_cell<S: 'static>(
    glyph: El,
    label: &str,
    disabled: bool,
    disabled_tag: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let active_bg = t.color("border-base").alpha(0.20);
    let hover_bg = t.color("surface-interactive-hover");
    let fg = if disabled {
        t.color("text-muted").alpha(0.35)
    } else if active {
        t.color("text-secondary")
    } else {
        t.color("text-muted")
    };
    let press = Rc::new(press);
    let click = press.clone();
    let cell = row()
        .size(ROW_BUTTON_SIZE, ROW_BUTTON_SIZE)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .checked(active)
        .fill(if active && !disabled {
            active_bg
        } else {
            Color::TRANSPARENT
        })
        .child(glyph.color(fg));
    #[cfg(target_arch = "wasm32")]
    let cell = if disabled {
        cell.description(disabled_tag)
    } else {
        cell
    };
    #[cfg(not(target_arch = "wasm32"))]
    let _ = disabled_tag;
    if disabled {
        cell.disabled(true)
    } else {
        cell.focusable(true)
            .hover(hover_bg)
            .cursor(rune::Cursor::Pointer)
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(move |s, key, tx| {
                if key.key != Key::Enter || key.mods != rune::Mods::default() {
                    return false;
                }
                press(s, tx);
                true
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn message_content_menu_uses_33px_rows_and_11_5px_preset_selector_text() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    let mut layers = Vec::new();
                    let picker = build_preset_picker(
                        preset_picker("filters-preset", "Preset", &["Standard", "Minimal"], 288.0)
                            .current(Some("Standard")),
                        &mut layers,
                    );
                    col()
                        .w(288.0)
                        .child(preset_section(picker))
                        .child(
                            filter_row(
                                RowIcon::Thinking,
                                "Thinking",
                                ("Hide", true, |_: &mut (), _| {}),
                                ("Collapse", true, |_: &mut (), _| {}),
                                false,
                                "",
                                false,
                                |el, _| el,
                            )
                            .key("row-mid"),
                        )
                        .child(
                            filter_row(
                                RowIcon::Bash,
                                "Shell",
                                ("Hide", true, |_: &mut (), _| {}),
                                ("Expand", false, |_: &mut (), _| {}),
                                false,
                                "",
                                true,
                                |el, _| el,
                            )
                            .key("row-last"),
                        )
                })
            },
            (320.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        for key in ["row-mid", "row-last"] {
            let row_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(
                (row_el.rect[3] - 33.0).abs() <= 0.5,
                "Message content row {key} must be 33px tall, got {:?}",
                row_el.rect
            );
        }
        let trigger = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("filters-preset-trigger"))
            .expect("preset trigger");
        let prefix = format!("{}/", trigger.path);
        let trigger_text = elements
            .iter()
            .find(|el| el.path.starts_with(&prefix) && el.text.as_deref() == Some("Standard"))
            .expect("preset trigger text");
        assert_eq!(
            trigger_text.text_style.as_ref().map(|f| f.size),
            Some(11.5),
            "Message content preset selector text must be 11.5px, got {:?}",
            trigger_text.text_style
        );
    }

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
}
