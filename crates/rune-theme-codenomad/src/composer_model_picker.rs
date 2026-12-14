//! Floating anchored model, agent, and thinking picker popovers matching Solid selectors.
use crate::layout::Layout;
use crate::{
    Space, TextRole, kit, layout,
    search_field::SearchField,
    select::{
        DISABLED_OPTION_OPACITY, anchor_overlay, empty_row, option_check_slot, option_row_colors,
        overlay_surface, section_heading,
    },
    tokens,
};
use rune::{El, Icon, KeyEvent, TextStyle, Tx, col, el, row, text};
use rune_kit::{Placement, popover, scrim_tx};

const POPOVER_WIDTH: f32 = 340.0;
const POPOVER_MIN_WIDTH: f32 = 260.0;
const POPOVER_MAX_WIDTH: f32 = 400.0;
const POPOVER_VIEWPORT_MARGIN: f32 = 16.0;
const LIST_MAX_HEIGHT: f32 = 320.0;
const ROW_MIN_HEIGHT: f32 = 40.0;

fn clamped_popover_width(desired: f32, viewport_width: Option<f32>) -> f32 {
    match viewport_width {
        Some(vw) if vw.is_finite() && vw > 0.0 => {
            desired.min((vw - POPOVER_VIEWPORT_MARGIN).max(0.0))
        }
        _ => desired,
    }
}

pub const PLUG_ZAP: Icon = crate::icons::lucide_24("picker-plug-zap", crate::icons::svg::PLUG_ZAP);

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
    clear_label: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    search_trailing: Option<El>,
    list: El,
    footer: Option<El>,
    viewport_width: Option<f32>,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);

    let search_row = SearchField::boxed(
        layout::hinted_field(search, placeholder)
            .label(placeholder)
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(on_edit),
        search_key,
    )
    .clear_button(!search.text.is_empty(), clear_label, on_clear)
    .filter_toggle_opt(search_trailing)
    .build();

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
        .shrink()
        .child(popover::fit_scroll(list).key(list_key).hover_scrollbar());

    let width = clamped_popover_width(POPOVER_WIDTH, viewport_width);
    let min_width = POPOVER_MIN_WIDTH.min(width);
    let max_width = clamped_popover_width(POPOVER_MAX_WIDTH, viewport_width).max(width);
    let dismiss = std::rc::Rc::new(on_dismiss);
    let blur_dismiss = dismiss.clone();
    let scrim_dismiss = dismiss;

    let mut surface = overlay_surface(menu_key, label)
        .on_key_preview(on_key_preview)
        .on_focus_within_change(move |s: &mut S, within, tx| {
            if !within {
                blur_dismiss(s, tx);
            }
        })
        .w(width)
        .min_w(min_width)
        .max_w(max_width)
        .preserve_focus_on_press(true)
        .on_press(|_: &mut S| {})
        .child(search_header)
        .child(scroll);
    if let Some(footer_el) = footer {
        surface = surface.child(footer_el);
    }

    layer.push(scrim_tx(scrim_key, move |s: &mut S, tx| {
        scrim_dismiss(s, tx);
    }));
    layer.push(anchor_overlay(
        surface,
        anchor,
        Placement::TopStart,
        crate::tokens::POPOVER_ATTACHED_GAP,
        None,
        true,
    ));
}

/// Square star toggle next to the model search input.
pub fn favorites_toggle_button<S: 'static>(
    label: &str,
    active: bool,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let h = t.length(crate::Length::Control).px();
    crate::favorite_star::toggle(label, active)
        .key("model-favorites-toggle")
        .size(h)
        .icon_size(14.0)
        .surface(crate::icon_button::IconButtonSurface::Bordered {
            fill_role: "surface-control",
            border_width: 1.0,
        })
        .disabled(disabled)
        .on_press_tx(on_press)
        .build_for(dark)
        .aria_disabled(disabled)
}

/// Footer action row at the bottom of the model picker (`Manage Providers`).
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
        .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
        .on_key(crate::primitives::enter_or_space_action(action))
        .child(
            rune::icon(&PLUG_ZAP, 14.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(t.text(TextRole::Body))
                .color(t.color("text-primary"))
                .shrink()
                .min_w(0.0)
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
    section_heading(key, label, false, false)
}

/// Floating popover anchored to `"composer-model-selector"` with search input, favorites-only
/// toggle, scrollable list, `Manage Providers` footer, and Escape / outside-click dismissal.
#[allow(clippy::too_many_arguments)]
pub fn model_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    clear_label: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    search_trailing: Option<El>,
    list: El,
    footer: Option<El>,
    viewport_width: Option<f32>,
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
        clear_label,
        on_edit,
        on_clear,
        on_key_preview,
        on_dismiss,
        search_trailing,
        list,
        footer,
        viewport_width,
        layer,
    );
}

