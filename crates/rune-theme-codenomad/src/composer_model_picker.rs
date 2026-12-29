//! Floating anchored model, agent, and thinking picker popovers matching Solid selectors.
use crate::{
    Space, TextRole, kit, layout,
    popup_list::{
        DISABLED_OPTION_OPACITY, empty_row, fit_scroll_viewport, mount_scrim_picker,
        option_check_slot, option_row_colors, overlay_listbox, picker_badge, picker_option_a11y,
        section_heading,
    },
    search_field::SearchField,
    tokens,
};
use rune::{El, Icon, KeyEvent, Tx, col, el, row, text};
use rune_kit::Placement;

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

/// Keys and preferred side of one model list. Each place showing one has its own keys, so two
/// mounted lists never answer to the same key.
pub struct ModelPickerFrame {
    pub menu: &'static str,
    scrim: &'static str,
    pub search: &'static str,
    pub list: &'static str,
    placement: Placement,
}

impl ModelPickerFrame {
    pub const COMPOSER: Self = Self {
        menu: "composer-model-menu",
        scrim: "composer-model-menu-scrim",
        search: "model-search",
        list: "model-list",
        placement: Placement::TopStart,
    };
    pub const MISSION_FORM: Self = Self {
        menu: "mission-form-model-menu",
        scrim: "mission-form-model-menu-scrim",
        search: "mission-form-model-search",
        list: "mission-form-model-list",
        placement: Placement::BottomStart,
    };
    pub const MISSION_DEFAULTS: Self = Self {
        menu: "mission-default-model-menu",
        scrim: "mission-default-model-menu-scrim",
        search: "mission-default-model-search",
        list: "mission-default-model-list",
        placement: Placement::BottomStart,
    };
    pub const AGENT_COMPOSER: Self = Self {
        menu: "composer-agent-menu",
        scrim: "composer-agent-menu-scrim",
        search: "agent-search",
        list: "agent-list",
        placement: Placement::TopStart,
    };
    pub const AGENT_MISSION_DEFAULTS: Self = Self {
        menu: "mission-default-agent-menu",
        scrim: "mission-default-agent-menu-scrim",
        search: "mission-default-agent-search",
        list: "mission-default-agent-list",
        placement: Placement::BottomStart,
    };
    pub const AGENT_MISSION_FORM: Self = Self {
        menu: "mission-form-agent-menu",
        scrim: "mission-form-agent-menu-scrim",
        search: "mission-form-agent-search",
        list: "mission-form-agent-list",
        placement: Placement::BottomStart,
    };
}

/// Keys and preferred side of one thinking-level list.
pub struct ThinkingPickerFrame {
    pub menu: &'static str,
    scrim: &'static str,
    pub list: &'static str,
    placement: Placement,
}

impl ThinkingPickerFrame {
    pub const COMPOSER: Self = Self {
        menu: "composer-thinking-menu",
        scrim: "composer-thinking-menu-scrim",
        list: "thinking-list",
        placement: Placement::TopStart,
    };
    pub const MISSION_DEFAULTS: Self = Self {
        menu: "mission-default-thinking-menu",
        scrim: "mission-default-thinking-menu-scrim",
        list: "mission-default-thinking-list",
        placement: Placement::BottomStart,
    };
    pub const MISSION_FORM: Self = Self {
        menu: "mission-form-thinking-menu",
        scrim: "mission-form-thinking-menu-scrim",
        list: "mission-form-thinking-list",
        placement: Placement::BottomStart,
    };
}

#[allow(clippy::too_many_arguments)]
fn searchable_picker_popover<S: 'static>(
    menu_key: &'static str,
    scrim_key: &'static str,
    search_key: &'static str,
    list_key: &'static str,
    placement: Placement,
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    clear_label: &str,
    active_descendant: Option<String>,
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
            .input_mode(crate::search_field::QUERY_INPUT_MODE)
            .autofill(crate::search_field::QUERY_AUTOFILL)
            .active_descendant(active_descendant)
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

    let scroll = fit_scroll_viewport(list_key, list, LIST_MAX_HEIGHT, None);

    let width = clamped_popover_width(POPOVER_WIDTH, viewport_width);
    let min_width = POPOVER_MIN_WIDTH.min(width);
    let max_width = clamped_popover_width(POPOVER_MAX_WIDTH, viewport_width).max(width);
    let dismiss = std::rc::Rc::new(on_dismiss);
    let blur_dismiss = dismiss.clone();
    let scrim_dismiss = dismiss;

    let mut surface = overlay_listbox(menu_key, label)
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

    mount_scrim_picker(
        surface,
        scrim_key,
        anchor,
        placement,
        crate::tokens::POPOVER_ATTACHED_GAP,
        true,
        move |s: &mut S, tx| scrim_dismiss(s, tx),
        layer,
    );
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
    let text_label = label.to_owned();
    let body_font = t.text(TextRole::Body);
    let hover = t.color("menu-item-hover-bg");
    let skin = rune_kit::ButtonSkin::for_variant(&k, rune_kit::ButtonVariant::Ghost)
        .hover(hover)
        .pressed(hover)
        .ink(t.color("text-primary"))
        .icon(t.color("text-muted"));
    let button = crate::button::Button::ghost(label)
        .skin(skin)
        .icon(&PLUG_ZAP)
        .icon_size(14.0)
        .label_with(move |_, ink| {
            text(text_label)
                .font(body_font)
                .color(ink)
                .shrink()
                .min_w(0.0)
                .truncate()
        })
        .key("model-manage-providers")
        .on_press_tx(on_press)
        .build_for(dark)
        .w_full()
        .h(ROW_MIN_HEIGHT)
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .focus_ring(1.0, -1.0, k.c.border_focus);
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

