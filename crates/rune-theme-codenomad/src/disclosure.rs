//! Shared animated disclosure chevrons and unified disclosure builders over
//! [`rune_kit::headless::Disclosure`].

use crate::{Space, icon_button::IconButton, kit, layout, tokens, workspace_tree::icons};
use rune::{Anim, Color, El, Spring, Tx, TxHandler, col, icon, row};
use std::{
    f32::consts::{FRAC_PI_2, PI},
    marker::PhantomData,
};

/// Critically-damped spring driven by `.disclosure-chevron`'s generated CSS duration token.
fn spring() -> Spring {
    kit(layout::dark()).motion.disclosure
}

/// Animated 90° disclosure chevron (`>` → `v`), keeping Solid's default non-mirrored RTL turn.
pub(crate) fn chevron(open: bool, size: f32) -> El {
    icon(&icons::CHEVRON_RIGHT, size)
        .key("disclosure-chevron")
        .icon_rotation(if open { FRAC_PI_2 } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}

/// Animated 90° disclosure chevron (`>` → `v`) mirrored in RTL (closed points left, open points down).
pub(crate) fn chevron_rtl(open: bool, size: f32) -> El {
    chevron(open, size).mirror_in_rtl()
}

pub(crate) fn transcript_chevron(open: bool) -> El {
    chevron_rtl(open, 12.0).color(kit(layout::dark()).c.icon_muted)
}

pub(crate) fn button<S: 'static>(label: &str, open: bool, size: f32) -> IconButton<S> {
    IconButton::disclosure(&icons::CHEVRON_RIGHT, label, open)
        .neutral_treatment()
        .custom_glyph(chevron(open, size))
}

/// Animated 180° selector chevron (`v` → `^`) for combobox/select triggers and dock toggles.
pub(crate) fn selector_chevron(open: bool, size: f32) -> El {
    icon(&icons::CHEVRON_DOWN, size)
        .key("selector-chevron")
        .icon_rotation(if open { PI } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}

/// Hover background treatment for a disclosure trigger or header bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HoverFill {
    /// Subtle translucent overlay (`surface-hover-overlay`).
    #[default]
    Overlay,
    /// Solid surface hover (`surface-hover`).
    Surface,
    /// No hover background (e.g. parent row owns hover or trigger uses text-color rollover).
    None,
}

impl HoverFill {
    fn apply(self, el: El, t: &crate::Tokens) -> El {
        match self {
            Self::Overlay => el.hover(t.color("surface-hover-overlay")),
            Self::Surface => el.hover(t.color("surface-hover")),
            Self::None => el,
        }
    }
}

/// Keyboard focus-ring geometry for a disclosure trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FocusRing {
    /// Inset focus ring (`windowIconFocus.outlineWidth`, `-outline`, `focus-ring-color`).
    #[default]
    Inset,
    /// Outset 2px focus ring (`2.0`, `2.0`, `focus-ring-color`).
    Outset,
    /// Caller supplies a custom focus ring (e.g. accent ink with explicit radius).
    None,
}

impl FocusRing {
    fn apply(self, el: El, t: &crate::Tokens) -> El {
        match self {
            Self::Inset => {
                let outline = t.metric("windowIconFocus", "outlineWidth").px();
                el.focus_ring(outline, -outline, t.color("focus-ring-color"))
            }
            Self::Outset => el.focus_ring(2.0, 2.0, t.color("focus-ring-color")),
            Self::None => el,
        }
    }
}

/// Styled wrapper over [`rune_kit::headless::Disclosure`].
///
/// Guarantees `role("button")`, `expanded(open)`, `focusable(!disabled)`, `disabled`, native
/// `Enter` + `Space` activation (`press_on_return()` + `on_press`), optional `label`/`help`,
/// hover fill, and focus ring. Trigger-only builds clear `aria-controls` unless `.controls(key)`
/// was explicitly supplied.
pub(crate) struct Disclosure<S: 'static> {
    key: Option<String>,
    trigger_key: Option<String>,
    content_key: Option<String>,
    controls: Option<String>,
    open: bool,
    disabled: bool,
    label: Option<String>,
    help: Option<String>,
    hover: HoverFill,
    focus_ring: FocusRing,
    trigger: Option<El>,
    content: Option<El>,
    toggle: Option<TxHandler>,
    _state: PhantomData<fn(&mut S)>,
}

