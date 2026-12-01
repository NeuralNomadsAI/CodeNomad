//! Floating anchored model, agent, and thinking picker popovers matching Solid selectors.
use crate::{Space, TextRole, field_kit, kit, layout, tokens};
use rune::{Color, El, Icon, KeyEvent, TextStyle, Tx, col, el, row, text};
use rune_kit::{Placement, popover, scrim_tx};

const POPOVER_WIDTH: f32 = 340.0;
const POPOVER_MIN_WIDTH: f32 = 260.0;
const POPOVER_MAX_WIDTH: f32 = 400.0;
const LIST_MAX_HEIGHT: f32 = 320.0;
const ROW_MIN_HEIGHT: f32 = 40.0;
const CHECK_SLOT_WIDTH: f32 = 16.0;

pub const STAR_OUTLINE: Icon = Icon {
    name: "picker-star-outline",
    view: 24.0,
    body: r#"<polygon fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#,
};

pub const STAR_FILLED: Icon = Icon {
    name: "picker-star-filled",
    view: 24.0,
    body: r#"<polygon fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/>"#,
};

pub const PLUG_ZAP: Icon = Icon {
    name: "picker-plug-zap",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6.3 20.3a2.4 2.4 0 0 0 3.4 0L12 18l-6-6-2.3 2.3a2.4 2.4 0 0 0 0 3.4Z"/><path d="m2 22 3-3"/><path d="M7.5 13.5 10 11"/><path d="M10.5 16.5 13 14"/><path d="m18 3-4 4h6l-4 4"/></g>"#,
};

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
    search_trailing: Option<El>,
    list: El,
    footer: Option<El>,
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
        .key(search_key)
        .grow(1.0)
        .shrink()
        .min_w(0.0);

    let mut search_row = row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(search_input);
    if let Some(trailing) = search_trailing {
        search_row = search_row.child(trailing);
    }

    let search_header = el()
        .w_full()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(search_row);

    let scroll = col()
        .w_full()
        .max_h(LIST_MAX_HEIGHT)
        .min_h(0.0)
        .child(popover::fit_scroll(list).key(list_key));

    let mut surface = col()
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
        .preserve_focus_on_press(true)
        .on_press(|_: &mut S| {})
        .child(search_header)
        .child(scroll);
    if let Some(footer_el) = footer {
        surface = surface.child(footer_el);
    }

    layer.push(scrim_tx(scrim_key, on_dismiss));
    let elevated = k.elevate(surface, &k.elevation.md);
    layer.push(
        popover::anchored(
            &k,
            elevated,
            anchor,
            Placement::TopStart,
            crate::tokens::POPOVER_ATTACHED_GAP,
        )
        .transition(rune::Transition::none()),
    );
}

/// Square star toggle next to the model search input (`BA21`).
pub fn favorites_toggle_button<S: 'static>(
    label: &str,
    active: bool,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let h = t.length(crate::Length::Control).px();
    let glyph = if active { &STAR_FILLED } else { &STAR_OUTLINE };
    let ink = if active {
        t.color("accent-primary")
    } else {
        t.color("text-muted")
    };
    let mut btn = el()
        .key("model-favorites-toggle")
        .role("button")
        .label(label)
        .help(label)
        .checked(active)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .size(h, h)
        .center()
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .focus_ring(1.0, -1.0, k.c.border_focus)
        .child(rune::icon(glyph, 14.0).color(ink).a11y_hidden());
    if disabled {
        btn = btn.opacity(0.5);
    } else {
        let action = std::rc::Rc::new(on_press);
        let click = action.clone();
        btn = btn
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("surface-hover"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(layout::enter_action(action));
    }
    btn
}

/// Footer action row at the bottom of the model picker (`Manage Providers`, `BA21`).
pub fn manage_providers_footer<S: 'static>(
    label: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let action = std::rc::Rc::new(on_press);
    let click = action.clone();
    let button = row()
        .key("model-manage-providers")
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .min_h(ROW_MIN_HEIGHT)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .items_center()
        .justify_center()
        .gap(t.space(Space::Sm).px())
        .cursor(rune::Cursor::Pointer)
        .hover(t.color("menu-item-hover-bg"))
        .focus_ring(1.0, -1.0, k.c.border_focus)
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            rune::icon(&PLUG_ZAP, 14.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(t.text(TextRole::Body))
                .color(t.color("text-primary"))
                .truncate()
                .a11y_hidden(),
        );
    el().key("model-picker-footer")
        .w_full()
        .fill(t.color("surface-overlay"))
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(button)
}

