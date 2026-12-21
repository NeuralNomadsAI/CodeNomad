//! Shared segmented-control wiring and roving keyboard behavior for CodeNomad Rune.
//!
//! Every segmented control in the theme — both kit-styled [`rune_kit::SegmentedControl`] instances
//! and product-chrome strips built with [`CustomSegmented`] — runs on one navigation mechanism:
//! WAI-ARIA `radiogroup` / `radio` with Rune's native roving `focus_group()` (Left/Right/Up/Down,
//! `Home`/`End`, automatic RTL direction inversion, disabled-item skipping, repeat-safe
//! `Enter`/`Space` activation, and zero double validation).
//!
//! Focus movement and value commit are explicitly separated via [`SegmentedActivation`]:
//! - [`SegmentedActivation::FollowsFocus`]: arrow / `Home` / `End` moves focus and selects.
//! - [`SegmentedActivation::ExplicitCommit`]: arrow / `Home` / `End` moves focus only
//!   (`El::no_focus_follows`); `Enter`, `Space`, or pointer press commits the focused segment.

use crate::layout::{self, Layout};
use crate::selection_controls::{Radio, RadioGroup};
use crate::{Length, Space, TextRole, tokens};
use rune::{Color, Direction, El, Tx, row, text};
use rune_kit::SegmentedControl;
use std::rc::Rc;

/// Whether moving roving focus automatically commits the newly focused segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SegmentedActivation {
    /// Moving focus with arrows, `Home`, or `End` also activates the focused segment.
    #[default]
    FollowsFocus,
    /// Moving focus with arrows, `Home`, or `End` moves focus only; `Enter`, `Space`,
    /// or click commits the focused segment.
    ExplicitCommit,
}

/// Interactive availability for a segmented group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SegmentedAvailability {
    /// Interactive and focusable.
    #[default]
    Enabled,
    /// Hard-disabled (`El::disabled(true)`): removed from focus/roving order and inert.
    Disabled,
    /// Soft-disabled (`El::aria_disabled(true)`): remains focusable so keyboard focus survives
    /// in-flight async writes, while click, `Enter`, and `Space` are inert.
    AriaDisabledFocusable,
}

/// Builds a kit-styled [`SegmentedControl`] sized to fit its widest segment (equal columns).
#[allow(clippy::too_many_arguments)]
pub(crate) fn kit_fit<S: 'static>(
    key: Option<&str>,
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    disabled: bool,
    activation: SegmentedActivation,
    locale: Option<&str>,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    let choose = Rc::new(choose);
    let mut control = SegmentedControl::new(options, selected)
        .label(label)
        .fit()
        .on_pick(move |s: &mut S, index, tx: &mut Tx| choose(s, index, tx));
    if let Some(key) = key {
        control = control.key(key);
        for index in 0..options.len() {
            control = control.segment_key(index, format!("{key}-{index}"));
        }
    }
    if disabled {
        for index in 0..options.len() {
            control = control.segment_state(index, rune_kit::State::Disabled);
        }
    }
    if activation == SegmentedActivation::ExplicitCommit {
        control = control.no_focus_follows();
    }
    apply_rtl_direction(control.build(&crate::kit(layout::dark())), locale)
}

fn apply_rtl_direction(root: El, locale: Option<&str>) -> El {
    if locale.is_some_and(|loc| crate::catalogue::direction(loc) == "rtl") {
        root.dir(Direction::Rtl)
    } else {
        root
    }
}

/// One segment inside a [`CustomSegmented`] strip.
pub(crate) struct CustomSegment {
    key: String,
    label: String,
    visual: El,
    disabled: bool,
}

