use super::{SettingsPicker, SettingsSelect, blend, stacked_controls};
use crate::{
    layout,
    segmented::{CustomSegment, CustomSegmented, SegmentedActivation, SegmentedAvailability},
    tokens,
};
use rune::{El, row, text};

pub fn segments<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    disabled: bool,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    crate::segmented::kit_fit(
        None,
        label,
        options,
        selected,
        disabled,
        SegmentedActivation::FollowsFocus,
        None,
        move |s, index, _| choose(s, index),
    )
}

/// Appearance segmented control matching Solid `.theme-scheme-appearance-options` and
/// `.theme-scheme-appearance-option[data-selected="true"]` (`theme-scheme-settings.css:73-98`):
/// 1px `border-base` frame with 1px dividers, 68px minimum option width, 12px text, and
/// 12% accent tint blended over `surface-control`.
pub fn theme_segments<S: 'static>(
    group_key: &str,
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
    let container = row()
        .border(1.0, border)
        .border_layout()
        .gap(1.0)
        .fill(border);
    let items = options.iter().enumerate().map(|(index, &option)| {
        let active = selected == Some(index);
        let fill = if active { selected_bg } else { control_bg };
        let hover_fill = blend(t.color("text-primary"), fill, 0.04);
        let ink = if active {
            t.color("text-primary")
        } else {
            t.color("text-secondary")
        };
        let mut segment = row()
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
            segment = segment.hover(hover_fill);
        }
        CustomSegment::new(format!("{group_key}-segment{index}"), option, segment)
    });
    CustomSegmented::new(group_key, label)
        .selected(selected)
        .availability(if disabled {
            SegmentedAvailability::Disabled
        } else {
            SegmentedAvailability::Enabled
        })
        .container(container)
        .items(items)
        .on_select(choose)
        .build()
}

pub(super) const PICKER_WIDTH: f32 = 320.0;
const WIDE_PICKER_WIDTH: f32 = 360.0;
pub(super) const LANGUAGE_PICKER_WIDTH: f32 = 180.0;
const PALETTE_PICKER_WIDTH: f32 = 160.0;

/// Segments whose selection commits a change. Navigation only moves focus.
#[cfg(test)]
pub(crate) fn committing_segments<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    locale: &str,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    crate::segmented::kit_fit(
        None,
        label,
        options,
        selected,
        false,
        SegmentedActivation::ExplicitCommit,
        Some(locale),
        move |s, index, _| choose(s, index),
    )
}

fn sized_picker(key: &str, label: &str, options: &[&str], width: f32) -> SettingsSelect {
    SettingsSelect::new(key, options)
        .label(label)
        .width(width)
        .height(30.0)
}

pub fn picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    sized_picker(key, label, options, PICKER_WIDTH)
}

pub fn wide_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    sized_picker(key, label, options, WIDE_PICKER_WIDTH)
}

pub fn wide_options_picker(
    key: &str,
    label: &str,
    options: impl IntoIterator<Item = crate::select::SelectOption>,
) -> SettingsSelect {
    SettingsSelect::options(key, options)
        .label(label)
        .width(WIDE_PICKER_WIDTH)
        .height(30.0)
}

pub fn full_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    SettingsSelect::new(key, options)
        .label(label)
        .height(30.0)
        .fill()
}

pub fn language_picker(key: &str, label: &str, options: &[&str]) -> SettingsSelect {
    sized_picker(key, label, options, LANGUAGE_PICKER_WIDTH)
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

pub fn build_picker(control: impl SettingsPicker, layers: &mut Vec<El>) -> El {
    control.build_picker_el(false, layers)
}

/// Builds a picker that expands to full row width only when rendered inside a stacked mobile row
/// (`with_stacked(true)`), keeping horizontal/inline pickers at their fixed width.
pub fn build_stacked_picker(control: impl SettingsPicker, layers: &mut Vec<El>) -> El {
    control.build_picker_el(stacked_controls(), layers)
}