/// Provider group header matching Solid `.selector-section` / `.selector-section-title`.
pub fn provider_section_heading(key: String, label: &str) -> El {
    let t = tokens(layout::dark());
    let style = TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-medium").px(),
    )
    .lh((t.number("font-size-xs").px() * t.number("line-height-normal").px()).ceil());
    row()
        .key(key)
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(label)
                .font(style)
                .color(t.color("text-muted"))
                .truncate(),
        )
}

/// Floating popover anchored to `"composer-model-selector"` with search input, favorites-only
/// toggle, scrollable list, `Manage Providers` footer, and Escape / outside-click dismissal.
#[allow(clippy::too_many_arguments)]
pub fn model_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    search_trailing: Option<El>,
    list: El,
    footer: Option<El>,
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
        search_trailing,
        list,
        footer,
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
        None,
        list,
        None,
        layer,
    );
}

/// Floating popover anchored to `"composer-thinking-selector"` (`BA73`), with 40px rows and a
/// right-aligned blue checkmark matching Solid `ThinkingSelector`.
#[allow(clippy::too_many_arguments)]
pub fn thinking_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);

    let scroll = col()
        .w_full()
        .max_h(LIST_MAX_HEIGHT)
        .min_h(0.0)
        .padding(t.space(Space::Xs).px())
        .child(popover::fit_scroll(list).key("thinking-list"));

    let surface = col()
        .key("composer-thinking-menu")
        .role("listbox")
        .label(label)
        .on_key_preview(on_key_preview)
        .min_w(200.0)
        .max_w(320.0)
        .radius(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .on_press(|_: &mut S| {})
        .child(scroll);

    layer.push(scrim_tx("composer-thinking-menu-scrim", on_dismiss));
    let elevated = k.elevate(surface, &k.elevation.md);
    layer.push(
        popover::anchored(
            &k,
            elevated,
            anchor,
            Placement::TopStart,
            crate::tokens::POPOVER_ATTACHED_GAP,
        )
        .transition(rune::Transition::none()),
    );
}

/// Inline star button for toggling a model as favorite without closing the picker.
pub fn model_favorite_button<S: 'static>(
    key: String,
    label: &str,
    favorite: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let glyph = if favorite {
        &STAR_FILLED
    } else {
        &STAR_OUTLINE
    };
    let ink = if favorite {
        t.color("accent-primary")
    } else {
        t.color("text-muted")
    };
    let action = std::rc::Rc::new(on_toggle);
    let click = action.clone();
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .checked(favorite)
        .focusable(true)
        .size(24.0, 24.0)
        .center()
        .cursor(rune::Cursor::Pointer)
        .hover(t.color("surface-hover"))
        .focus_ring(1.0, -1.0, k.c.border_focus)
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action))
        .child(rune::icon(glyph, 14.0).color(ink).a11y_hidden())
}

