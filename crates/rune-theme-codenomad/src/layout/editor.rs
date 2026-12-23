use super::{Layout, dark, scroll_bar_style};
use crate::{Space, TextRole, tokens};
use rune::{El, edit::TextEdit};

pub fn input(edit: &TextEdit) -> El {
    base_editor(edit).field_surface()
}

fn base_editor(edit: &TextEdit) -> El {
    // Rune's low-level editor retains the application's edit accessor and submit contract.
    rune::text_input(edit, tokens(dark()).text(TextRole::Body))
        .w_full()
        .pad(Space::Sm)
        .dir(rune::Direction::Auto)
}

pub fn field(edit: &TextEdit) -> rune_kit::TextInput {
    rune_kit::TextInput::new(edit).width(None)
}

pub fn literal_field(edit: &TextEdit) -> rune_kit::TextInput {
    field(edit).dir(rune::Direction::Ltr)
}

pub fn hinted_field(edit: &TextEdit, hint: &str) -> rune_kit::TextInput {
    field(edit).placeholder(hint)
}

pub fn hinted_literal_field(edit: &TextEdit, hint: &str) -> rune_kit::TextInput {
    literal_field(edit).placeholder(hint)
}

pub fn textarea(edit: &TextEdit) -> rune_kit::TextArea {
    rune_kit::TextArea::new(edit)
        .width(None)
        .auto_grow(1, 1)
        .scroll_bar_styled(scroll_bar_style())
}

pub fn hinted_textarea(edit: &TextEdit, hint: &str) -> rune_kit::TextArea {
    textarea(edit).placeholder(hint).auto_grow(1, 6)
}

/// A whole prompt under edit: three lines at rest, ten before it scrolls.
pub fn prompt_textarea(edit: &TextEdit) -> rune_kit::TextArea {
    textarea(edit).auto_grow(3, 10)
}

pub fn composer_input(edit: &TextEdit, placeholder: &str) -> El {
    base_editor(edit).hint(placeholder)
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupMenuLook(rune::PopupMenuStyle);

impl PopupMenuLook {
    pub(crate) fn into_style(self) -> rune::PopupMenuStyle {
        self.0
    }

    pub fn matches(&self, menu: &rune::PopupMenu) -> bool {
        menu.menu_style() == Some(&self.0)
    }
}

pub fn popup_menu_look() -> PopupMenuLook {
    let t = tokens(dark());
    PopupMenuLook(
        rune::PopupMenuStyle::new()
            .background(t.color("surface-overlay"))
            .text(t.color("text-primary"))
            .muted(t.color("text-muted"))
            .separator(t.color("border-base"))
            .highlight(t.color("menu-item-hover-bg"))
            .font_family(t.string("font-family-sans"))
            .font_size(t.metric("actionMenuItem", "fontSize").px())
            .line_height(t.metric("actionMenuItem", "lineHeight").px())
            .padding(t.metric("actionMenu", "paddingTop").px())
            .corner_radius(t.metric("actionMenu", "borderRadius").px())
            .item_corner_radius(t.metric("actionMenuItem", "borderRadius").px()),
    )
}

pub fn editor_menu<S: 'static>(
    tx: &mut rune::Tx,
    point: (f32, f32),
    selected: bool,
    look: PopupMenuLook,
    pick: impl FnOnce(&mut S, Option<&str>, &mut rune::Tx) + 'static,
) {
    use rune::{Label, PopupItem, PopupMenu, labels::label};
    let mut menu = PopupMenu::new()
        .style(look.into_style())
        .item(PopupItem::new("cut", label(Label::Cut)).enabled(selected))
        .item(PopupItem::new("copy", label(Label::Copy)).enabled(selected))
        .item(PopupItem::new("paste", label(Label::Paste)));
    if !cfg!(target_os = "macos") {
        menu = menu.item(PopupItem::new("select-all", label(Label::SelectAll)));
    }
    tx.popup_menu(menu, point, pick);
}

pub(crate) fn shell_send_colors(t: &crate::Tokens) -> (rune::Color, rune::Color) {
    (t.color("status-success"), t.color("text-on-success"))
}

fn caret_pin(key: &'static str, top: f32, height: f32) -> El {
    let top = if top.is_finite() { top.max(0.0) } else { 0.0 };
    let height = if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    };
    rune::el().key(key).absolute(0.0, top).w(0.0).h(height)
}

#[allow(clippy::too_many_arguments)]
pub fn composer_field_with_status(
    editor: El,
    bounds: crate::interruption::SessionLayout,
    focused: bool,
    on_scroll: impl Fn(f32, f32) + 'static,
    inner_caret_pin: Option<(f32, f32)>,
    stack_caret_pin: Option<(f32, f32)>,
    shell_mode: bool,
    shell_status: Option<&str>,
) -> El {
    let t = tokens(dark());
    let minimum = if bounds.composer_min.is_finite() {
        bounds.composer_min.max(0.0)
    } else {
        0.0
    };
    let maximum = if bounds.composer_max.is_finite() {
        bounds.composer_max.max(minimum)
    } else {
        minimum
    };
    let mut field = rune::auto_grow(editor.min_h(minimum), 1, usize::MAX)
        .min_h(minimum)
        .max_h(maximum)
        .on_scroll_offset(move |at| on_scroll(at.offset[1], at.max[1]));
    if let Some((top, height)) = inner_caret_pin {
        field = field.child(caret_pin("composer-caret-pin", top, height));
    }
    let mut box_el = rune::col()
        .w_full()
        .child(field.hover_scrollbar())
        .fill(t.color("surface-field"));
    if let Some((top, height)) = stack_caret_pin {
        box_el = box_el.child(caret_pin("stack-caret-pin", top, height));
    }
    if !bounds.scroll_stack
        && let Some(status) = shell_status
    {
        let sm = t.space(Space::Sm).px();
        let xs = t.space(Space::Xs).px();
        box_el = box_el.child(
            rune::row()
                .key("composer-shell-status")
                .role("note")
                .pin(Some(sm), None, Some(sm), Some(xs))
                .child(
                    rune::text(status)
                        .font(t.text(TextRole::Small))
                        .color(t.color("status-success")),
                ),
        );
    }
    let fm = crate::kit::field_metrics(dark());
    if shell_mode && focused {
        box_el.outline(2.0, -2.0, t.color("status-success-ring"))
    } else if shell_mode {
        box_el.outline(1.0, -1.0, t.color("status-success-ring"))
    } else if focused {
        box_el.outline(fm.focus_width, fm.focus_offset, t.color("focus-ring-color"))
    } else {
        box_el
    }
}
