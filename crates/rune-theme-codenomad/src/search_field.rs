//! Shared field sizing and `SearchField` adapter over `rune_kit::TextInput`.
//!
//! General text inputs and text areas build on [`crate::field_kit`] (`surface-field`, shared
//! border and inset focus ring, square corners). Editable source editors stay on
//! [`crate::document_reader::editor::code_kit`] (`surface-inset`, `source_font`).
//!
//! [`SearchField`] unifies every search and filter row across CodeNomad in two chrome variants:
//! - [`SearchField::boxed`] delegates directly to a single native `rune_kit::TextInput` built on
//!   `field_kit` (with native `.leading(...)` and `.trailing(...)` slots) for standalone search
//!   inputs (sidebar, file finder, Git, Panel Extensions, Missions, model/agent pickers, Providers
//!   visibility, Hotkeys, Launcher, Web Preview address bar).
//! - [`SearchField::row`] embeds a native `rune_kit::TextInput::plain()` inside a full-bleed
//!   `surface-field` search header row for floating windows and popovers (Timeline history search,
//!   Command Palette, New Instance Launcher).

use crate::{
    Length, Space, TextRole, field_kit,
    layout::{self, Layout},
    tokens,
    window_control::{CloseKind, close_button},
};
use rune::{El, Icon, Tx, row};

/// Consistent field height and text-density tiers derived from generated tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldSize {
    /// Compact panel-toolbar density (`control-height-sm`, rising to `touch-target-size` on touch).
    Compact,
    /// Standard field density (`control-height`, matching `field_kit`).
    Regular,
    /// Prominent floating-header search row (`min_h` 52px for modal search bars).
    Prominent,
}