/// Left-aligned selectable row inside model, agent, and thinking pickers (`min-h: 40px`,
/// right-aligned blue checkmark, optional inline badge and trailing star toggle).
#[allow(clippy::too_many_arguments)]
fn model_picker_row_inner<S: 'static>(
    key: String,
    name: &str,
    badge: Option<&str>,
    subtitle: Option<&str>,
    selected: bool,
    highlighted: bool,
    disabled: bool,
    trailing: Option<El>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);

    let title = if let Some(badge_text) = badge.filter(|s| !s.trim().is_empty()) {
        let badge_style = TextStyle::new(
            t.number("font-size-xs").px(),
            t.number("font-weight-medium").px(),
        )
        .lh((t.number("font-size-xs").px() * t.number("line-height-normal").px()).ceil());
        row()
            .w_full()
            .min_w(0.0)
            .items_center()
            .gap(t.space(Space::Sm).px())
            .child(
                text(name)
                    .font(t.text(TextRole::Body))
                    .color(t.color("text-primary"))
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .a11y_hidden(),
            )
            .child(
                el().px(6.0)
                    .py(1.0)
                    .radius(t.number("pill-radius").px())
                    .fill(t.color("surface-secondary"))
                    .border(1.0, t.color("border-base"))
                    .a11y_hidden()
                    .child(
                        text(badge_text)
                            .font(badge_style)
                            .color(t.color("text-muted")),
                    ),
            )
    } else {
        text(name)
            .font(t.text(TextRole::Body))
            .color(t.color("text-primary"))
            .truncate()
            .a11y_hidden()
    };

    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_start()
        .gap(2.0)
        .child(title);
    if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
        copy = copy.child(
            text(sub)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .truncate()
                .a11y_hidden(),
        );
    }

    let check = el()
        .w(CHECK_SLOT_WIDTH)
        .h(CHECK_SLOT_WIDTH)
        .center()
        .a11y_hidden()
        .children(
            selected.then(|| rune::icon(k.glyph.check, 14.0).color(t.color("accent-primary"))),
        );

    let bg = if selected {
        t.color("menu-item-selected-bg")
    } else if highlighted {
        t.color("menu-item-hover-bg")
    } else {
        Color::TRANSPARENT
    };

    let option_label = if let Some(badge_text) = badge.filter(|s| !s.trim().is_empty()) {
        format!("{name}, {badge_text}")
    } else {
        name.to_owned()
    };

    let mut option = row()
        .key(key)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(ROW_MIN_HEIGHT)
        .pl(t.space(Space::Md).px())
        .pr(if trailing.is_some() {
            t.space(Space::Xs).px()
        } else {
            t.space(Space::Md).px()
        })
        .py(t.space(Space::Sm).px())
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("option")
        .label(option_label)
        .focus_selected(selected)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .no_focus_ring()
        .focus_highlight(t.color("menu-item-hover-bg"))
        .child(copy)
        .child(check);

    if disabled {
        option = option.opacity(0.45);
    } else {
        option = option
            .cursor(rune::Cursor::Pointer)
            .on_hover_change(on_hover)
            .on_press_tx(on_press);
    }

    if let Some(trailing_el) = trailing {
        let mut container = row()
            .w_full()
            .min_w(0.0)
            .items_center()
            .pr(t.space(Space::Sm).px())
            .fill(bg)
            .child(option)
            .child(trailing_el);
        if !disabled {
            container = container.hover(if selected {
                t.color("menu-item-selected-bg")
            } else {
                t.color("menu-item-hover-bg")
            });
        }
        container
    } else {
        let mut option = option.w_full().fill(bg);
        if !disabled {
            option = option.hover(if selected {
                t.color("menu-item-selected-bg")
            } else {
                t.color("menu-item-hover-bg")
            });
        }
        option
    }
}

/// Left-aligned selectable row inside model, agent, and thinking pickers (`min-h: 40px`,
/// right-aligned blue checkmark, optional trailing star toggle).
#[allow(clippy::too_many_arguments)]
pub fn model_picker_row_with_trailing<S: 'static>(
    key: String,
    name: &str,
    subtitle: Option<&str>,
    selected: bool,
    highlighted: bool,
    disabled: bool,
    trailing: Option<El>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    model_picker_row_inner(
        key,
        name,
        None,
        subtitle,
        selected,
        highlighted,
        disabled,
        trailing,
        on_press,
        on_hover,
    )
}

/// Left-aligned selectable row inside the floating picker with an optional neutral pill badge.
#[allow(clippy::too_many_arguments)]
pub fn model_picker_row_with_badge<S: 'static>(
    key: String,
    name: &str,
    badge: Option<&str>,
    subtitle: Option<&str>,
    selected: bool,
    highlighted: bool,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    model_picker_row_inner(
        key,
        name,
        badge,
        subtitle,
        selected,
        highlighted,
        disabled,
        None,
        on_press,
        on_hover,
    )
}

/// Left-aligned selectable row inside the floating picker (without trailing action).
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
    model_picker_row_with_trailing(
        key,
        name,
        subtitle,
        selected,
        highlighted,
        disabled,
        None,
        on_press,
        on_hover,
    )
}

/// Empty-state row shown when the search filter matches no models.
pub fn model_picker_empty(message: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key("model-picker-empty")
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .child(
            text(message)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted")),
        )
}
