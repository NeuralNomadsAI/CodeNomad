use super::{
    RowActivation, RowDivider, RowFocusRing, RowRole, RowSelection, apply_divider, apply_focus_ring,
};
use crate::{
    layout::{self, enter_action},
    primitives::TxAction,
};
use rune::{Anim, Color, El, Tx, row};
use std::rc::Rc;

type HoverAction<S> = Box<dyn Fn(&mut S, bool, &mut Tx) + 'static>;

/// Shared selectable/clickable list row builder.
pub struct ListRow<S: 'static> {
    key: Option<String>,
    role: RowRole,
    label: Option<String>,
    description: Option<String>,
    help: Option<String>,
    selected: bool,
    tree_level: Option<u32>,
    tree_expanded: Option<bool>,
    tree_position: Option<(usize, usize)>,
    disabled: bool,
    disabled_opacity: Option<f32>,
    focusable: Option<bool>,
    selection: RowSelection,
    focus_ring: RowFocusRing,
    divider: RowDivider,
    activation: RowActivation,
    min_height: Option<f32>,
    padding: Option<[f32; 4]>,
    gap: Option<f32>,
    full_width: bool,
    remaining: bool,
    center_y: bool,
    children: Vec<El>,
    on_press: Option<TxAction<S>>,
    on_hover: Option<HoverAction<S>>,
}

impl<S: 'static> Default for ListRow<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: 'static> ListRow<S> {
    pub fn new() -> Self {
        Self {
            key: None,
            role: RowRole::Button,
            label: None,
            description: None,
            help: None,
            selected: false,
            tree_level: None,
            tree_expanded: None,
            tree_position: None,
            disabled: false,
            disabled_opacity: None,
            focusable: None,
            selection: RowSelection::None,
            focus_ring: RowFocusRing::Default,
            divider: RowDivider::None,
            activation: RowActivation::Enter,
            min_height: None,
            padding: None,
            gap: None,
            full_width: true,
            remaining: false,
            center_y: true,
            children: Vec::new(),
            on_press: None,
            on_hover: None,
        }
    }

    pub fn tree_item(label: impl Into<String>, selected: bool) -> Self {
        Self::new()
            .role(RowRole::TreeItem)
            .label(label)
            .selected(selected)
            .focus_ring(RowFocusRing::Accent)
    }

    pub fn option(label: impl Into<String>, selected: bool) -> Self {
        Self::new()
            .role(RowRole::Option)
            .label(label)
            .selected(selected)
    }

