use super::{SettingsPicker, SettingsSelect, blend, heading, stacked_controls};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::{SegmentedControl, Select, SelectAppearance};

pub fn preset_columns(viewport_width: f32) -> usize {
    // BA79: match Solid `@container chat-settings (min-width: 42rem)` (672 px) where all 5 preset
    // tiles sit on a single row, falling back to 2 columns in narrow containers.
    if viewport_width <= 0.0 || viewport_width >= 672.0 {
        5
    } else {
        2
    }
}

#[allow(clippy::too_many_arguments)]
pub fn preset_buttons<S: 'static>(
    label: &str,
    options: &[(&str, &str)],
    selected: Option<usize>,
    active_tag: &str,
    disabled_tag: &str,
    disabled: bool,
    columns: usize,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let accent = t.color("accent-primary");
    let border_base = t.color("border-base");
    let control_bg = t.color("surface-control");
    let selected_fill = blend(accent, control_bg, if dark { 0.16 } else { 0.12 });
    let selected_border = blend(accent, border_base, 0.72);
    let label_font = rune::TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-medium").px(),
    )
    .lh(16.0);
    let subtitle_size = t.number("font-size-xs").px();
    let subtitle_font = rune::TextStyle::new(subtitle_size, t.number("font-weight-regular").px())
        .lh(subtitle_size * t.number("line-height-normal").px());
    col()
        .key("transcript-presets")
        .role("radiogroup")
        .label(label)
        .full_width()
        .equal_columns(columns.max(1))
        .separate(Space::Sm)
        .children(options.iter().enumerate().map(|(index, &option)| {
            let (option, subtitle) = option;
            let active = selected == Some(index);
            let choose = choose.clone();
            let action = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| choose(s, index));
            let press = action.clone();
            let fill = if active { selected_fill } else { control_bg };
            let border_color = if active { selected_border } else { border_base };
            let mut card = row()
                .key(format!("transcript-preset-{index}"))
                .role("radio")
                .label(option)
                .checked(active)
                .disabled(disabled)
                .focusable(!disabled)
                .full_width()
                .min_w(0.0)
                .min_h(64.0)
                .fill(fill)
                .border(1.0, border_color)
                .children(active.then(|| el().w(3.0).full_height().fill(accent).a11y_hidden()))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .pad(Space::Sm)
                        .separate(Space::Xs)
                        .items_start()
                        .justify_start()
                        .child(
                            text(option)
                                .font(label_font)
                                .color(t.color("text-primary"))
                                .wrap()
                                .a11y_hidden(),
                        )
                        .child(
                            text(subtitle)
                                .font(subtitle_font)
                                .color(t.color("text-muted"))
                                .wrap_anywhere()
                                .a11y_hidden(),
                        ),
                );
            if !disabled {
                card = card
                    .hover(t.color("surface-hover"))
                    .on_press_tx(move |s, tx| press(s, tx))
                    .on_key(layout::enter_action(action));
            }
            let button = card.focus_ring(2.0, 2.0, kit.c.border_focus);
            #[cfg(target_arch = "wasm32")]
            let button = button.description(
                [
                    Some(subtitle),
                    active.then_some(active_tag),
                    disabled.then_some(disabled_tag),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", "),
            );
            #[cfg(not(target_arch = "wasm32"))]
            let _ = (active_tag, disabled_tag);
            #[cfg(not(target_arch = "wasm32"))]
            let button = button.description(subtitle);
            button
        }))
}

pub fn segments<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    disabled: bool,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let mut control = SegmentedControl::new(options, selected)
        .label(label)
        .fit()
        .on_pick(move |s, index, _| choose(s, index));
    if disabled {
        for index in 0..options.len() {
            control = control.segment_state(index, rune_kit::State::Disabled);
        }
    }
    control.build(&crate::kit(layout::dark()))
}