/// Floating model list anchored to its field, with search input, favorites-only toggle,
/// scrollable list, `Manage Providers` footer, and Escape / outside-click dismissal.
#[allow(clippy::too_many_arguments)]
pub fn model_picker_popover<S: 'static>(
    frame: &ModelPickerFrame,
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    clear_label: &str,
    active_descendant: Option<String>,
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
        frame.menu,
        frame.scrim,
        frame.search,
        frame.list,
        frame.placement,
        anchor,
        label,
        search,
        placeholder,
        clear_label,
        active_descendant,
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

/// Floating popover anchored to `anchor` with search input and two-line agent rows.
#[allow(clippy::too_many_arguments)]
pub fn agent_picker_popover_in<S: 'static>(
    frame: &ModelPickerFrame,
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    clear_label: &str,
    active_descendant: Option<String>,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    viewport_width: Option<f32>,
    layer: &mut Vec<El>,
) {
    searchable_picker_popover(
        frame.menu,
        frame.scrim,
        frame.search,
        frame.list,
        frame.placement,
        anchor,
        label,
        search,
        placeholder,
        clear_label,
        active_descendant,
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

/// Floating popover anchored to `"composer-agent-selector"` with search input and two-line
/// agent rows, matching Solid `AgentSelector`.
#[allow(clippy::too_many_arguments)]
pub fn agent_picker_popover<S: 'static>(
    anchor: &str,
    label: &str,
    search: &rune::TextEdit,
    placeholder: &str,
    clear_label: &str,
    active_descendant: Option<String>,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    viewport_width: Option<f32>,
    layer: &mut Vec<El>,
) {
    agent_picker_popover_in(
        &ModelPickerFrame::AGENT_COMPOSER,
        anchor,
        label,
        search,
        placeholder,
        clear_label,
        active_descendant,
        on_edit,
        on_clear,
        on_key_preview,
        on_dismiss,
        list,
        viewport_width,
        layer,
    );
}

/// Floating thinking-level popover anchored to `anchor`, with 40px rows and a right-aligned checkmark.
#[allow(clippy::too_many_arguments)]
pub fn thinking_picker_popover_in<S: 'static>(
    frame: &ThinkingPickerFrame,
    anchor: &str,
    label: &str,
    active_descendant: Option<String>,
    on_key_preview: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    list: El,
    viewport_width: Option<f32>,
    layer: &mut Vec<El>,
) {
    let t = tokens(layout::dark());

    let scroll = fit_scroll_viewport(
        frame.list,
        list,
        LIST_MAX_HEIGHT,
        Some(t.space(Space::Xs).px()),
    );

    let max_width = clamped_popover_width(320.0, viewport_width);
    let min_width = 200.0_f32.min(max_width);
    let dismiss = std::rc::Rc::new(on_dismiss);
    let blur_dismiss = dismiss.clone();
    let scrim_dismiss = dismiss;
    let anchor_key = anchor.to_owned();
    let mut surface = overlay_listbox(frame.menu, label)
        .focusable(true)
        .tab_index(-1)
        .no_focus_ring()
        .on_key_preview(on_key_preview)
        .on_focus_within_change(move |s: &mut S, within, tx| {
            if !within && tx.focused() != Some(anchor_key.as_str()) {
                blur_dismiss(s, tx);
            } else {
                tx.live_only();
            }
        })
        .min_w(min_width)
        .max_w(max_width)
        .preserve_focus_on_press(true)
        .on_press(|_: &mut S| {})
        .child(scroll);
    if let Some(active) = active_descendant {
        surface = surface.active_descendant(active);
    }

    mount_scrim_picker(
        surface,
        frame.scrim,
        anchor,
        frame.placement,
        crate::tokens::POPOVER_ATTACHED_GAP,
        true,
        move |s: &mut S, tx| scrim_dismiss(s, tx),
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
    thinking_picker_popover_in(
        &ThinkingPickerFrame::COMPOSER,
        anchor,
        label,
        None,
        on_key_preview,
        on_dismiss,
        list,
        viewport_width,
        layer,
    );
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
            .child(picker_badge(badge_text, dark))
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

    let mut option = picker_option_a11y(
        row()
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
            .focusable(!disabled)
            .preserve_focus_on_press(true)
            .no_focus_ring()
            .focus_highlight(t.color("menu-item-hover-bg"))
            .child(copy)
            .child(check),
        name,
        badge,
        subtitle,
        selected,
        disabled,
        None,
    );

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
