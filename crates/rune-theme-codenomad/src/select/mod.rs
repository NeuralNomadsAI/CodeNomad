//! Shared CodeNomad Select, Combobox, and Picker primitive family.
//!
//! All dropdown selects, searchable comboboxes, and anchored pickers share:
//! - Field trigger chrome (`surface-control` fill, 1px inset `border-base` ring, shared rotating
//!   `disclosure::selector_chevron`, unified hover/focus/disabled states) or compact inline bar
//!   trigger chrome (for the composer context strip).
//! - Anchored `surface-overlay` listbox surface with `border-base`, elevation, bounded scroll
//!   viewport, Escape / outside-click dismissal, and focus return.
//! - Option rows with unified `menu-item-selected-bg` / `menu-item-hover-bg`, disabled opacity,
//!   leading/trailing slots, and keyboard navigation (`Up`/`Down`/`Home`/`End`/`Enter`/`Space`,
//!   plus optional closed arrow stepping and `Alt+Down` open).

mod combobox;
mod keyboard;
mod overlay;
#[cfg(test)]
mod tests;
mod trigger;

pub use combobox::{Combobox, combobox};
pub(crate) use overlay::{
    DISABLED_OPTION_OPACITY, anchor_overlay, empty_row, option_check_slot, option_row_colors,
    overlay_surface, section_heading,
};
pub(crate) use trigger::{
    FieldTriggerChrome, InlineTrigger, field_trigger_el, inline_icon_trigger,
    inline_trigger_with_keys,
};

use crate::{
    TextRole, kit,
    layout::{self, Layout},
    tokens,
};
use keyboard::{
    ChooseRowFn, CloseModalFn, CloseNavFn, StepKeyFn, ToggleKeyFn, TogglePressFn,
    make_choose_handlers, make_close_handlers, make_toggle_handlers,
};
use rune::{El, TextStyle, Tx, col, row, text};
use rune_kit::Placement;

/// One selectable option in [`Select`], with optional custom element key, leading slot, and
/// disabled flag.
pub struct SelectOption {
    pub id: String,
    pub label: String,
    pub key: Option<String>,
    pub leading: Option<El>,
    pub disabled: bool,
}

impl SelectOption {
    pub fn new(id: impl AsRef<str>, label: impl AsRef<str>) -> Self {
        Self {
            id: id.as_ref().to_owned(),
            label: label.as_ref().to_owned(),
            key: None,
            leading: None,
            disabled: false,
        }
    }

    pub fn key(mut self, key: impl AsRef<str>) -> Self {
        self.key = Some(key.as_ref().to_owned());
        self
    }