/// Appearance segmented control matching Solid `.theme-scheme-appearance-options` and
/// `.theme-scheme-appearance-option[data-selected="true"]` (`theme-scheme-settings.css:73-98`):
/// 1px `border-base` frame with 1px dividers, 68px minimum option width, 12px text, and
/// 12% accent tint blended over `surface-control`.
pub fn theme_segments<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    disabled: bool,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = crate::kit(dark);
    let control_bg = t.color("surface-control");
    let selected_bg = blend(t.color("accent-primary"), control_bg, 0.12);
    let border = t.color("border-base");
    let font = rune::TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-medium").px(),
    )
    .lh(16.0);
    let count = options.len();
    row()
        .role("radiogroup")
        .focus_group()
        .label(label)
        .aria_disabled(disabled)
        .border(1.0, border)
        .border_layout()
        .gap(1.0)
        .fill(border)
        .children(options.iter().enumerate().map(|(index, &option)| {
            let active = selected == Some(index);
            let fill = if active { selected_bg } else { control_bg };
            let hover_fill = blend(t.color("text-primary"), fill, 0.04);
            let ink = if active {
                t.color("text-primary")
            } else {
                t.color("text-secondary")
            };
            let pick_click = choose.clone();
            let pick_key = choose.clone();
            let mut segment = row()
                .key(format!("segment{index}"))
                .role("radio")
                .label(option)
                .position_in_set(index + 1, count)
                .checked(active)
                .disabled(disabled)
                .focusable(!disabled)
                .focus_selected(active)
                .min_w(68.0)
                .px(10.4)
                .py(5.6)
                .center()
                .fill(fill)
                .motion(rune::Spring::NONE)
                .focus_ring(2.0, 1.0, kit.c.border_focus)
                .child(text(option).font(font).color(ink).nowrap().a11y_hidden());
            if disabled {
                segment = segment.opacity(0.5);
            } else {
                segment = segment
                    .hover(hover_fill)
                    .on_press_tx(move |s: &mut S, _| pick_click(s, index))
                    .on_key(move |s: &mut S, event, tx| {
                        if event.mods != rune::Mods::default() {
                            return false;
                        }
                        match event.key {
                            rune::Key::Enter => {
                                if !tx.key_repeat() {
                                    pick_key(s, index);
                                }
                                true
                            }
                            rune::Key::Text(ref ch) if ch == " " => {
                                if !tx.key_repeat() {
                                    pick_key(s, index);
                                }
                                true
                            }
                            _ => false,
                        }
                    });
            }
            segment
        }))
}

pub(super) const PICKER_WIDTH: f32 = 320.0;
const WIDE_PICKER_WIDTH: f32 = 360.0;
pub(super) const LANGUAGE_PICKER_WIDTH: f32 = 180.0;
const COMPACT_PICKER_WIDTH: f32 = 136.0;
const PALETTE_PICKER_WIDTH: f32 = 160.0;

pub(super) fn table_width(compact: bool) -> f32 {
    if compact { COMPACT_PICKER_WIDTH } else { 200.0 }
}

/// Segments whose selection commits a change. Navigation only moves focus.
pub fn committing_segments<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    locale: &str,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let count = options.len();
    let rtl = crate::catalogue::direction(locale) == "rtl";
    segments(label, options, selected, false, choose.clone()).on_key(move |s, event, tx| {
        if event.mods != rune::Mods::default() {
            return false;
        }
        let Some(index) = tx
            .focused()
            .and_then(|key| key.strip_prefix("segment"))
            .and_then(|index| index.parse::<usize>().ok())
            .filter(|index| *index < count)
        else {
            return false;
        };
        let next = match event.key {
            rune::Key::Left if !rtl => (index + count - 1) % count,
            rune::Key::Right if rtl => (index + count - 1) % count,
            rune::Key::Right | rune::Key::Left | rune::Key::Down => (index + 1) % count,
            rune::Key::Up => (index + count - 1) % count,
            rune::Key::Home => 0,
            rune::Key::End => count - 1,
            rune::Key::Enter => {
                if !tx.key_repeat() {
                    choose(s, index);
                }
                return true;
            }
            _ => return false,
        };
        tx.focus(format!("segment{next}"), true);
        true
    })
}

fn sized_picker(key: &str, label: &str, options: &[&str], width: f32) -> SettingsSelect {
    SettingsSelect::new(key, options).label(label).width(width)
}

pub fn picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    sized_picker(key, label, options, PICKER_WIDTH)
}

pub fn wide_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    sized_picker(key, label, options, WIDE_PICKER_WIDTH)
}

pub fn full_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    SettingsSelect::new(key, options).label(label).fill()
}

pub fn language_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    SettingsSelect::new(key, options)
        .label(label)
        .width(LANGUAGE_PICKER_WIDTH)
}

pub fn palette_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    SettingsSelect::new(key, options)
        .label(label)
        .width(PALETTE_PICKER_WIDTH)
        .height(28.0)
        .align_start()
}

