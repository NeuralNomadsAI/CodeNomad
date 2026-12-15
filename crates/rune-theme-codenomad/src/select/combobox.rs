//! Shared searchable combobox built on `rune_kit::Combobox`, `rune_kit::headless`, and the
//! unified field trigger chrome (`surface-control` + rotating `disclosure::selector_chevron`)
//! with `surface-overlay` popover styling.
//!
//! Verified `rune-kit` (`51bc5b5`) gap bridged by this wrapper:
//! - `rune_kit::Combobox` (`rune-kit-core/src/overlays/combobox.rs:403-428`) builds its default
//!   trigger through `rune_kit::Select::trigger` (static chevron icon swap, Kit field metrics),
//!   and wraps its overlay in `rune_kit::Popover` (`combobox.rs:462-472`), so this wrapper
//!   supplies [`field_trigger_el`] and `surface-overlay` fill through [`select_kit`].

use super::{FieldTriggerChrome, field_trigger_el, overlay::select_kit};
use crate::{TextRole, layout, tokens};
use rune::{El, Tx};
use rune_kit::{
    ComboboxOption, ComboboxState, Kit, Placement, headless::resolve_combobox_trigger_label,
};

/// CodeNomad searchable combobox wrapping `rune_kit::Combobox` with the shared rotating-chevron
/// field trigger (`surface-control` + 1px inset `border-base`) and `surface-overlay` menu.
pub struct Combobox<S> {
    inner: rune_kit::Combobox<S>,
    key: String,
    label: String,
    placeholder: String,
    current: Option<String>,
    current_label: Option<String>,
    options: Vec<ComboboxOption>,
    open: bool,
    disabled: bool,
    width: f32,
    fill: bool,
}

/// Builds a searchable combobox with localized accessible label and search prompt.
pub fn combobox<S: 'static>(
    key: &str,
    label: &str,
    search_label: &str,
    state: &ComboboxState,
    options: &[ComboboxOption],
    access: impl for<'a> Fn(&'a mut S) -> &'a mut ComboboxState + 'static,
) -> Combobox<S> {
    let inner = rune_kit::Combobox::new(key, state, options, access)
        .label(label)
        .search_label(search_label)
        .search_placeholder(search_label);
    Combobox {
        inner,
        key: key.to_owned(),
        label: label.to_owned(),
        placeholder: String::new(),
        current: None,
        current_label: None,
        options: options.to_vec(),
        open: state.is_open(),
        disabled: false,
        width: 280.0,
        fill: false,
    }
}

impl<S: 'static> Combobox<S> {
    pub fn label(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        self.label = text.clone();
        self.inner = self.inner.label(text);
        self
    }

    pub fn current(mut self, id: Option<&str>) -> Self {
        self.current = id.map(str::to_owned);
        self.inner = self.inner.current(id);
        self
    }

    pub fn current_label(mut self, label: Option<&str>) -> Self {
        self.current_label = label.map(str::to_owned);
        self.inner = self.inner.current_label(label);
        self
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        self.placeholder = text.clone();
        self.inner = self.inner.placeholder(text);
        self
    }

    pub fn search_placeholder(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.search_placeholder(text);
        self
    }

    pub fn search_label(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.search_label(text);
        self
    }

    pub fn empty_message(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.empty_message(text);
        self
    }

    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = width;
        self.inner = self.inner.width(width);
        self
    }

    pub fn fill(mut self) -> Self {
        self.fill = true;
        self.inner = self.inner.fill();
        self
    }

    pub(crate) fn menu_width(mut self, width: f32) -> Self {
        self.inner = self.inner.menu_width(width);
        self
    }

    pub fn match_trigger_width(mut self) -> Self {
        self.inner = self.inner.match_trigger_width();
        self
    }

    pub(crate) fn menu_min_width(mut self, width: f32) -> Self {
        self.inner = self.inner.menu_min_width(width);
        self
    }

    pub(crate) fn max_height(mut self, height: f32) -> Self {
        self.inner = self.inner.max_height(height);
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.inner = self.inner.placement(placement);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.inner = self.inner.disabled(disabled);
        self
    }

    pub fn external_filter(mut self, enabled: bool) -> Self {
        self.inner = self.inner.external_filter(enabled);
        self
    }

    pub fn filter(mut self, predicate: impl Fn(&ComboboxOption, &str) -> bool + 'static) -> Self {
        self.inner = self.inner.filter(predicate);
        self
    }

    pub fn filter_with(
        mut self,
        rank: impl Fn(&[ComboboxOption], &str) -> Vec<usize> + 'static,
    ) -> Self {
        self.inner = self.inner.filter_with(rank);
        self
    }

    pub fn footer(mut self, footer: El) -> Self {
        self.inner = self.inner.footer(footer);
        self
    }

    pub fn on_search_change(mut self, f: impl Fn(&mut S, &str, &mut Tx) + 'static) -> Self {
        self.inner = self.inner.on_search_change(f);
        self
    }

    pub fn on_choose(mut self, choose: impl Fn(&mut S, &str, &mut Tx) + 'static) -> Self {
        self.inner = self.inner.on_choose(choose);
        self
    }

    /// Builds the combobox using the active theme mode from [`layout::dark`].
    pub fn build_in(self, layer: &mut Vec<El>) -> El {
        self.build_for(layout::dark(), layer)
    }

    pub fn build(self, kit: &Kit, layer: &mut Vec<El>) -> El {
        self.build_for(kit.dark, layer)
    }

    fn build_for(self, dark: bool, layer: &mut Vec<El>) -> El {
        let t = tokens(dark);
        let sk = select_kit(dark);
        let open = self.open && !self.disabled;
        let resolved_current = resolve_combobox_trigger_label(
            &self.options,
            self.current.as_deref(),
            self.current_label.as_deref(),
        );
        let display = resolved_current.unwrap_or(self.placeholder.as_str());
        let trigger = field_trigger_el(FieldTriggerChrome {
            dark,
            key: format!("{}-value-trigger", self.key),
            label: &self.label,
            display,
            current: resolved_current,
            controls: Some(format!("{}-content", self.key)),
            leading: None,
            width: self.width,
            height: 28.0,
            fill: self.fill,
            grow: None,
            centered: false,
            font: t.text(TextRole::Body),
            value_role: "text-primary",
            open,
            disabled: self.disabled,
            disabled_reason: None,
            help: None,
            description: None,
        });
        self.inner
            .surface_fill(t.color("surface-overlay"))
            .trigger(trigger)
            .build(&sk, layer)
    }
}