    pub fn leading(mut self, leading: El) -> Self {
        self.leading = Some(leading);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Shared CodeNomad dropdown select (`role="combobox"` trigger + anchored `surface-overlay`
/// `role="listbox"` overlay).
pub struct Select {
    key: String,
    trigger_key: Option<String>,
    popover_key: Option<String>,
    list_key: Option<String>,
    label: Option<String>,
    placeholder: String,
    help: Option<String>,
    description: Option<String>,
    disabled_reason: Option<String>,
    options: Vec<SelectOption>,
    current: Option<String>,
    current_label: Option<String>,
    match_by_id: bool,
    selected_index: Option<usize>,
    leading: Option<El>,
    width: f32,
    height: f32,
    row_height: f32,
    menu_width: Option<f32>,
    menu_max_width: Option<f32>,
    menu_max_height: f32,
    trigger_font: Option<TextStyle>,
    option_font: Option<TextStyle>,
    value_role: &'static str,
    centered: bool,
    fill: bool,
    grow: Option<f32>,
    placement: Placement,
    open: bool,
    disabled: bool,
    step_closed: bool,
    open_on_arrows: bool,
    anchor_bounds: Option<String>,
    show_check: bool,
    toggle_press: Option<TogglePressFn>,
    toggle_key: Option<ToggleKeyFn>,
    close_modal: Option<CloseModalFn>,
    close_nav: Option<CloseNavFn>,
    choose_row: Option<ChooseRowFn>,
    step_key: Option<StepKeyFn>,
}

impl Select {
    /// Creates a select whose options match and report by display label.
    pub fn new<S: AsRef<str>>(key: impl AsRef<str>, options: &[S]) -> Self {
        let items = options
            .iter()
            .map(|o| {
                let s = o.as_ref().to_owned();
                SelectOption::new(&s, &s)
            })
            .collect();
        Self::base(key.as_ref().to_owned(), items, false)
    }

    /// Creates a select whose options carry stable IDs (with optional custom keys and leading icons).
    pub fn options(key: impl AsRef<str>, options: impl IntoIterator<Item = SelectOption>) -> Self {
        Self::base(key.as_ref().to_owned(), options.into_iter().collect(), true)
    }

    fn base(key: String, options: Vec<SelectOption>, match_by_id: bool) -> Self {
        Self {
            key,
            trigger_key: None,
            popover_key: None,
            list_key: None,
            label: None,
            placeholder: String::new(),
            help: None,
            description: None,
            disabled_reason: None,
            options,
            current: None,
            current_label: None,
            match_by_id,
            selected_index: None,
            leading: None,
            width: 196.0,
            height: 28.0,
            row_height: 30.0,
            menu_width: None,
            menu_max_width: None,
            menu_max_height: 320.0,
            trigger_font: None,
            option_font: None,
            value_role: "text-primary",
            centered: false,
            fill: false,
            grow: None,
            placement: Placement::BottomStart,
            open: false,
            disabled: false,
            step_closed: false,
            open_on_arrows: true,
            anchor_bounds: None,
            show_check: true,
            toggle_press: None,
            toggle_key: None,
            close_modal: None,
            close_nav: None,
            choose_row: None,
            step_key: None,
        }
    }

    pub fn label(mut self, label: impl AsRef<str>) -> Self {
        self.label = Some(label.as_ref().to_owned());
        self
    }

    pub fn trigger_key(mut self, key: impl AsRef<str>) -> Self {
        self.trigger_key = Some(key.as_ref().to_owned());
        self
    }

    pub fn popover_key(mut self, key: impl AsRef<str>) -> Self {
        self.popover_key = Some(key.as_ref().to_owned());
        self
    }

    pub fn list_key(mut self, key: impl AsRef<str>) -> Self {
        self.list_key = Some(key.as_ref().to_owned());
        self
    }

    pub fn hint(mut self, placeholder: impl AsRef<str>) -> Self {
        self.placeholder = placeholder.as_ref().to_owned();
        self
    }

    pub fn placeholder(self, placeholder: impl AsRef<str>) -> Self {
        self.hint(placeholder)
    }

    pub fn help(mut self, help: impl AsRef<str>) -> Self {
        self.help = Some(help.as_ref().to_owned());
        self
    }

    pub fn description(mut self, description: impl AsRef<str>) -> Self {
        self.description = Some(description.as_ref().to_owned());
        self
    }

    /// Marks the select disabled while keeping it focusable so hover and assistive technology can
    /// read `reason` without allowing interaction or mutation.
    pub fn disabled_reason(mut self, reason: impl AsRef<str>) -> Self {
        self.disabled = true;
        self.disabled_reason = Some(reason.as_ref().to_owned());
        self
    }

    pub fn leading(mut self, leading: El) -> Self {
        self.leading = Some(leading);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height;
        self
    }

    pub fn menu_width(mut self, width: f32) -> Self {
        self.menu_width = Some(width);
        self
    }

    pub fn menu_max_width(mut self, width: f32) -> Self {
        self.menu_max_width = Some(width);
        self
    }

    pub fn menu_max_height(mut self, height: f32) -> Self {
        self.menu_max_height = height;
        self
    }

    pub fn trigger_font(mut self, font: TextStyle) -> Self {
        self.trigger_font = Some(font);
        self
    }

    pub fn option_font(mut self, font: TextStyle) -> Self {
        self.option_font = Some(font);
        self
    }

    pub fn value_role(mut self, role: &'static str) -> Self {
        self.value_role = role;
        self
    }

    pub fn centered(mut self, centered: bool) -> Self {
        self.centered = centered;
        self
    }

    pub fn align_start(mut self) -> Self {
        self.centered = false;
        self
    }

    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    pub fn grow(mut self, weight: f32) -> Self {
        self.grow = Some(weight);
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn current(mut self, current: Option<&str>) -> Self {
        self.current = current.map(str::to_owned);
        self
    }

    pub fn current_label(mut self, label: Option<impl AsRef<str>>) -> Self {
        self.current_label = label.map(|s| s.as_ref().to_owned());
        self
    }

    pub fn selected_index(mut self, index: Option<usize>) -> Self {
        self.selected_index = index;
        if let Some(opt) = index.and_then(|idx| self.options.get(idx)) {
            self.current = Some(if self.match_by_id {
                opt.id.clone()
            } else {
                opt.label.clone()
            });
        }
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn step_closed(mut self, step_closed: bool) -> Self {
        self.step_closed = step_closed;
        self
    }

    pub fn open_on_arrows(mut self, open_on_arrows: bool) -> Self {
        self.open_on_arrows = open_on_arrows;
        self
    }

    pub fn anchor_bounds(mut self, bounds: Option<&str>) -> Self {
        self.anchor_bounds = bounds.map(str::to_owned);
        self
    }

    pub fn show_check(mut self, show: bool) -> Self {
        self.show_check = show;
        self
    }

    pub fn disabled_options(mut self, flags: &[bool]) -> Self {
        for (entry, &flag) in self.options.iter_mut().zip(flags.iter()) {
            entry.disabled = flag;
        }
        self
    }

    pub fn on_toggle<S: 'static>(self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_toggle_tx(move |s, _| f(s))
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        let (press, key) = make_toggle_handlers(f);
        self.toggle_press = Some(press);
        self.toggle_key = Some(key);
        self
    }

    pub fn on_close<S: 'static>(self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_close_tx(move |s, _| f(s))
    }

    pub fn on_close_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        let (modal, nav) = make_close_handlers(f);
        self.close_modal = Some(modal);
        self.close_nav = Some(nav);
        self
    }

    pub fn on_choose<S: 'static>(self, f: impl Fn(&mut S, &str, &mut Tx) + 'static) -> Self {
        self.on_choose_index(move |s, _, value, tx| f(s, value, tx))
    }

    pub fn on_choose_index<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &str, &mut Tx) + 'static,
    ) -> Self {
        let (row_fn, step_fn) = make_choose_handlers(f);
        self.choose_row = Some(row_fn);
        self.step_key = Some(step_fn);
        self
    }

    fn option_key(&self, index: usize) -> String {
        self.options[index]
            .key
            .clone()
            .unwrap_or_else(|| format!("option{index}"))
    }

    fn is_selected(&self, index: usize) -> bool {
        if let Some(sel) = self.selected_index {
            return sel == index;
        }
        let Some(cur) = self.current.as_deref() else {
            return false;
        };
        let opt = &self.options[index];
        if self.match_by_id {
            opt.id == cur
        } else {
            opt.label == cur
        }
    }

    fn resolved_current_label(&self) -> Option<String> {
        if let Some(explicit) = &self.current_label {
            return Some(explicit.clone());
        }
        if let Some(sel) = self.selected_index
            && let Some(opt) = self.options.get(sel)
        {
            return Some(opt.label.clone());
        }
        let cur = self.current.as_deref()?;
        if self.match_by_id {
            self.options
                .iter()
                .find(|opt| opt.id == cur)
                .map(|opt| opt.label.clone())
        } else {
            Some(cur.to_owned())
        }
    }

    fn build_overlay_inner(
        &mut self,
        trigger_key: &str,
        popover_key: &str,
        list_key: &str,
        name: &str,
        enabled_keys: Vec<String>,
        layers: &mut Vec<El>,
    ) {
        let dark = layout::dark();
        let t = tokens(dark);
        let k = kit(dark);
        let opt_font = self
            .option_font
            .clone()
            .unwrap_or_else(|| t.text(TextRole::Body));
        let count = self.options.len();
        let mut list = col()
            .key(list_key.to_owned())
            .full_width()
            .min_w(0.0)
            .padding(4.0)
            .items_stretch();
        let mut options = std::mem::take(&mut self.options);
        for (i, opt) in options.iter_mut().enumerate() {
            let selected = self.selected_index.map_or_else(
                || {
                    self.current.as_deref().is_some_and(|cur| {
                        if self.match_by_id {
                            opt.id == cur
                        } else {
                            opt.label == cur
                        }
                    })
                },
                |sel| sel == i,
            );
            let opt_key = opt.key.clone().unwrap_or_else(|| format!("option{i}"));
            let (fill, hover) = option_row_colors(dark, selected, false, opt.disabled);
            let mut item = row()
                .full_width()
                .min_w(0.0)
                .h(self.row_height)
                .pl(10.0)
                .pr(8.0)
                .gap(8.0)
                .center_y()
                .fill(fill);
            if let Some(leading) = opt.leading.take() {
                item = item.child(leading);
            }
            item = item.child(
                text(opt.label.clone())
                    .font(opt_font.clone())
                    .color(t.color(if opt.disabled {
                        "text-muted"
                    } else {
                        "text-primary"
                    }))
                    .grow(1.0)
                    .shrink()
                    .truncate()
                    .a11y_hidden(),
            );
            if self.show_check {
                item = item.child(option_check_slot(dark, selected, false));
            }
            if opt.disabled {
                item = item.opacity(DISABLED_OPTION_OPACITY);
            } else {
                if let Some(hover) = hover {
                    item = item.hover(hover);
                }
                item = item.focus_ring(1.0, 0.0, k.c.border_focus);
                if let Some(choose) = &self.choose_row {
                    let chosen = if self.match_by_id {
                        opt.id.clone()
                    } else {
                        opt.label.clone()
                    };
                    item = choose(i, chosen, trigger_key.to_owned())(item);
                }
            }
            // Same row wiring as Kit Select, with app-owned option keys for
            // focus restoration and independently rendered icon triggers.
            let option = rune_kit::headless::ListboxItem::new(&opt.id, &opt.label)
                .disabled(opt.disabled)
                .visual(item)
                .build_virtual_option(i, count, selected)
                .key(opt_key)
                .focusable(!opt.disabled);
            list = list.child(option);
        }

        let mut popover = overlay_surface(popover_key, name)
            .focus_group()
            .focus_return(trigger_key.to_owned())
            .min_h(0.0)
            .shrink()
            .max_h(self.menu_max_height)
            .child(overlay::scroll_viewport(&self.key, list));
        popover = if let Some(fixed_w) = self.menu_width {
            popover.w(fixed_w)
        } else if let Some(max_w) = self.menu_max_width {
            popover.min_w(0.0).max_w(max_w)
        } else {
            let min_menu_w = self.width.max(160.0);
            popover.min_w(min_menu_w).max_w(min_menu_w.max(384.0))
        };
        if let Some(close_modal) = self.close_modal.take() {
            popover = close_modal(popover);
        }
        if let Some(close_nav) = self.close_nav.take() {
            popover = close_nav(popover, trigger_key.to_owned(), enabled_keys);
        }
        layers.push(anchor_overlay(
            popover,
            trigger_key,
            self.placement,
            t.popover_gap(),
            self.anchor_bounds.as_deref(),
            false,
        ));
    }

    /// Pushes only the anchored listbox overlay into `layers` (for custom icon triggers such as
    /// the web preview viewport selector).
    pub fn build_overlay(mut self, layers: &mut Vec<El>) {
        if self.disabled || !self.open {
            return;
        }
        let trigger_key = self
            .trigger_key
            .clone()
            .unwrap_or_else(|| format!("{}-trigger", self.key));
        let popover_key = self
            .popover_key
            .clone()
            .unwrap_or_else(|| format!("{}-content", self.key));
        let list_key = self.list_key.clone().unwrap_or_else(|| "rows".to_owned());
        let name = self
            .label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());
        let enabled_keys: Vec<String> = (0..self.options.len())
            .filter(|&i| !self.options[i].disabled)
            .map(|i| self.option_key(i))
            .collect();
        self.build_overlay_inner(
            &trigger_key,
            &popover_key,
            &list_key,
            &name,
            enabled_keys,
            layers,
        );
    }

    /// Builds the unified trigger element and, while open and enabled, pushes the anchored
    /// listbox overlay into `layers`.
    pub fn build(mut self, layers: &mut Vec<El>) -> El {
        let dark = layout::dark();
        let t = tokens(dark);
        let trigger_key = self
            .trigger_key
            .clone()
            .unwrap_or_else(|| format!("{}-trigger", self.key));
        let popover_key = self
            .popover_key
            .clone()
            .unwrap_or_else(|| format!("{}-content", self.key));
        let list_key = self.list_key.clone().unwrap_or_else(|| "rows".to_owned());
        let name = self
            .label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());
        let open = self.open && !self.disabled;
        let current_label = self.resolved_current_label();
        let display = current_label
            .as_deref()
            .unwrap_or(self.placeholder.as_str());
        let font = self
            .trigger_font
            .clone()
            .unwrap_or_else(|| t.text(TextRole::Body));

        let enabled_keys: Vec<String> = (0..self.options.len())
            .filter(|&i| !self.options[i].disabled)
            .map(|i| self.option_key(i))
            .collect();
        let selected_key = (0..self.options.len())
            .find(|&i| !self.options[i].disabled && self.is_selected(i))
            .map(|i| self.option_key(i))
            .or_else(|| enabled_keys.first().cloned());
        let last_key = enabled_keys.last().cloned();

        let mut trigger = field_trigger_el(FieldTriggerChrome {
            dark,
            key: trigger_key.clone(),
            label: &name,
            display,
            current: current_label.as_deref(),
            controls: Some(popover_key.clone()),
            leading: self.leading.take(),
            width: self.width,
            height: self.height,
            fill: self.fill,
            grow: self.grow,
            centered: self.centered,
            font,
            value_role: self.value_role,
            open,
            disabled: self.disabled,
            disabled_reason: self.disabled_reason.as_deref(),
            help: self.help.as_deref(),
            description: self.description.as_deref(),
        });

        if !self.disabled {
            if let Some(press) = self.toggle_press.take() {
                trigger = press(trigger, open, selected_key.clone());
            }
            if let Some(key_fn) = self.toggle_key.take() {
                trigger = key_fn(
                    trigger,
                    open,
                    self.step_closed || !self.open_on_arrows,
                    selected_key,
                    last_key,
                );
            }
            if self.step_closed
                && !open
                && let Some(step) = self.step_key.take()
            {
                let step_opts = self
                    .options
                    .iter()
                    .map(|o| {
                        (
                            if self.match_by_id {
                                o.id.clone()
                            } else {
                                o.label.clone()
                            },
                            o.disabled,
                        )
                    })
                    .collect();
                trigger = step(
                    trigger,
                    step_opts,
                    self.selected_index,
                    self.current.clone(),
                );
            }
        }

        if open {
            self.build_overlay_inner(
                &trigger_key,
                &popover_key,
                &list_key,
                &name,
                enabled_keys,
                layers,
            );
        }

        trigger
    }
}
