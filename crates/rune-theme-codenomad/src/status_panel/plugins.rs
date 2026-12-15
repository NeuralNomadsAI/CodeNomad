use super::{MORE_HORIZONTAL, PLUS, SCOPE_COL_WIDTH, overlays};
use crate::{
    Space, TextRole, action_menu,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx, col, el, icon, row, text};
use std::rc::Rc;

/// Bordered action in the compact Plugins toolbar.
pub fn compact_icon_action<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(glyph, label)
        .profile(IconButtonProfile::CompactBordered)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}

pub(super) fn compact_ghost_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(glyph, label)
        .profile(IconButtonProfile::Compact)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}

pub(super) fn compact_ghost_danger_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::danger(glyph, label)
        .profile(IconButtonProfile::Compact)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}

/// Plugins section header row (`[RefreshCw] [+]   GLOBAL   PROJECT`), matching `plugin-controls.css`.
pub fn plugins_header_row(
    actions: El,
    global_label: &str,
    project_label: &str,
    project_unavailable_tip: Option<&str>,
) -> El {
    let t = tokens(layout::dark());
    let scope_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    let muted = t.color("text-muted");
    let global_el = row().w(SCOPE_COL_WIDTH).center().child(
        text(global_label.to_uppercase())
            .key("plugins-scope-global")
            .font(scope_font)
            .color(muted)
            .truncate(),
    );
    let mut project_text = text(project_label.to_uppercase())
        .key("plugins-scope-project")
        .font(scope_font)
        .color(muted)
        .truncate();
    if let Some(tip) = project_unavailable_tip {
        project_text = project_text.help(tip).description(tip);
    }
    let project_el = row().w(SCOPE_COL_WIDTH).center().child(project_text);
    row()
        .full_width()
        .center_y()
        .px(t.space(Space::Sm).px() + 1.0)
        .gap(t.space(Space::Xs).px())
        .child(actions.grow(1.0).min_w(0.0))
        .child(global_el)
        .child(project_el)
}

/// Tone of the single runtime state line under a plugin/integration row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginStateTone {
    Info,
    Action,
    Warning,
}

impl PluginStateTone {
    pub fn line(self, line: &str) -> El {
        let t = tokens(layout::dark());
        let color = match self {
            Self::Info => t.color("text-muted"),
            Self::Action => t.color("accent-primary"),
            Self::Warning => t.color("status-warning"),
        };
        text(line)
            .text_role(TextRole::Small)
            .color(color)
            .truncate()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
    }
}