/// Floating popover anchored to `"composer-agent-selector"` with search input and two-line
/// agent rows, matching Solid `AgentSelector`.
#[allow(clippy::too_many_arguments)]
pub fn agent_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    clear_label: &str,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    viewport_width: Option<f32>,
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
        clear_label,
        on_edit,
        on_clear,
        on_key_preview,
        on_dismiss,
        None,
        list,
        None,
        viewport_width,
        layer,
    );
}

/// Floating popover anchored to `"composer-thinking-selector"`, with 40px rows and a
/// right-aligned blue checkmark matching Solid `ThinkingSelector`.
#[allow(clippy::too_many_arguments)]
pub fn thinking_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    viewport_width: Option<f32>,
    layer: &mut Vec<El>,
) {
    let t = tokens(layout::dark());

    let scroll = col()
        .w_full()
        .max_h(LIST_MAX_HEIGHT)
        .min_h(0.0)
        .shrink()
        .padding(t.space(Space::Xs).px())
        .child(
            popover::fit_scroll(list)
                .key("thinking-list")
                .hover_scrollbar(),
        );

    let max_width = clamped_popover_width(320.0, viewport_width);
    let min_width = 200.0_f32.min(max_width);
    let surface = overlay_surface("composer-thinking-menu", label)
        .on_key_preview(on_key_preview)
        .min_w(min_width)
        .max_w(max_width)
        .on_press(|_: &mut S| {})
        .child(scroll);

    layer.push(scrim_tx("composer-thinking-menu-scrim", on_dismiss));
    layer.push(anchor_overlay(
        surface,
        anchor,
        Placement::TopStart,
        crate::tokens::POPOVER_ATTACHED_GAP,
        None,
        true,
    ));
}

/// Inline star button for toggling a model as favorite without closing the picker.
pub fn model_favorite_button<S: 'static>(
    key: String,
    label: &str,
    favorite: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::favorite_star::toggle(label, favorite)
        .key(key)
        .size(24.0)
        .icon_size(14.0)
        .on_press_tx(on_toggle)
        .build()
}

pub(super) fn picker_option(name: &str, badge: Option<&str>, subtitle: Option<&str>) -> El {
    let option = row().role("option");
    let option = match badge {
        Some(badge) => option.label(format!("{name}, {badge}")),
        None => option.label(name),
    };
    match subtitle {
        Some(detail) => option.description(detail),
        None => option,
    }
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

    let badge = badge.filter(|s| !s.trim().is_empty());
    let subtitle = subtitle.filter(|s| !s.trim().is_empty());
    let title = if let Some(badge_text) = badge {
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
                crate::chip::Chip::new(badge_text)
                    .tone(crate::chip::ChipTone::Custom {
                        bg: t.color("surface-secondary"),
                        fg: t.color("text-muted"),
                        border: Some(t.color("border-base")),
                    })
                    .padding(6.0, 1.0)
                    .font(badge_style)
                    .build()
                    .a11y_hidden(),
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
    if let Some(sub) = subtitle {
        copy = copy.child(
            text(sub)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .truncate()
                .a11y_hidden(),
        );
    }

    let check = option_check_slot(dark, selected, true);
    let (bg, hover) = option_row_colors(dark, selected, highlighted, disabled);

    let mut option = picker_option(name, badge, subtitle)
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
        .focus_selected(selected)
        .disabled(disabled)
        .aria_disabled(disabled)
        .focusable(!disabled)
        .no_focus_ring()
        .focus_highlight(t.color("menu-item-hover-bg"))
        .child(copy)
        .child(check);

    if disabled {
        option = option.opacity(DISABLED_OPTION_OPACITY);
    } else {
        option = option
            .cursor(rune::Cursor::Pointer)
            .on_hover_change(on_hover)
            .on_press(on_press);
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
        if let Some(hover) = hover {
            container = container.hover(hover);
        }
        container
    } else {
        let mut option = option.w_full().fill(bg);
        if let Some(hover) = hover {
            option = option.hover(hover);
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
    empty_row("model-picker-empty", message, false)
}

#[test]
fn homonymous_models_expose_their_distinct_ids() {
    let ids = ["provider/base", "provider/fast"];
    let mut rt = rune::Runtime::new(
        ids,
        |ids, cx| {
            layout::render(cx, |_| {
                col()
                    .role("listbox")
                    .children(ids.iter().enumerate().map(|(i, id)| {
                        model_picker_row(
                            format!("choice-{i}"),
                            "Example",
                            Some(id),
                            false,
                            false,
                            false,
                            |_: &mut [&str; 2], _| {},
                            |_, _, _| {},
                        )
                    }))
            })
        },
        (340.0, 200.0),
        rune::Env::default(),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let options = &tree["children"][0]["children"];
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(options[i]["name"], "Example");
        assert_eq!(options[i]["description"], *id);
    }
}