    pub fn button(label: impl Into<String>) -> Self {
        Self::new().role(RowRole::Button).label(label)
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn role(mut self, role: RowRole) -> Self {
        self.role = role;
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn tree_level(mut self, level: u32) -> Self {
        self.tree_level = Some(level.max(1));
        self
    }

    pub fn tree_expanded(mut self, expanded: Option<bool>) -> Self {
        self.tree_expanded = expanded;
        self
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn tree_position(mut self, pos_in_set: usize, set_size: usize) -> Self {
        self.tree_position = Some((pos_in_set, set_size));
        self
    }

    pub fn maybe_tree_position(mut self, position: Option<(usize, usize)>) -> Self {
        self.tree_position = position;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn disabled_opacity(mut self, opacity: f32) -> Self {
        self.disabled_opacity = Some(opacity);
        self
    }

    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = Some(focusable);
        self
    }

    pub fn selection(mut self, selection: RowSelection) -> Self {
        self.selection = selection;
        self
    }

    pub fn focus_ring(mut self, ring: RowFocusRing) -> Self {
        self.focus_ring = ring;
        self
    }

    pub fn divider(mut self, divider: RowDivider) -> Self {
        self.divider = divider;
        self
    }

    pub fn activation(mut self, activation: RowActivation) -> Self {
        self.activation = activation;
        self
    }

    pub fn min_height(mut self, height: f32) -> Self {
        self.min_height = Some(height);
        self
    }

    pub fn padding(mut self, px: f32, py: f32) -> Self {
        self.padding = Some([px, py, px, py]);
        self
    }

    pub fn padding_insets(mut self, left: f32, top: f32, right: f32, bottom: f32) -> Self {
        self.padding = Some([left, top, right, bottom]);
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    pub fn remaining(mut self) -> Self {
        self.full_width = false;
        self.remaining = true;
        self
    }

    pub fn center_y(mut self, center: bool) -> Self {
        self.center_y = center;
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn on_press_tx(mut self, press: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_press = Some(Rc::new(press));
        self
    }

    pub fn on_hover_change(mut self, hover: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.on_hover = Some(Box::new(hover));
        self
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        let (rest_fill, hover_fill, selected_border) = self.selection.resolve(dark, self.selected);
        let mut el = if self.role == RowRole::TreeItem {
            super::tree_item_aria(
                row(),
                self.label.as_deref(),
                self.tree_level.unwrap_or(1),
                self.tree_expanded,
                self.selected,
                self.tree_position,
            )
            .min_w(0.0)
        } else {
            let mut el = self.role.apply(row(), self.selected).min_w(0.0);
            if let Some(label) = self.label {
                el = el.label(label);
            }
            el
        };
        if self.full_width {
            el = el.w_full();
        } else if self.remaining {
            el = el.grow(1.0).shrink();
        }
        if self.center_y {
            el = el.items_center();
        }
        if let Some(key) = self.key {
            el = el.key(key);
        }
        if let Some(desc) = self.description {
            el = el.description(desc);
        }
        if let Some(help) = self.help {
            el = el.help(help);
        }
        if let Some(h) = self.min_height {
            el = el.min_h(h);
        }
        if let Some([left, top, right, bottom]) = self.padding {
            el = el.pl(left).pt(top).pr(right).pb(bottom);
        }
        if let Some(gap) = self.gap {
            el = el.gap(gap);
        }
        if rest_fill != Color::TRANSPARENT {
            el = el.fill(rest_fill);
        }
        if let Some(border_color) = selected_border {
            el = el.border(1.0, border_color);
            if matches!(self.selection, RowSelection::Custom { .. }) {
                el = el.border_layout();
            }
        } else {
            el = apply_divider(el, dark, self.divider);
        }
        let focusable = self.focusable.unwrap_or(!self.disabled);
        el = if self.disabled && focusable {
            el.focusable(true).aria_disabled(true)
        } else {
            el.disabled(self.disabled).focusable(focusable)
        };
        el = apply_focus_ring(el, dark, self.focus_ring);
        el = el.children(self.children);

        if self.disabled {
            if let Some(opacity) = self.disabled_opacity {
                el = el.opacity(opacity);
            }
            return el;
        }
        if self.on_press.is_some() || self.role != RowRole::None {
            el = el.cursor(rune::Cursor::Pointer);
        }
        if let Some(hover) = hover_fill {
            el = el.hover(hover);
        }
        if let Some(on_hover) = self.on_hover {
            el = el.on_hover_change(on_hover);
        }
        if let Some(action) = self.on_press {
            let press = action.clone();
            el = el.on_press(move |s: &mut S, tx: &mut rune::Tx| press(s, tx));
            el = match self.activation {
                RowActivation::Enter => el.on_key(enter_action(action)),
                RowActivation::None => el,
            };
        }
        el
    }
}

/// Shared outer container shell for composite rows (interactive primary region + trailing actions).
///
/// Enables `hover_group()` so child `RowActions` reveal automatically on pointer hover and
/// keyboard focus-within, and applies the unified selection fill, hover overlay, and divider.
pub fn selectable_row_shell(
    dark: bool,
    selected: bool,
    selection: RowSelection,
    divider: RowDivider,
    instant_hover: bool,
) -> El {
    let (rest_fill, hover_fill, selected_border) = selection.resolve(dark, selected);
    let mut shell = row().w_full().min_w(0.0).items_center().hover_group();
    if instant_hover {
        shell = shell.hover_motion(Anim::INSTANT, Anim::INSTANT);
    }
    if rest_fill != Color::TRANSPARENT {
        shell = shell.fill(rest_fill);
    }
    if let Some(hover) = hover_fill {
        shell = shell.hover(hover);
    }
    if let Some(border_color) = selected_border {
        shell = shell.border(1.0, border_color);
        if matches!(selection, RowSelection::Custom { .. }) {
            shell = shell.border_layout();
        }
    } else {
        shell = apply_divider(shell, dark, divider);
    }
    shell
}