/// Solid-faithful plugin row with human display name, optional version, compact `…` menu button,
/// aligned activation switches under GLOBAL/PROJECT, and optional runtime state subtitle underneath.
#[allow(clippy::too_many_arguments)]
pub fn plugin_control_row(
    row_key: String,
    name: &str,
    version: Option<&str>,
    details: &str,
    leading: Option<El>,
    badge: Option<El>,
    overflow_trigger: El,
    global_switch: Option<El>,
    project_switch: Option<El>,
    state_line: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    // Matches Solid `.plugin-control-name` (`text-xs font-medium` -> `--font-size-xs` 11px,
    // `--font-weight-medium` 500, `--line-height-normal` 1.5 in `tailwind.config.js`).
    let name_size = t.number("font-size-xs").px();
    let name_font = TextStyle::new(name_size, t.number("font-weight-medium").px())
        .lh(name_size * t.number("line-height-normal").px());
    let version_font = TextStyle::new(10.0, t.number("font-weight-regular").px());
    let mut identity = row()
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .children(leading)
        .child(
            text(name)
                .font(name_font)
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some(ver) = version {
        identity = identity.child(
            text(ver)
                .font(version_font)
                .color(t.color("text-muted"))
                .truncate()
                .max_w(96.0)
                .shrink()
                .min_w(0.0),
        );
    }
    let top = row()
        .full_width()
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(identity.clip_rounded(0.0))
        .child(overflow_trigger)
        .child(row().w(SCOPE_COL_WIDTH).center().children(global_switch))
        .child(row().w(SCOPE_COL_WIDTH).center().children(project_switch));

    crate::card::Card::secondary()
        .key(row_key)
        .frame_border(crate::card::CardBorder::Subtle)
        .pad_style(crate::card::CardPadding::None)
        .no_gap()
        .min_height_px(33.0)
        .role("group")
        .label(name)
        .description(details)
        .help(details)
        .child(top)
        .maybe_child(badge.map(|badge| row().full_width().child(badge)))
        .maybe_child(state_line.map(|line| row().full_width().pt(2.0).child(line)))
        .build()
        .px(t.space(Space::Sm).px())
        .py(3.5)
}

pub fn plugin_action<S: 'static>(
    key: &str,
    label: &str,
    glyph: &'static Icon,
    disabled: bool,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> action_menu::Item<S> {
    let mut item = action_menu::Item::new(key, label, select);
    item.disabled = disabled;
    item.icon = Some(Rc::new(move || action_menu::item_icon(glyph)));
    item
}

pub fn plugin_confirmation(overlay: El) -> Option<El> {
    if !overlays::in_status() {
        return Some(overlay);
    }
    overlays::push(overlay);
    None
}

pub fn plugin_dialog<S: 'static>(
    key: &str,
    title: &str,
    description: Option<&str>,
    close: Option<El>,
    body: El,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let confirming = close.is_none();
    let header = crate::window_frame::UtilityHeader::new(title)
        .surface(crate::window_frame::HeaderSurface::Plain)
        .pad_uniform(Space::Sm)
        .wrap_title(true)
        .maybe_close_control(close)
        .build();
    let scroll_body = col()
        .full_width()
        .shrink()
        .min_h(0.0)
        .pad(Space::Md)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(body)
        .hover_scrollbar();
    let mut frame = crate::window_frame::WindowFrame::new(title)
        .key(key)
        .description(description.unwrap_or_default())
        .max_width_px(if confirming { 480.0 } else { 544.0 })
        .shrink_content()
        .min_height_px(0.0)
        .header(header)
        .child(scroll_body);
    if confirming {
        frame = frame.alert();
    }
    let card = frame
        .elevation(crate::window_frame::WindowElevation::Overlay)
        .build();
    let dialog = if confirming {
        crate::window_frame::CenteredDialog::alert(key, card)
    } else {
        crate::window_frame::CenteredDialog::dialog(key, card)
    };
    dialog.click_outside(true).on_close_tx(dismiss).build()
}

#[derive(Clone, Copy)]
pub enum PluginMenuTrigger {
    Add,
    Row,
}

/// A compact trigger and, when open, the shared menu outside the scrolling Status pane.
#[allow(clippy::too_many_arguments)]
pub fn plugin_actions<S: 'static>(
    menu_key: String,
    trigger_key: &str,
    label: &str,
    kind: PluginMenuTrigger,
    open: bool,
    disabled: bool,
    touch: bool,
    connection: Option<&str>,
    items: Vec<action_menu::Item<S>>,
    change: impl Fn(&mut S, bool, &mut Tx) -> bool + 'static,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let (glyph, placement) = match kind {
        PluginMenuTrigger::Add => (&PLUS, rune_kit::Placement::BottomStart),
        PluginMenuTrigger::Row => (&MORE_HORIZONTAL, rune_kit::Placement::BottomEnd),
    };
    if items.is_empty() && connection.is_none() {
        return el();
    }
    let (side, _, glyph_size, _) = IconButtonProfile::CompactBordered.metrics(layout::dark());
    let trigger = action_menu::trigger_view(
        action_menu::MenuTrigger::compact(label)
            .glyph(glyph)
            .bordered()
            .size(side)
            .icon_size(glyph_size)
            .disabled(disabled),
        open,
        trigger_key,
        &menu_key,
        items.first().map(|item| item.key.clone()),
        items.last().map(|item| item.key.clone()),
        change,
    );
    if disabled || !open {
        return trigger;
    }
    let t = tokens(layout::dark());
    let connection = connection.map(|message| {
        row()
            .items_center()
            .separate(Space::Xs)
            .padding(t.space(Space::Xs).px())
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout()
            .child(
                icon(&crate::icons::INFO, 14.0)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            )
            .child(
                text(message)
                    .text_role(TextRole::Small)
                    .color(t.color("text-muted"))
                    .wrap_anywhere()
                    .shrink(),
            )
    });
    overlays::push(action_menu::surface(
        menu_key,
        label,
        trigger_key,
        action_menu::SurfaceOptions {
            placement,
            touch,
            ..Default::default()
        },
        connection
            .into_iter()
            .chain(action_menu::controlled_rows(items, false)),
        close,
    ));
    trigger
}