impl<S: 'static> Disclosure<S> {
    pub(crate) fn new(open: bool) -> Self {
        Self {
            key: None,
            trigger_key: None,
            content_key: None,
            controls: None,
            open,
            disabled: false,
            label: None,
            help: None,
            hover: HoverFill::default(),
            focus_ring: FocusRing::default(),
            trigger: None,
            content: None,
            toggle: None,
            _state: PhantomData,
        }
    }

    pub(crate) fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub(crate) fn trigger_key(mut self, key: impl Into<String>) -> Self {
        self.trigger_key = Some(key.into());
        self
    }

    pub(crate) fn content_key(mut self, key: impl Into<String>) -> Self {
        self.content_key = Some(key.into());
        self
    }

    #[allow(dead_code)]
    pub(crate) fn controls(mut self, key: impl Into<String>) -> Self {
        self.controls = Some(key.into());
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub(crate) fn maybe_label(mut self, label: Option<String>) -> Self {
        self.label = label;
        self
    }

    pub(crate) fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub(crate) fn maybe_help(mut self, help: Option<String>) -> Self {
        self.help = help;
        self
    }

    pub(crate) fn hover(mut self, hover: HoverFill) -> Self {
        self.hover = hover;
        self
    }

    pub(crate) fn focus_ring(mut self, ring: FocusRing) -> Self {
        self.focus_ring = ring;
        self
    }

    pub(crate) fn trigger(mut self, trigger: El) -> Self {
        self.trigger = Some(trigger);
        self
    }

    pub(crate) fn content_with(mut self, render: impl FnOnce() -> El) -> Self {
        if self.open {
            self.content = Some(render());
        }
        self
    }

    pub(crate) fn on_toggle(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.toggle = Some(TxHandler::new(move |s: &mut S, _| f(s)));
        self
    }

    pub(crate) fn on_toggle_tx(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle = Some(TxHandler::new(f));
        self
    }

    pub(crate) fn on_toggle_handler(mut self, handler: TxHandler) -> Self {
        self.toggle = Some(handler);
        self
    }

    fn into_headless(
        self,
        dark: bool,
        trigger_only: bool,
    ) -> (
        rune_kit::headless::Disclosure,
        Option<String>,
        Option<String>,
    ) {
        let t = tokens(dark);
        let mut trigger = self.trigger.unwrap_or_else(row);
        if !self.disabled {
            trigger = self.hover.apply(trigger, t).cursor(rune::Cursor::Pointer);
        }
        trigger = self.focus_ring.apply(trigger, t);

        let root_key = self.key.unwrap_or_else(|| "disclosure".into());
        let mut disc = rune_kit::headless::Disclosure::new(root_key.clone(), self.open)
            .disabled(self.disabled)
            .trigger(trigger);
        if let Some(tk) = self.trigger_key {
            disc = disc.trigger_key(tk);
        } else if trigger_only {
            disc = disc.trigger_key(root_key);
        }
        if let Some(ck) = self.content_key {
            disc = disc.content_key(ck);
        }
        if let Some(label) = self.label {
            disc = disc.label(label);
        }
        if let Some(content) = self.content {
            disc = disc.content(content);
        }
        if let Some(toggle) = self.toggle {
            disc = disc.on_toggle_handler(toggle);
        }
        (disc, self.help, self.controls)
    }

    /// Builds only the disclosure trigger element, clearing `aria-controls` unless `.controls(...)`
    /// was explicitly supplied.
    pub(crate) fn build_trigger(self) -> El {
        self.build_trigger_for(layout::dark())
    }

    pub(crate) fn build_trigger_for(self, dark: bool) -> El {
        let open = self.open;
        let (disc, help, controls) = self.into_headless(dark, true);
        let (mut trigger, _) = disc.build_parts();
        if open {
            match controls {
                Some(key) => trigger = trigger.controls(key),
                None => trigger = trigger.controls(""),
            }
        }
        if let Some(help) = help {
            trigger = trigger.help(help);
        }
        trigger
    }

    pub(crate) fn build_parts_for(self, dark: bool) -> (El, Option<El>) {
        let open = self.open;
        let (disc, help, controls) = self.into_headless(dark, false);
        let (mut trigger, content) = disc.build_parts();
        if open && let Some(key) = controls {
            trigger = trigger.controls(key);
        }
        if let Some(help) = help {
            trigger = trigger.help(help);
        }
        (trigger, content)
    }

    /// Builds a full-width `role("group")` column stacking the trigger and open content region.
    pub(crate) fn build_for(self, dark: bool) -> El {
        let key = self.key.clone().unwrap_or_else(|| "disclosure".into());
        let (trigger, content) = self.build_parts_for(dark);
        let mut root = col().key(key).role("group").w_full().child(trigger);
        if let Some(c) = content {
            root = root.child(c);
        }
        root
    }
}

struct HoverActions {
    key: Option<String>,
    gap: f32,
    reveal: bool,
    items: Vec<El>,
}