impl FieldSize {
    pub fn height(self, dark: bool, touch: bool) -> f32 {
        let t = tokens(dark);
        match self {
            Self::Compact => t
                .length(if touch {
                    Length::TouchTarget
                } else {
                    Length::ControlSmall
                })
                .px(),
            Self::Regular => t
                .length(if touch {
                    Length::TouchTarget
                } else {
                    Length::Control
                })
                .px(),
            Self::Prominent => 52.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchChrome {
    Boxed,
    Row,
}

pub const QUERY_INPUT_MODE: rune::InputMode = rune::InputMode::Search;
pub const QUERY_AUTOFILL: rune::Autofill = rune::Autofill::Off;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchBorder {
    Base,
    Row,
}

impl SearchBorder {
    fn color_token(self) -> &'static str {
        match self {
            Self::Base => "border-base",
            Self::Row => "border-row",
        }
    }
}

/// Shared shell for search and filter inputs with optional leading icon, clear button
/// (`CloseKind::Clear`), match counter / status, prev/next navigation, filter toggles,
/// and trailing actions.
pub struct SearchField {
    chrome: SearchChrome,
    input: rune_kit::TextInput,
    input_key: String,
    row_key: Option<String>,
    size: FieldSize,
    touch: bool,
    dark: bool,
    leading_icon: Option<(&'static Icon, Option<f32>)>,
    leading_el: Option<El>,
    clear: Option<Box<dyn FnOnce() -> El>>,
    clear_help_side: Option<rune::Side>,
    status: Option<El>,
    match_count: Option<(String, String)>,
    navigation: Option<(El, El)>,
    filter_toggles: Vec<El>,
    trailing: Vec<El>,
    bottom_border: Option<SearchBorder>,
    row_pad_y: Option<f32>,
    row_gap: Option<Space>,
    input_help: Option<String>,
}

impl SearchField {
    /// Standalone native `rune_kit::TextInput` search field on `field_kit` with leading icon and
    /// trailing clear button inside one border and focus ring.
    pub fn boxed(input: rune_kit::TextInput, key: impl Into<String>) -> Self {
        Self::new(SearchChrome::Boxed, input, key)
    }

    /// Full-width flush `surface-field` search row wrapping a borderless `TextInput::plain()`.
    pub fn row(input: rune_kit::TextInput, key: impl Into<String>) -> Self {
        Self::new(SearchChrome::Row, input, key)
    }

    fn new(chrome: SearchChrome, input: rune_kit::TextInput, key: impl Into<String>) -> Self {
        Self {
            chrome,
            input,
            input_key: key.into(),
            row_key: None,
            size: FieldSize::Regular,
            touch: layout::touch_controls(),
            dark: layout::dark(),
            leading_icon: Some((&crate::shell::icons::SEARCH, None)),
            leading_el: None,
            clear: None,
            clear_help_side: None,
            status: None,
            match_count: None,
            navigation: None,
            filter_toggles: Vec::new(),
            trailing: Vec::new(),
            bottom_border: None,
            row_pad_y: None,
            row_gap: None,
            input_help: None,
        }
    }

    pub fn field_size(mut self, size: FieldSize) -> Self {
        self.size = size;
        self
    }

    pub fn touch(mut self, touch: bool) -> Self {
        self.touch = touch;
        self
    }

    pub fn row_key(mut self, key: impl Into<String>) -> Self {
        self.row_key = Some(key.into());
        self
    }

    pub fn leading_icon(mut self, glyph: &'static Icon) -> Self {
        self.leading_el = None;
        self.leading_icon = Some((glyph, None));
        self
    }

    pub fn leading_icon_size(mut self, px: f32) -> Self {
        if let Some((glyph, _)) = self.leading_icon {
            self.leading_icon = Some((glyph, Some(px)));
        }
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading_icon = None;
        self.leading_el = Some(el);
        self
    }

    pub fn without_leading_icon(mut self) -> Self {
        self.leading_icon = None;
        self.leading_el = None;
        self
    }

    /// Optional shared clear button (`window_control::close_button(CloseKind::Clear, ...)`).
    pub fn clear_button<S: 'static>(
        self,
        visible: bool,
        label: &str,
        on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        let key = format!("{}-clear", self.input_key);
        self.clear_button_with_key(visible, key, label, on_clear)
    }

    pub fn clear_button_with_key<S: 'static>(
        mut self,
        visible: bool,
        key: impl Into<String>,
        label: &str,
        on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        if visible {
            let key = key.into();
            let label = label.to_owned();
            self.clear = Some(Box::new(move || {
                close_button(CloseKind::Clear, &label, on_clear).key(key)
            }));
        } else {
            self.clear = None;
        }
        self
    }

    pub fn status(mut self, el: El) -> Self {
        self.status = Some(el);
        self.match_count = None;
        self
    }

    pub fn status_opt(mut self, el: Option<El>) -> Self {
        self.status = el;
        self.match_count = None;
        self
    }

    pub fn match_count(mut self, key: impl Into<String>, count: impl Into<String>) -> Self {
        self.status = None;
        self.match_count = Some((key.into(), count.into()));
        self
    }

    pub fn navigation(mut self, prev: El, next: El) -> Self {
        self.navigation = Some((prev, next));
        self
    }

    pub fn filter_toggle(mut self, el: El) -> Self {
        self.filter_toggles.push(el);
        self
    }

    pub fn filter_toggle_opt(mut self, el: Option<El>) -> Self {
        if let Some(el) = el {
            self.filter_toggles.push(el);
        }
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing.push(el);
        self
    }

    pub fn bottom_border(mut self, border: SearchBorder) -> Self {
        self.bottom_border = Some(border);
        self
    }

    pub fn bottom_border_if(mut self, show: bool, border: SearchBorder) -> Self {
        self.bottom_border = show.then_some(border);
        self
    }

    pub fn row_pad_y(mut self, px: f32) -> Self {
        self.row_pad_y = Some(px);
        self
    }

    pub fn row_gap(mut self, gap: Space) -> Self {
        self.row_gap = Some(gap);
        self
    }

    pub fn input_help(mut self, help: impl Into<String>) -> Self {
        self.input_help = Some(help.into());
        self
    }

    pub fn clear_help_side(mut self, side: rune::Side) -> Self {
        self.clear_help_side = Some(side);
        self
    }

    pub fn build(self) -> El {
        match self.chrome {
            SearchChrome::Boxed => self.build_boxed(),
            SearchChrome::Row => self.build_row(),
        }
    }

    fn build_clear(
        dark: bool,
        touch: bool,
        clear: Option<Box<dyn FnOnce() -> El>>,
        help_side: Option<rune::Side>,
    ) -> Option<El> {
        clear.map(|build| {
            let mut button =
                layout::with_touch_controls(touch, || layout::with_appearance(dark, build));
            if let Some(side) = help_side {
                button = button.help_side(side);
            }
            button
        })
    }

    fn build_status(
        dark: bool,
        status: Option<El>,
        match_count: Option<(String, String)>,
    ) -> Option<El> {
        if let Some(el) = status {
            return Some(el);
        }
        match_count.and_then(|(key, count)| {
            if count.is_empty() {
                return None;
            }
            let t = tokens(dark);
            Some(
                rune::text(count)
                    .key(key)
                    .role("status")
                    .font(t.text(TextRole::Small).features("'tnum' 1"))
                    .color(t.color("text-muted"))
                    .shrink(),
            )
        })
    }

    fn build_boxed(self) -> El {
        let t = tokens(self.dark);
        let k = field_kit(self.dark);
        let clear_side = t
            .length(if self.touch {
                Length::TouchTarget
            } else {
                Length::ControlSmall
            })
            .px();
        let mut input = self.input.width(None);
        match self.size {
            FieldSize::Compact => {
                let small = t.text(TextRole::Small);
                let h = self.size.height(self.dark, self.touch);
                let target_h = clear_side.max(h - 2.0).max(small.line_px()) + 2.0;
                input = input.text_style(small).height(target_h);
            }
            FieldSize::Regular => {
                if self.touch {
                    input = input.large().height(clear_side + 2.0);
                }
            }
            FieldSize::Prominent => {
                input = input.height(self.size.height(self.dark, self.touch));
            }
        }
        if let Some(el) = self.leading_el {
            input = input.leading(el);
        } else if let Some((glyph, size)) = self.leading_icon {
            let icon_px = size.unwrap_or_else(|| t.length(Length::Icon).px());
            input = input.leading(
                rune::icon(glyph, icon_px)
                    .key(format!("{}-icon", self.input_key))
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            );
        }
        if let Some(clear) =
            Self::build_clear(self.dark, self.touch, self.clear, self.clear_help_side)
        {
            input = input.trailing(clear);
        }
        let mut field_box = input.build(&k).key(self.input_key.clone()).min_w(0.0);
        if let Some(help) = self.input_help {
            field_box = field_box.help(help);
        }

        let status = Self::build_status(self.dark, self.status, self.match_count);
        let has_outer = status.is_some()
            || self.navigation.is_some()
            || !self.filter_toggles.is_empty()
            || !self.trailing.is_empty();
        if !has_outer && self.row_key.is_none() {
            return field_box;
        }
        let mut outer = row()
            .w_full()
            .min_w(0.0)
            .items_center()
            .gap(t.space(self.row_gap.unwrap_or(Space::Xs)).px())
            .child(field_box.grow(1.0).shrink().min_w(0.0));
        if let Some(key) = self.row_key {
            outer = outer.key(key);
        }
        if let Some(status) = status {
            outer = outer.child(status);
        }
        if let Some((prev, next)) = self.navigation {
            outer = outer.child(prev).child(next);
        }
        for toggle in self.filter_toggles {
            outer = outer.child(toggle);
        }
        for item in self.trailing {
            outer = outer.child(item);
        }
        outer
    }

    fn build_row(self) -> El {
        let t = tokens(self.dark);
        let k = field_kit(self.dark);
        let clear_side = t
            .length(if self.touch {
                Length::TouchTarget
            } else {
                Length::ControlSmall
            })
            .px();
        let mut input = self.input.plain().width(None);
        match self.size {
            FieldSize::Compact => {
                let small = t.text(TextRole::Small);
                input = input
                    .text_style(small)
                    .height(clear_side.max(small.line_px()));
            }
            FieldSize::Regular | FieldSize::Prominent => {
                if self.touch {
                    input = input.large().height(clear_side);
                }
            }
        }
        let mut built_input = input.build(&k).key(self.input_key.clone()).remaining();
        if let Some(help) = self.input_help {
            built_input = built_input.help(help);
        }
        let pad_y = self.row_pad_y.unwrap_or_else(|| match self.size {
            FieldSize::Prominent => 10.0,
            FieldSize::Compact => t.space(Space::Xs).px(),
            FieldSize::Regular => t.space(Space::Sm).px(),
        });
        let gap = t.space(self.row_gap.unwrap_or(Space::Sm)).px();
        let mut r = row()
            .w_full()
            .min_w(0.0)
            .px(t.space(Space::Md).px())
            .py(pad_y)
            .center_y()
            .gap(gap)
            .fill(t.color("surface-field"));
        if let Some(key) = self.row_key {
            r = r.key(key);
        }
        if self.size == FieldSize::Prominent {
            r = r.min_h(self.size.height(self.dark, self.touch));
        }
        if let Some(el) = self.leading_el {
            r = r.child(el);
        } else if let Some((glyph, size)) = self.leading_icon {
            let icon_px = size.unwrap_or_else(|| t.length(Length::Icon).px());
            r = r.child(
                rune::icon(glyph, icon_px)
                    .key(format!("{}-icon", self.input_key))
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            );
        }
        r = r.child(built_input);
        if let Some(clear) =
            Self::build_clear(self.dark, self.touch, self.clear, self.clear_help_side)
        {
            r = r.child(clear);
        }
        if let Some(status) = Self::build_status(self.dark, self.status, self.match_count) {
            r = r.child(status);
        }
        if let Some((prev, next)) = self.navigation {
            r = r.child(prev).child(next);
        }
        for toggle in self.filter_toggles {
            r = r.child(toggle);
        }
        for item in self.trailing {
            r = r.child(item);
        }
        if let Some(border) = self.bottom_border {
            r = r
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color(border.color_token()))
                .border_layout();
        }
        r
    }
}
