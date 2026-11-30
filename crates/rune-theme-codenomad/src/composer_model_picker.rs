//! Floating anchored model picker popover matching Solid `ModelSelector`.
use crate::{Space, TextRole, field_kit, kit, layout, tokens};
use rune::{El, KeyEvent, Tx, col, el, row, text};
use rune_kit::{Placement, popover, scrim_tx};

const POPOVER_WIDTH: f32 = 340.0;
const POPOVER_MIN_WIDTH: f32 = 260.0;
const POPOVER_MAX_WIDTH: f32 = 400.0;
const LIST_MAX_HEIGHT: f32 = 320.0;
const ROW_MIN_HEIGHT: f32 = 28.0;
const CHECK_SLOT_WIDTH: f32 = 16.0;

#[allow(clippy::too_many_arguments)]
fn searchable_picker_popover<S: 'static>(
    menu_key: &'static str,
    scrim_key: &'static str,
    search_key: &'static str,
    list_key: &'static str,
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);

    let search_input = layout::hinted_field(search, placeholder)
        .label(placeholder)
        .input_mode(rune::InputMode::Search)
        .on_edit(on_edit)
        .build(&field_kit(dark))
        .key(search_key);

    let search_header = el()
        .w_full()
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(search_input);

    let scroll = col()
        .w_full()
        .max_h(LIST_MAX_HEIGHT)
        .min_h(0.0)
        .child(popover::fit_scroll(list).key(list_key));

    let surface = col()
        .key(menu_key)
        .role("listbox")
        .label(label)
        .on_key_preview(on_key_preview)
        .w(POPOVER_WIDTH)
        .min_w(POPOVER_MIN_WIDTH)
        .max_w(POPOVER_MAX_WIDTH)
        .radius(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .on_press(|_: &mut S| {})
        .child(search_header)
        .child(scroll);

    layer.push(scrim_tx(scrim_key, on_dismiss));
    let elevated = k.elevate(surface, &k.elevation.md);
    layer.push(popover::anchored(
        &k,
        elevated,
        anchor,
        Placement::TopStart,
        4.0,
    ));
}

/// Floating popover anchored to `"composer-model-selector"` with search input, scrollable list,
/// Escape and outside-click dismissal via `scrim_tx`.
#[allow(clippy::too_many_arguments)]
pub fn model_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    layer: &mut Vec<El>,
) {
    searchable_picker_popover(
        "composer-model-menu",
        "composer-model-menu-scrim",
        "model-search",
        "model-list",
        anchor,
        label,
        search,
        placeholder,
        on_edit,
        on_key_preview,
        on_dismiss,
        list,
        layer,
    );
}

/// Floating popover anchored to `"composer-agent-selector"` with search input and two-line
/// agent rows (`BA46`), matching Solid `AgentSelector`.
#[allow(clippy::too_many_arguments)]
pub fn agent_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    layer: &mut Vec<El>,
) {
    searchable_picker_popover(
        "composer-agent-menu",
        "composer-agent-menu-scrim",
        "agent-search",
        "agent-list",
        anchor,
        label,
        search,
        placeholder,
        on_edit,
        on_key_preview,
        on_dismiss,
        list,
        layer,
    );
}

/// Left-aligned selectable row inside the floating model picker.
#[allow(clippy::too_many_arguments)]
pub fn model_picker_row<S: 'static>(
    key: String,
    name: &str,
    subtitle: Option<&str>,
    selected: bool,
    highlighted: bool,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);

    let check = el()
        .w(CHECK_SLOT_WIDTH)
        .h(CHECK_SLOT_WIDTH)
        .center()
        .a11y_hidden()
        .children(
            selected.then(|| rune::icon(k.glyph.check, 12.0).color(t.color("accent-primary"))),
        );

    let mut copy = col().grow(1.0).shrink().min_w(0.0).items_start().child(
        text(name)
            .font(t.text(TextRole::Small))
            .color(t.color("text-primary"))
            .truncate()
            .a11y_hidden(),
    );
    if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
        copy = copy.child(
            text(sub)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .truncate()
                .a11y_hidden(),
        );
    }

    let bg = if highlighted {
        t.color("menu-item-hover-bg")
    } else if selected {
        t.color("menu-item-selected-bg")
    } else {
        rune::Color::TRANSPARENT
    };

    let mut row_el = row()
        .key(key)
        .w_full()
        .min_h(ROW_MIN_HEIGHT)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .items_center()
        .gap(t.space(Space::Xs).px())
        .role("option")
        .label(name)
        .focus_selected(selected)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .fill(bg)
        .no_focus_ring()
        .focus_highlight(t.color("menu-item-hover-bg"))
        .child(check)
        .child(copy);

    if disabled {
        row_el = row_el.opacity(0.45);
    } else {
        row_el = row_el
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("menu-item-hover-bg"))
            .on_hover_change(on_hover)
            .on_press_tx(on_press);
    }
    row_el
}

/// Empty-state row shown when the search filter matches no models.
pub fn model_picker_empty(message: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key("model-picker-empty")
        .w_full()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .child(
            text(message)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted")),
        )
}
