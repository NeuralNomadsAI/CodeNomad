//! Semantic application geometry. Values resolve from the generated CSS catalogue.
//! Layout assembly remains subject to native/browser screenshot qualification.
mod dialogs;
mod editor;
mod scroll;
#[cfg(test)]
mod tests;
mod viewport;

pub use crate::select::Combobox;
pub use dialogs::{
    combobox, confirmation, confirmation_danger, confirmation_with_danger, dialog, mount_dialog,
    waiting_dialog,
};
pub(crate) use editor::shell_send_colors;
pub use editor::{
    PopupMenuLook, composer_field_with_status, composer_input, editor_menu, field, hinted_field,
    hinted_literal_field, hinted_textarea, input, literal_field, popup_menu_look, prompt_textarea,
    textarea,
};
pub use rune_kit::{ComboboxOption, ComboboxState};
pub(crate) use scroll::{
    formatted_row_key, plain_scroll_area, scroll_bar_style, scroll_bar_style_for,
    transcript_rows_with_mode,
};
pub use scroll::{panel_divider, session_rows, thin_scroll_bar, transcript_rows};
#[cfg(not(target_arch = "wasm32"))]
pub use viewport::headless_popup_runtime;
pub use viewport::{
    SAFE_AREA_CONTENT, action_row, announce_alert, announce_polite, app_spec, caret_rect,
    font_families, initial_window, layout_probe, layout_rect, run, safe_area, web_root,
    window_layout, with_overlays,
};

use crate::{Space, TextRole, tokens};
use rune::El;
use std::rc::Rc;

pub type DrawnRect = rune::Live<[f32; 4]>;

/// Whether controls take their touch size.
pub fn touch_controls() -> bool {
    crate::theme_context::touch_controls()
}

/// Keep the pointer sizes for the whole run: on a computer with a touch screen, each switch
/// between finger and mouse would lay everything out again.
pub fn fix_control_sizes() {
    crate::theme_context::fix_control_sizes();
}

/// The touch layout for this input, unless [`fix_control_sizes`] ruled it out.
pub fn touch_sizes(finger: bool) -> bool {
    crate::theme_context::touch_sizes(finger)
}

pub(crate) fn with_touch_controls<T>(touch: bool, render: impl FnOnce() -> T) -> T {
    crate::theme_context::with_touch_controls(touch, render)
}

pub(crate) fn source_palette() -> bool {
    crate::theme_context::source_palette()
}
/// Use the built-in product default palette where the app hasn't selected a palette.
pub fn with_source_palette<T>(render: impl FnOnce() -> T) -> T {
    crate::theme_context::with_source_palette(render)
}
pub fn dark() -> bool {
    crate::theme_context::dark()
}
pub fn viewport_size() -> (f32, f32) {
    crate::theme_context::window_size()
}
pub(crate) fn appearance_key() -> (bool, Option<crate::palettes::PaletteKey>) {
    let dark = dark();
    (
        dark,
        crate::palettes::effective(dark).map(|p| p.cache_key()),
    )
}
/// Shared tooltip look aligned with Solid overlays (`--surface-overlay`, `--text-primary`,
/// 1px `--border-base`, square corners) regardless of host OS appearance.
pub(crate) fn tooltip_look(dark: bool) -> rune::HelpLook {
    let t = tokens(dark);
    rune::HelpLook::system(dark)
        .on_focus(true)
        .fill(t.color("surface-overlay"))
        .ink(t.color("text-primary"))
        .ring(1.0, t.color("border-base"))
        .radius(0.0)
        .padding(t.space(Space::Sm).px(), t.space(Space::Xs).px())
        .font(t.text(TextRole::Small))
}

pub(crate) fn render_with_dark<S, T>(
    cx: &mut rune::Cx<S>,
    dark: bool,
    build: impl FnOnce(&mut rune::Cx<S>) -> T,
) -> T {
    let palette = crate::palettes::current();
    crate::theme_context::render_with_scope(cx, dark, palette, build)
}
/// Install Rune's subtree theme context, Kit theme, inherited ink, anchored help look and shared
/// keyboard focus mode for every render.
pub fn render<S, T>(cx: &mut rune::Cx<S>, build: impl FnOnce(&mut rune::Cx<S>) -> T) -> T {
    render_with_dark(cx, cx.system_dark(), build)
}
/// Bind one render's adapters to Rune's current system/CLI appearance.
pub fn with_appearance<T>(dark: bool, render: impl FnOnce() -> T) -> T {
    crate::theme_context::with_dark(dark, render)
}
pub fn button<S: 'static>(label: &str, disabled: bool, press: impl Fn(&mut S) + 'static) -> El {
    button_tx(label, disabled, move |s, _| press(s))
}
pub fn button_tx<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::button::Button::secondary(label)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}
/// Secondary button that stays keyboard-focusable (`aria-disabled`) while disabled so an
/// explanatory tooltip or description remains reachable by keyboard.
pub fn explained_button_tx<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::button::Button::secondary(label)
        .disabled(disabled)
        .focusable_when_disabled(true)
        .on_press_tx(press)
        .build()
}
pub fn primary_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    primary_button_tx(label, disabled, move |s, _| press(s))
}
pub fn disclosure_chevron_button<S: 'static>(
    label: &str,
    disabled: bool,
    open: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    crate::button::Button::secondary(label)
        .leading(crate::disclosure::transcript_chevron(open))
        .disabled(disabled)
        .expanded(open)
        .on_press(press)
        .build()
}