/// Composable disclosure header with a leading chevron, intrinsic `min_h`, wrapping or truncating
/// trigger content, and optional sibling trailing controls and hover-revealed actions mounted
/// outside `role("button")` so clicking secondary actions never toggles collapse.
pub(crate) struct DisclosureHeader<S: 'static> {
    open: bool,
    disabled: bool,
    key: Option<String>,
    label: Option<String>,
    help: Option<String>,
    hover: HoverFill,
    focus_ring: FocusRing,
    fit_width: bool,
    grow_trigger: bool,
    align_start: bool,
    min_h: Option<f32>,
    gap: Option<f32>,
    px: Option<f32>,
    py: Option<f32>,
    pr: Option<f32>,
    chevron: Option<El>,
    children: Vec<El>,
    toggle: Option<TxHandler>,
    row_key: Option<String>,
    row_min_h: Option<f32>,
    row_gap: Option<f32>,
    row_pr: Option<f32>,
    row_fill: Option<Color>,
    row_hover: HoverFill,
    instant_hover: bool,
    inline_trailing: Vec<El>,
    trailing: Vec<El>,
    hover_actions: Option<HoverActions>,
    _state: PhantomData<fn(&mut S)>,
}

impl<S: 'static> DisclosureHeader<S> {
    pub(crate) fn new(open: bool) -> Self {
        Self {
            open,
            disabled: false,
            key: None,
            label: None,
            help: None,
            hover: HoverFill::default(),
            focus_ring: FocusRing::default(),
            fit_width: false,
            grow_trigger: false,
            align_start: false,
            min_h: None,
            gap: None,
            px: None,
            py: None,
            pr: None,
            chevron: None,
            children: Vec::new(),
            toggle: None,
            row_key: None,
            row_min_h: None,
            row_gap: None,
            row_pr: None,
            row_fill: None,
            row_hover: HoverFill::None,
            instant_hover: false,
            inline_trailing: Vec::new(),
            trailing: Vec::new(),
            hover_actions: None,
            _state: PhantomData,
        }
    }

    pub(crate) fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub(crate) fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub(crate) fn hover(mut self, hover: HoverFill) -> Self {
        self.hover = hover;
        self
    }

    pub(crate) fn focus_ring(mut self, ring: FocusRing) -> Self {
        self.focus_ring = ring;
        self
    }

    pub(crate) fn fit_width(mut self, fit: bool) -> Self {
        self.fit_width = fit;
        self
    }

    pub(crate) fn grow_trigger(mut self, grow: bool) -> Self {
        self.grow_trigger = grow;
        self
    }

    pub(crate) fn align_start(mut self, start: bool) -> Self {
        self.align_start = start;
        self
    }

    pub(crate) fn min_h(mut self, min_h: f32) -> Self {
        self.min_h = Some(min_h);
        self
    }

    pub(crate) fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    pub(crate) fn px(mut self, px: f32) -> Self {
        self.px = Some(px);
        self
    }

    pub(crate) fn py(mut self, py: f32) -> Self {
        self.py = Some(py);
        self
    }

    pub(crate) fn pr(mut self, pr: f32) -> Self {
        self.pr = Some(pr);
        self
    }

    pub(crate) fn chevron(mut self, chevron: El) -> Self {
        self.chevron = Some(chevron);
        self
    }

    pub(crate) fn maybe_chevron(mut self, chevron: Option<El>) -> Self {
        self.chevron = chevron;
        self
    }

    pub(crate) fn child(mut self, child: El) -> Self {
        self.children.push(child);
        self
    }

    pub(crate) fn maybe_child(mut self, child: Option<El>) -> Self {
        if let Some(child) = child {
            self.children.push(child);
        }
        self
    }

    pub(crate) fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    pub(crate) fn on_toggle(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.toggle = Some(TxHandler::new(move |s: &mut S, _| f(s)));
        self
    }

    pub(crate) fn on_toggle_tx(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle = Some(TxHandler::new(f));
        self
    }

    pub(crate) fn row_key(mut self, key: impl Into<String>) -> Self {
        self.row_key = Some(key.into());
        self
    }

    pub(crate) fn row_min_h(mut self, min_h: f32) -> Self {
        self.row_min_h = Some(min_h);
        self
    }

    pub(crate) fn row_gap(mut self, gap: f32) -> Self {
        self.row_gap = Some(gap);
        self
    }

    pub(crate) fn row_pr(mut self, pr: f32) -> Self {
        self.row_pr = Some(pr);
        self
    }

    pub(crate) fn row_fill(mut self, fill: Color) -> Self {
        self.row_fill = Some(fill);
        self
    }

    pub(crate) fn row_hover(mut self, hover: HoverFill) -> Self {
        self.row_hover = hover;
        self
    }

    pub(crate) fn instant_hover(mut self, instant: bool) -> Self {
        self.instant_hover = instant;
        self
    }

    pub(crate) fn maybe_inline_trailing(mut self, item: Option<El>) -> Self {
        if let Some(item) = item {
            self.inline_trailing.push(item);
        }
        self
    }

    pub(crate) fn trailing(mut self, items: impl IntoIterator<Item = El>) -> Self {
        self.trailing.extend(items);
        self
    }

    pub(crate) fn maybe_trailing(mut self, item: Option<El>) -> Self {
        if let Some(item) = item {
            self.trailing.push(item);
        }
        self
    }

    pub(crate) fn hover_actions(mut self, items: Vec<El>, reveal: bool) -> Self {
        self.hover_actions = Some(HoverActions {
            key: None,
            gap: 0.0,
            reveal,
            items,
        });
        self
    }

    pub(crate) fn hover_actions_keyed(
        mut self,
        key: impl Into<String>,
        items: Vec<El>,
        gap: f32,
        reveal: bool,
    ) -> Self {
        self.hover_actions = Some(HoverActions {
            key: Some(key.into()),
            gap,
            reveal,
            items,
        });
        self
    }

    pub(crate) fn build(self) -> El {
        let t = tokens(layout::dark());
        let has_inline_trailing = !self.inline_trailing.is_empty();
        let has_hover_actions = self
            .hover_actions
            .as_ref()
            .is_some_and(|actions| !actions.items.is_empty());
        let has_outer_row = self.row_key.is_some()
            || self.row_fill.is_some()
            || self.row_hover != HoverFill::None
            || self.row_min_h.is_some()
            || self.row_pr.is_some()
            || has_inline_trailing
            || !self.trailing.is_empty()
            || has_hover_actions;

        let mut trigger = row().min_w(0.0);
        if self.fit_width {
            trigger = trigger.shrink();
            if !has_outer_row {
                trigger = trigger.self_start();
            }
        } else if has_inline_trailing {
            trigger = trigger.shrink();
        } else if has_outer_row || self.grow_trigger {
            trigger = trigger.grow(1.0).shrink();
        } else {
            trigger = trigger.w_full();
        }
        if let Some(min_h) = self.min_h {
            trigger = trigger.min_h(min_h);
        }
        if !self.align_start {
            trigger = trigger.items_center();
        }
        trigger = trigger.gap(self.gap.unwrap_or_else(|| t.space(Space::Xs).px()));
        if let Some(px) = self.px {
            trigger = trigger.px(px);
        }
        if let Some(py) = self.py {
            trigger = trigger.py(py);
        }
        if let Some(pr) = self.pr {
            trigger = trigger.pr(pr);
        }
        if let Some(chevron) = self.chevron {
            trigger = trigger.child(chevron);
        }
        trigger = trigger.children(self.children);

        let mut disc = Disclosure::<S>::new(self.open)
            .disabled(self.disabled)
            .maybe_label(self.label)
            .maybe_help(self.help)
            .hover(self.hover)
            .focus_ring(self.focus_ring)
            .trigger(trigger);
        if let Some(key) = self.key {
            disc = disc.key(key);
        }
        if let Some(toggle) = self.toggle {
            disc = disc.on_toggle_handler(toggle);
        }
        let trigger = disc.build_trigger();

        if !has_outer_row {
            return trigger;
        }

        let row_gap = self.row_gap.unwrap_or_else(|| t.space(Space::Xxs).px());
        let mut bar = row().w_full().min_w(0.0).items_center().gap(row_gap);
        if let Some(key) = self.row_key {
            bar = bar.key(key);
        }
        if let Some(min_h) = self.row_min_h {
            bar = bar.min_h(min_h);
        }
        if let Some(pr) = self.row_pr {
            bar = bar.pr(pr);
        }
        if let Some(fill) = self.row_fill {
            bar = bar.fill(fill);
        }
        if self.row_hover != HoverFill::None || has_hover_actions {
            bar = bar.hover_group();
        }
        if self.instant_hover {
            bar = bar.hover_motion(Anim::INSTANT, Anim::INSTANT);
        }
        bar = self.row_hover.apply(bar, t);
        if has_inline_trailing {
            let leading = row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .items_center()
                .gap(row_gap)
                .child(trigger)
                .children(self.inline_trailing);
            bar = bar.child(leading);
        } else {
            bar = bar.child(trigger);
        }
        bar = bar.children(self.trailing);
        if let Some(actions) = self.hover_actions
            && !actions.items.is_empty()
        {
            let rest_opacity = if actions.reveal { 1.0 } else { 0.0 };
            let mut group = row()
                .items_center()
                .gap(actions.gap)
                .motion(Spring::NONE)
                .group_opacity(rest_opacity, 1.0)
                .children(actions.items);
            if let Some(key) = actions.key {
                group = group.key(key);
            }
            bar = bar.child(group);
        }
        bar
    }
}

#[cfg(test)]
#[path = "disclosure_tests.rs"]
mod tests;