pub fn stepping_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    picker(key, label, options).step_closed(true)
}

pub fn wide_stepping_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    wide_picker(key, label, options).step_closed(true)
}

pub fn table_picker(key: &str, label: &str, options: &[&str], compact: bool) -> SettingsSelect {
    SettingsSelect::new(key, options)
        .label(label)
        .width(table_width(compact))
}

pub fn build_picker(control: impl SettingsPicker, layers: &mut Vec<El>) -> El {
    control.build_picker_el(false, layers)
}

/// Builds a picker that expands to full row width only when rendered inside a stacked mobile row
/// (`with_stacked(true)`), keeping horizontal/inline pickers at their fixed width.
pub fn build_stacked_picker(control: impl SettingsPicker, layers: &mut Vec<El>) -> El {
    control.build_picker_el(stacked_controls(), layers)
}

pub fn transcript_popup<S: 'static>(
    trigger: &str,
    label: &str,
    content: El,
    viewport: &layout::DrawnRect,
    dismiss: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let theme = tokens(dark);
    let body = col()
        .key("transcript-filters")
        .role("dialog")
        .label(label)
        .focus_return(trigger)
        .modal_tx(true, dismiss)
        // transcript-filters.css: width 18rem, an independently scrolling list.
        .w(288.0)
        .fill(theme.color("surface-overlay"))
        .border(1.0, theme.color("border-base"))
        .child(heading(label))
        .child(
            col()
                .max_h(400.0)
                .drawn_rect_into(viewport)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(content),
        );
    rune_kit::popover::anchored(
        &crate::kit(dark),
        body,
        trigger,
        rune_kit::Placement::BottomEnd,
        theme.popover_panel_gap(),
    )
}

pub fn transcript_preset_picker(key: &str, label: &str, options: &[&str]) -> Select {
    Select::new(key, options)
        .label(label)
        .width(272.0)
        .appearance(SelectAppearance::Field)
}

pub fn transcript_filter_row<S: 'static>(
    label: &str,
    visibility: (&str, bool, impl Fn(&mut S, &mut rune::Tx) + 'static),
    expansion: (&str, bool, impl Fn(&mut S, &mut rune::Tx) + 'static),
    disabled: bool,
    disabled_tag: &str,
    decorate: impl Fn(El, bool) -> El,
) -> El {
    use crate::git_panel::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE};
    fn filter_button<S: 'static>(
        glyph: &'static rune::Icon,
        label: &str,
        disabled: bool,
        disabled_tag: &str,
        active: bool,
        mirror_in_rtl: bool,
        press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    ) -> El {
        let press = std::rc::Rc::new(press);
        let by_pointer = press.clone();
        let button = if mirror_in_rtl {
            crate::git_panel::icon_button_mirrored(
                glyph,
                label,
                disabled,
                Some(active),
                move |s, tx| by_pointer(s, tx),
            )
        } else {
            crate::git_panel::icon_button(glyph, label, disabled, Some(active), move |s, tx| {
                by_pointer(s, tx)
            })
        };
        #[cfg(target_arch = "wasm32")]
        let button = if disabled {
            button.description(disabled_tag)
        } else {
            button
        };
        #[cfg(not(target_arch = "wasm32"))]
        let _ = disabled_tag;
        if disabled {
            button
        } else {
            button.on_key(move |s, key, tx| {
                if key.key != rune::Key::Enter {
                    return false;
                }
                press(s, tx);
                true
            })
        }
    }
    let (visibility_name, visible, set_visibility) = visibility;
    let (expansion_name, expanded, set_expansion) = expansion;
    row()
        .role("group")
        .label(label)
        .full_width()
        .center_y()
        .pad(Space::Xs)
        .child(
            text(label)
                .text_role(TextRole::Label)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(decorate(
            filter_button(
                &EYE,
                visibility_name,
                disabled,
                disabled_tag,
                visible,
                false,
                set_visibility,
            )
            .key("visibility"),
            false,
        ))
        .child(decorate(
            filter_button(
                if expanded {
                    &CHEVRON_DOWN
                } else {
                    &CHEVRON_RIGHT
                },
                expansion_name,
                disabled || !visible,
                disabled_tag,
                expanded,
                !expanded,
                set_expansion,
            )
            .key("expansion"),
            true,
        ))
}