pub fn primary_button_tx<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::button::Button::primary(label)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}
pub fn danger_button<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    danger_button_tx(label, disabled, move |s, _| press(s))
}
pub(crate) fn danger_button_tx<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::button::Button::danger(label)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}

pub fn clear_focus(tx: &mut rune::Tx) {
    tx.blur();
}

pub(crate) fn enter_action<S: 'static>(
    action: Rc<impl Fn(&mut S, &mut rune::Tx) + 'static + ?Sized>,
) -> impl Fn(&mut S, &rune::KeyEvent, &mut rune::Tx) -> bool + 'static {
    move |s, key, tx| {
        if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
            return false;
        }
        if !tx.key_repeat() {
            action(s, tx);
        }
        true
    }
}

/// In a right-to-left interface, reads each line of `content`, the text of `el`, in its own
/// direction while `el` stays aligned with the interface: `.env` and `Yes (recommended)` keep
/// their punctuation in place.
pub fn own_direction(mut el: El, content: &str) -> El {
    if crate::catalogue::direction(crate::catalogue::render_locale(|| "en")) != "rtl" {
        return el;
    }
    let mut start = 0;
    for line in content.split('\n') {
        let end = start + line.trim_end_matches('\r').len();
        el = el.isolate(start..end, rune::Direction::Auto);
        start += line.len() + 1;
    }
    el
}

pub trait Layout {
    /// Apply last, after the viewport key, children and scroll observers.
    #[track_caller]
    fn hover_scrollbar(self) -> El;
    #[track_caller]
    fn hover_scrollbars_xy(self) -> El;
    fn locale_direction(self, locale: &str) -> Self;
    fn literal_direction(self) -> Self;
    fn content_direction(self) -> Self;
    /// ```compile_fail
    /// use rune_theme_codenomad::layout::Layout;
    /// rune::col().pad(17.0);
    /// ```
    fn full_width(self) -> Self;
    fn full_height(self) -> Self;
    fn remaining(self) -> Self;
    fn pad(self, space: Space) -> Self;
    fn separate(self, space: Space) -> Self;
    fn reading_surface(self) -> Self;
    fn field_surface(self) -> Self;
    fn secondary_surface(self) -> Self;
    fn text_role(self, role: TextRole) -> Self;
    fn hint(self, label: &str) -> Self;
}

impl Layout for El {
    fn hover_scrollbar(self) -> El {
        rune_kit::ScrollBar::scroll_bar_styled(self, scroll_bar_style())
    }

    fn hover_scrollbars_xy(self) -> El {
        let style = scroll_bar_style();
        rune_kit::ScrollBar::scroll_bars_xy_styled(self, style, style.horizontal())
    }

    fn locale_direction(self, locale: &str) -> Self {
        self.dir(if crate::catalogue::direction(locale) == "rtl" {
            rune::Direction::Rtl
        } else {
            rune::Direction::Ltr
        })
        .lang(locale)
    }
    fn literal_direction(self) -> Self {
        self.dir(rune::Direction::Ltr)
    }
    fn content_direction(self) -> Self {
        self.dir(rune::Direction::Auto).dir_by_paragraph()
    }
    fn full_width(self) -> Self {
        self.w_full()
    }
    fn full_height(self) -> Self {
        self.h_full()
    }
    fn remaining(self) -> Self {
        self.grow(1.0).min_h(0.0)
    }
    fn pad(self, space: Space) -> Self {
        self.padding(tokens(dark()).space(space).px())
    }
    fn separate(self, space: Space) -> Self {
        self.gap(tokens(dark()).space(space).px())
    }
    fn reading_surface(self) -> Self {
        self.fill(tokens(dark()).color("surface-canvas"))
            .color(tokens(dark()).color("text-primary"))
    }
    fn field_surface(self) -> Self {
        self.fill(tokens(dark()).color("surface-field"))
    }
    fn secondary_surface(self) -> Self {
        self.fill(tokens(dark()).color("surface-secondary"))
    }
    fn text_role(self, role: TextRole) -> Self {
        self.font(tokens(dark()).text(role))
    }
    fn hint(self, label: &str) -> Self {
        self.placeholder(label, tokens(dark()).color("text-muted"))
    }
}
