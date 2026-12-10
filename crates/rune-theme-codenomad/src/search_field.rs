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
    status: Option<El>,
    match_count: Option<(String, String)>,
    navigation: Option<(El, El)>,
    filter_toggles: Vec<El>,
    trailing: Vec<El>,
    bottom_border: Option<&'static str>,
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

    pub fn dark(mut self, dark: bool) -> Self {
        self.dark = dark;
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

    pub fn trailing_opt(mut self, el: Option<El>) -> Self {
        if let Some(el) = el {
            self.trailing.push(el);
        }
        self
    }

    pub fn bottom_border(mut self, role: &'static str) -> Self {
        self.bottom_border = Some(role);
        self
    }

    pub fn bottom_border_if(mut self, show: bool, role: &'static str) -> Self {
        self.bottom_border = show.then_some(role);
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

    pub fn build(self) -> El {
        match self.chrome {
            SearchChrome::Boxed => self.build_boxed(),
            SearchChrome::Row => self.build_row(),
        }
    }

    fn build_clear(dark: bool, touch: bool, clear: Option<Box<dyn FnOnce() -> El>>) -> Option<El> {
        clear.map(|build| {
            layout::with_touch_controls(touch, || layout::with_appearance(dark, build))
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
        match_count.map(|(key, count)| {
            let t = tokens(dark);
            rune::text(count)
                .key(key)
                .role("status")
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .shrink()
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
        if let Some(clear) = Self::build_clear(self.dark, self.touch, self.clear) {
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
        if let Some(clear) = Self::build_clear(self.dark, self.touch, self.clear) {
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
        if let Some(border_role) = self.bottom_border {
            r = r
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color(border_role))
                .border_layout();
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, col, edit::TextEdit};

    #[test]
    fn boxed_search_field_uses_surface_field_shared_border_leading_icon_and_clear_button() {
        for dark in [false, true] {
            let mut rt = Runtime::new(
                (TextEdit::new("needle"), dark),
                |(edit, dark), _| {
                    layout::with_appearance(*dark, || {
                        col().w(320.0).child(
                            SearchField::boxed(
                                layout::hinted_field(edit, "Search...")
                                    .label("Search")
                                    .input_mode(rune::InputMode::Search)
                                    .on_edit(|s: &mut (TextEdit, bool)| &mut s.0),
                                "sample-search",
                            )
                            .clear_button(
                                !edit.text.is_empty(),
                                "Clear",
                                |s: &mut (TextEdit, bool), _| {
                                    s.0 = TextEdit::new("");
                                },
                            )
                            .build(),
                        )
                    })
                },
                (360.0, 120.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let field_bg = field_kit(dark).c.bg_base;
            let search_box = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sample-search"))
                .expect("sample-search");
            let search_icon = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sample-search-icon"))
                .expect("sample-search-icon");
            let search_input = elements
                .iter()
                .find(|el| el.path.ends_with("/sample-search/value/input"))
                .expect("sample-search inner input");
            let clear_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sample-search-clear"))
                .expect("sample-search-clear");
            assert_eq!(search_box.fill, field_bg);
            assert!(
                elements
                    .iter()
                    .filter(|el| el.path.contains("/sample-search/"))
                    .all(|el| el.border_color.is_none()),
                "native TextInput search field must not draw nested borders"
            );
            assert!(search_icon.rect[0] >= search_box.rect[0]);
            assert!(search_icon.rect[0] + search_icon.rect[2] <= search_input.rect[0] + 1.0);
            assert!(clear_btn.rect[0] >= search_input.rect[0] + search_input.rect[2] - 1.0);
            assert!(
                clear_btn.rect[0] + clear_btn.rect[2]
                    <= search_box.rect[0] + search_box.rect[2] + 0.5
            );
        }
    }

    #[test]
    fn row_search_field_renders_borderless_input_inside_surface_field_row() {
        for dark in [false, true] {
            let mut rt = Runtime::new(
                (TextEdit::new("query"), dark),
                |(edit, dark), _| {
                    layout::with_appearance(*dark, || {
                        col().w(480.0).child(
                            SearchField::row(
                                layout::hinted_field(edit, "Find...")
                                    .label("Find")
                                    .input_mode(rune::InputMode::Search)
                                    .on_edit(|s: &mut (TextEdit, bool)| &mut s.0),
                                "row-query",
                            )
                            .row_key("sample-search-row")
                            .field_size(FieldSize::Prominent)
                            .clear_button(
                                !edit.text.is_empty(),
                                "Clear",
                                |s: &mut (TextEdit, bool), _| {
                                    s.0 = TextEdit::new("");
                                },
                            )
                            .match_count("sample-count", "1/3")
                            .bottom_border("border-base")
                            .build(),
                        )
                    })
                },
                (520.0, 120.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let row_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sample-search-row"))
                .expect("sample-search-row");
            let input_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("row-query"))
                .expect("row-query");
            let count_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("sample-count"))
                .expect("sample-count");
            assert_eq!(row_el.fill, tokens(dark).color("surface-field"));
            assert_eq!(input_el.fill.a, 0.0);
            assert_eq!(input_el.border_color, None);
            assert_eq!(count_el.role, "status");
            assert!(row_el.rect[3] >= 52.0);
        }
    }

    #[test]
    fn search_field_keeps_stable_height_when_clear_button_toggles() {
        struct MeasureState {
            edit: TextEdit,
            chrome: SearchChrome,
            size: FieldSize,
            touch: bool,
        }
        for touch in [false, true] {
            for size in [FieldSize::Compact, FieldSize::Regular, FieldSize::Prominent] {
                let measure = |chrome: SearchChrome, query: &str| {
                    let mut rt = Runtime::new(
                        MeasureState {
                            edit: TextEdit::new(query),
                            chrome,
                            size,
                            touch,
                        },
                        |state, _| {
                            layout::with_touch_controls(state.touch, || {
                                layout::with_appearance(true, || {
                                    let field = match state.chrome {
                                        SearchChrome::Boxed => SearchField::boxed(
                                            layout::hinted_field(&state.edit, "Search...")
                                                .label("Search")
                                                .on_edit(|s: &mut MeasureState| &mut s.edit),
                                            "target",
                                        ),
                                        SearchChrome::Row => SearchField::row(
                                            layout::hinted_field(&state.edit, "Search...")
                                                .label("Search")
                                                .on_edit(|s: &mut MeasureState| &mut s.edit),
                                            "q",
                                        )
                                        .row_key("target"),
                                    };
                                    col().w(360.0).child(
                                        field
                                            .field_size(state.size)
                                            .touch(state.touch)
                                            .clear_button(
                                                !state.edit.text.is_empty(),
                                                "Clear",
                                                |s: &mut MeasureState, _| {
                                                    s.edit = TextEdit::new("");
                                                },
                                            )
                                            .build(),
                                    )
                                })
                            })
                        },
                        (400.0, 120.0),
                        Env::new(true, 1.0),
                    );
                    rt.frame(0.0);
                    rt.elements()
                        .into_iter()
                        .find(|el| el.key.as_deref() == Some("target"))
                        .expect("target")
                        .rect[3]
                };
                for chrome in [SearchChrome::Boxed, SearchChrome::Row] {
                    let empty_h = measure(chrome, "");
                    let filled_h = measure(chrome, "needle");
                    assert!(
                        (empty_h - filled_h).abs() <= 0.5,
                        "chrome={chrome:?} size={size:?} touch={touch}: empty={empty_h} filled={filled_h}"
                    );
                }
            }
        }
    }
}
