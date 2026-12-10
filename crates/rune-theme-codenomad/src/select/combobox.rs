//! Shared searchable combobox built on the unified field trigger chrome and `surface-overlay`
//! popover surface.

use super::{FieldTriggerChrome, field_trigger_el, overlay::select_kit};
use crate::{TextRole, tokens};
use rune::{El, Tx};
use rune_kit::{ComboboxOption, ComboboxState, Kit, Placement};

/// CodeNomad searchable combobox wrapping `rune_kit::Combobox` with the shared rotating-chevron
/// field trigger (`surface-control` + 1px inset `border-base`) and `surface-overlay` menu.
pub struct Combobox<S> {
    inner: rune_kit::Combobox<S>,
    key: String,
    label: String,
    placeholder: String,
    current: Option<String>,
    current_label: Option<String>,
    options: Vec<(String, String)>,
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
        options: options
            .iter()
            .map(|o| (o.id.clone(), o.label.clone()))
            .collect(),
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

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self.inner = self.inner.width(width);
        self
    }

    pub fn fill(mut self) -> Self {
        self.fill = true;
        self.inner = self.inner.fill();
        self
    }

    pub fn max_height(mut self, height: f32) -> Self {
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

    pub fn build(self, kit: &Kit, layer: &mut Vec<El>) -> El {
        let dark = kit.dark;
        let t = tokens(dark);
        let sk = select_kit(dark);
        let open = self.open && !self.disabled;
        let resolved_current = self.current_label.or_else(|| {
            self.current.as_deref().and_then(|id| {
                self.options
                    .iter()
                    .find(|(opt_id, _)| opt_id == id)
                    .map(|(_, label)| label.clone())
            })
        });
        let display = resolved_current
            .as_deref()
            .unwrap_or(self.placeholder.as_str());
        let trigger = field_trigger_el(FieldTriggerChrome {
            dark,
            key: format!("{}-value-trigger", self.key),
            label: &self.label,
            display,
            current: resolved_current.as_deref(),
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