impl CustomSegment {
    pub(crate) fn new(key: impl Into<String>, label: impl Into<String>, visual: El) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            visual,
            disabled: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

type SegmentPicker = Box<dyn Fn(usize, Radio) -> Radio>;

/// Unified builder for product-chrome segmented strips (`theme_segments`, `fit_modes`,
/// `filter_bar`, `permissions_toggle`) sharing the same `focus_group()` navigation contract as
/// [`rune_kit::SegmentedControl`].
pub(crate) struct CustomSegmented {
    key: String,
    label: String,
    selected: Option<usize>,
    activation: SegmentedActivation,
    availability: SegmentedAvailability,
    locale: Option<String>,
    container: Option<El>,
    items: Vec<CustomSegment>,
    pick: Option<SegmentPicker>,
}

impl CustomSegmented {
    pub(crate) fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            selected: None,
            activation: SegmentedActivation::FollowsFocus,
            availability: SegmentedAvailability::Enabled,
            locale: None,
            container: None,
            items: Vec::new(),
            pick: None,
        }
    }

    pub(crate) fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    pub(crate) fn activation(mut self, activation: SegmentedActivation) -> Self {
        self.activation = activation;
        self
    }

    pub(crate) fn availability(mut self, availability: SegmentedAvailability) -> Self {
        self.availability = availability;
        self
    }

    pub(crate) fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    pub(crate) fn container(mut self, container: El) -> Self {
        self.container = Some(container);
        self
    }

    pub(crate) fn items(mut self, items: impl IntoIterator<Item = CustomSegment>) -> Self {
        self.items.extend(items);
        self
    }

    pub(crate) fn on_select<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize) + Clone + 'static,
    ) -> Self {
        self.pick = Some(Box::new(move |index, radio| {
            let f = f.clone();
            radio.on_select(move |s: &mut S| f(s, index))
        }));
        self
    }

    pub(crate) fn on_select_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
    ) -> Self {
        self.pick = Some(Box::new(move |index, radio| {
            let f = f.clone();
            radio.on_select_tx(move |s: &mut S, tx: &mut Tx| f(s, index, tx))
        }));
        self
    }

    pub(crate) fn build(self) -> El {
        let group_disabled = self.availability == SegmentedAvailability::Disabled;
        let aria_disabled = self.availability == SegmentedAvailability::AriaDisabledFocusable;
        let pick = self.pick.as_ref();
        let items = self.items.into_iter().enumerate().map(|(index, item)| {
            let active = self.selected == Some(index);
            let item_disabled = group_disabled || item.disabled;
            let mut radio = Radio::custom(item.key.clone(), item.label, active, item.visual)
                .key(item.key)
                .disabled(item_disabled)
                .aria_disabled_focusable(!item_disabled && aria_disabled);
            if !item_disabled
                && !aria_disabled
                && let Some(pick) = pick
            {
                radio = pick(index, radio);
            }
            radio
        });
        let mut group = RadioGroup::new(self.key, self.label)
            .horizontal()
            .disabled(group_disabled)
            .aria_disabled(aria_disabled)
            .items(items);
        if self.activation == SegmentedActivation::ExplicitCommit {
            group = group.no_focus_follows();
        }
        if let Some(container) = self.container {
            group = group.container(container);
        }
        apply_rtl_direction(group.build(), self.locale.as_deref())
    }
}

/// Shared chip-style segmented filter bar used by the Direct and Notification History panels.
#[allow(clippy::too_many_arguments)]
pub(crate) fn filter_bar<S: 'static, F: Copy + PartialEq + 'static, const N: usize>(
    group_key: &'static str,
    item_key_prefix: &'static str,
    group_label: &str,
    active: F,
    labels: [(F, &str); N],
    key_suffix: fn(F) -> &'static str,
    wrap: bool,
    select: impl Fn(&mut S, F, &mut Tx) + Clone + 'static,
) -> El {
    let t = tokens(layout::dark());
    let xxs = t.space(Space::Xxs).px();
    let xs = t.space(Space::Xs).px();
    let sm = t.space(Space::Sm).px();
    let md = t.space(Space::Md).px();
    let control_h = t.length(Length::Control).px();
    let btn_h = t.length(Length::ControlSmall).px();
    let filter_font = t.with_weight(t.text_tight(TextRole::Small), "font-weight-medium");
    let focus_w = t.metric("windowIconFocus", "outlineWidth").px();
    let focus_o = t.metric("windowIconFocus", "outlineOffset").px();
    let filter_px = (xs + xxs).min(sm);

    let mut container = row()
        .key(group_key)
        .full_width()
        .min_h(control_h)
        .px(md)
        .py(xs)
        .center_y()
        .gap(xs);
    if wrap {
        container = container.wrap();
    }
    let container = container
        .fill(t.color("surface-subtle"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"));

    let filters = labels.map(|(f, _)| f);
    let selected = filters.iter().position(|&filter| filter == active);
    let items = labels.into_iter().map(|(filter, label)| {
        let is_active = filter == active;
        let key = format!("{item_key_prefix}{}", key_suffix(filter));
        let chip = row()
            .min_h(btn_h)
            .px(filter_px)
            .center()
            .fill(if is_active {
                t.color("selection-neutral-strong-bg")
            } else {
                Color::TRANSPARENT
            })
            .hover(if is_active {
                t.color("selection-neutral-strong-bg")
            } else {
                t.color("surface-interactive-hover")
            })
            .border(
                1.0,
                t.color(if is_active {
                    "border-divider"
                } else {
                    "border-base"
                }),
            )
            .focus_ring(focus_w, focus_o, t.color("focus-ring-color"))
            .child(
                text(label)
                    .font(filter_font)
                    .color(t.color(if is_active {
                        "text-primary"
                    } else {
                        "text-secondary"
                    }))
                    .a11y_hidden(),
            );
        CustomSegment::new(key, label, chip)
    });
    CustomSegmented::new(group_key, group_label)
        .selected(selected)
        .container(container)
        .items(items)
        .on_select_tx(move |s: &mut S, index, tx| {
            if let Some(&filter) = filters.get(index) {
                select(s, filter, tx);
            }
        })
        .build()
}

#[cfg(test)]
#[path = "segmented_tests.rs"]
mod tests;
