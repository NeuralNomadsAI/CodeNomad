use super::{
    DESKTOP_ROW_MIN_HEIGHT, INLINE_ACTION_TARGET, MENU_ITEM_GLYPH, RowActionTone, SessionBadgeKind,
};
use crate::{
    Length, Space, TextRole, attachment,
    layout::{self, enter_action},
    list_row::{
        ROW_INLINE_ACTION_GLYPH as INLINE_ACTION_GLYPH, RowActionReveal, RowActions, RowDivider,
        RowFocusRing, RowSelection, TOUCH_ROW_MIN_HEIGHT as COMPACT_ROW_MIN_HEIGHT, apply_divider,
        apply_focus_ring, row_title, selectable_row_shell,
    },
    shell::icons,
    tokens,
};
use rune::{Direction, El, Icon, TextStyle, Tx, row, text};
use std::rc::Rc;

const EXPANDER_SIZE: f32 = 20.0;
const EXPANDER_GLYPH: f32 = 14.0;
const TREE_STEP_PX: f32 = 16.0;
const INLINE_ACTION_COUNT: usize = 6;

/// Minimum docked row width (px) required to show all inline actions beside the full title
/// without overlapping any title text.
pub fn inline_actions_budget(
    title: &str,
    depth: usize,
    has_checkbox: bool,
    has_expander: bool,
) -> f32 {
    let t = tokens(layout::dark());
    let pad_x = t.space(Space::Sm).px();
    let gap = t.space(Space::Xs).px();
    let action_gap = t.space(Space::Xxs).px();
    let indent = if depth > 0 {
        depth as f32 * TREE_STEP_PX
    } else {
        0.0
    };
    let checkbox = if has_checkbox {
        crate::selection_controls::ROW_CHECKBOX_SIZE + gap
    } else {
        0.0
    };
    let expander = if has_expander {
        EXPANDER_SIZE + gap
    } else {
        0.0
    };
    let title_width = rune::text::measure_with(
        title,
        &[],
        t.text(TextRole::UiSmall),
        None,
        rune::text::RichLayoutOptions::new().direction(Direction::Auto),
    )
    .0;
    let select_content = t.length(Length::Icon).px() + t.space(Space::Sm).px() + title_width;
    let strip = t.space(Space::Xs).px()
        + INLINE_ACTION_COUNT as f32 * INLINE_ACTION_TARGET
        + (INLINE_ACTION_COUNT.saturating_sub(1)) as f32 * action_gap;
    2.0 * pad_x + indent + checkbox + expander + select_content + gap + strip
}

/// Returns `true` when a docked desktop session row must collapse its actions into the `…`
/// overflow menu trigger so inline buttons never overlap the row title.
pub fn compact_desktop_actions(
    width: f32,
    title: &str,
    depth: usize,
    has_checkbox: bool,
    has_expander: bool,
) -> bool {
    !width.is_finite()
        || width <= 0.0
        || inline_actions_budget(title, depth, has_checkbox, has_expander) > width - 0.5
}

/// Centered session header cluster combining optional status pill (SH3) and heading.
pub fn header_center(status: Option<El>, heading: El) -> El {
    let t = tokens(layout::dark());
    row()
        .items_center()
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Sm).px())
        .children(status)
        .child(heading)
}

pub struct MarkTreeRead<S> {
    pub label: &'static str,
    pub action: Option<crate::primitives::TxAction<S>>,
}

/// Session and Mission tree disclosure with descendant status and a mark-read menu.
pub fn row_expander<S: 'static>(
    key: &str,
    expanded: bool,
    activity: Option<SessionBadgeKind>,
    label: &str,
    title: &str,
    mark_read: Option<MarkTreeRead<S>>,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let mut btn = crate::disclosure::button(label, expanded, EXPANDER_GLYPH)
        .key(key)
        .help(title)
        .size(EXPANDER_SIZE)
        .focus_ring_role("accent-primary")
        .activate_on_space(false)
        .on_press_tx(toggle);
    if let Some(kind) = activity {
        btn = btn.fixed_ink(kind.colors(t).0);
    }
    let btn = btn.build();
    let Some(MarkTreeRead { label, action }) = mark_read else {
        return btn;
    };
    let menu = rune::PopupMenu::new()
        .style(layout::popup_menu_look().into_style())
        .item(rune::PopupItem::new("mark-read", label).enabled(action.is_some()));
    let key = key.to_owned();
    let open = Rc::new(move |tx: &mut Tx| {
        let action = action.clone();
        tx.popup_menu(menu.clone(), key.as_str(), move |s: &mut S, picked, tx| {
            if picked == Some("mark-read")
                && let Some(action) = &action
            {
                action(s, tx);
            }
        });
    });
    let secondary = open.clone();
    btn.on_secondary_press(move |_: &mut S, _, tx| secondary(tx))
        .on_key_preview(move |_: &mut S, event, tx| {
            let context = (event.key == rune::Key::ContextMenu
                && event.mods == rune::Mods::default())
                || (event.key == rune::Key::Function(10)
                    && event.mods
                        == (rune::Mods {
                            shift: true,
                            ..rune::Mods::default()
                        }));
            if context && !tx.key_repeat() {
                open(tx);
            }
            context
        })
}

/// Empty alignment spacer for rows without children, matching `.session-item-expander--spacer`.
pub fn row_expander_spacer() -> El {
    rune::el().size(EXPANDER_SIZE, EXPANDER_SIZE).a11y_hidden()
}

/// Favorite star shown on the row outside hover.
pub fn favorite_indicator(key: &str) -> El {
    row()
        .key(key)
        .size(INLINE_ACTION_TARGET, INLINE_ACTION_TARGET)
        .center()
        .a11y_hidden()
        .child(crate::favorite_star::mark(true, INLINE_ACTION_GLYPH))
}

/// Muted uppercase small-caps section heading matching `.session-sidebar-title`.
pub fn title(label: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-sm").px();
    let line = t.number("line-height-tight").px();
    let font = TextStyle::new(size, t.number("font-weight-semibold").px()).lh(size * line);
    text(label.to_uppercase())
        .font(font)
        .color(t.color("text-muted").alpha(0.6))
        .truncate()
        .min_w(0.0)
        .shrink()
        .role("heading")
        .label(label)
}

pub fn menu_favorite(favorite: bool) -> El {
    crate::favorite_star::mark(favorite, MENU_ITEM_GLYPH)
}

pub fn row_favorite<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    favorite: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::list_row::row_favorite(key, label, disabled, favorite, activate)
}

/// Inline action button shown on docked desktop rows (active / hovered).
pub fn row_action<S: 'static>(
    key: &str,
    icon: &'static Icon,
    label: &str,
    disabled: bool,
    tone: RowActionTone,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::list_row::row_action(key, icon, label, disabled, tone, activate)
}

/// Visible `…` trigger for the session row overflow action menu on phone / floating drawers
/// or compact docked desktop rows (e.g. badged rows, matching Solid `useSessionRowOverflow`).
pub fn overflow_trigger(label: &str, comfortable: bool) -> crate::action_menu::MenuTrigger {
    crate::list_row::row_overflow_trigger(label, comfortable)
}

#[derive(Default)]
pub struct SessionRowSlots {
    pub depth: usize,
    pub checkbox: Option<El>,
    pub expander: Option<El>,
    pub archived_pill: Option<(El, &'static str)>,
    pub status_pill: Option<(El, std::borrow::Cow<'static, str>)>,
    pub status_clearable: bool,
    pub favorite_pin: Option<El>,
    pub inline_actions: Vec<El>,
    pub overflow_trigger: Option<El>,
}

pub fn infer_status_tone(label: &str) -> attachment::SessionStatusTone {
    use crate::catalogue::{SUPPORTED_LOCALES, message, render_locale};
    use attachment::SessionStatusTone;
    use std::{collections::HashMap, sync::OnceLock};

    const KEYS: [(&str, SessionStatusTone); 10] = [
        ("sessionList.status.working", SessionStatusTone::Working),
        ("instanceTab.status.working", SessionStatusTone::Working),
        (
            "sessionList.status.needsPermission",
            SessionStatusTone::Permission,
        ),
        (
            "sessionList.status.needsInput",
            SessionStatusTone::Permission,
        ),
        (
            "instanceTab.status.permission",
            SessionStatusTone::Permission,
        ),
        ("sessionList.status.retrying", SessionStatusTone::Retrying),
        (
            "sessionList.status.compacting",
            SessionStatusTone::Compacting,
        ),
        (
            "instanceTab.status.compacting",
            SessionStatusTone::Compacting,
        ),
        ("sessionList.status.idle", SessionStatusTone::Idle),
        ("instanceTab.status.idle", SessionStatusTone::Idle),
    ];

    let active_locale = render_locale(|| "en");
    for (key, tone) in KEYS {
        if message(active_locale, key) == Some(label) {
            return tone;
        }
    }
    static ALL_LOCALES: OnceLock<HashMap<&'static str, SessionStatusTone>> = OnceLock::new();
    let table = ALL_LOCALES.get_or_init(|| {
        let mut map = HashMap::new();
        for &locale in SUPPORTED_LOCALES {
            for (key, tone) in KEYS {
                if let Some(value) = message(locale, key) {
                    map.entry(value).or_insert(tone);
                }
            }
        }
        map
    });
    table
        .get(label)
        .copied()
        .unwrap_or(SessionStatusTone::Neutral)
}

#[allow(clippy::too_many_arguments)]
pub fn session_row_with_tone<S: 'static>(
    row_key: &str,
    title: &str,
    selected: bool,
    reveal_actions: bool,
    disabled: bool,
    is_last: bool,
    is_subsession: bool,
    comfortable: bool,
    status_badge: Option<(attachment::SessionStatusTone, &'static str, String)>,
    inline_actions: Vec<El>,
    overflow_trigger: Option<El>,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    session_row(
        row_key,
        title,
        selected,
        reveal_actions,
        disabled,
        is_last,
        is_subsession,
        comfortable,
        SessionRowSlots {
            status_pill: status_badge.map(|(tone, status, badge_key)| {
                (
                    attachment::session_status_badge(tone, status).key(badge_key),
                    std::borrow::Cow::Borrowed(status),
                )
            }),
            inline_actions,
            overflow_trigger,
            ..SessionRowSlots::default()
        },
        select,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn session_row<S: 'static>(
    row_key: &str,
    title: &str,
    selected: bool,
    reveal_actions: bool,
    disabled: bool,
    is_last: bool,
    is_subsession: bool,
    comfortable: bool,
    slots: SessionRowSlots,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let min_h = if comfortable {
        COMPACT_ROW_MIN_HEIGHT
    } else {
        DESKTOP_ROW_MIN_HEIGHT
    };
    let pad_y = if comfortable {
        t.space(Space::Sm).px()
    } else {
        t.space(Space::Xs).px()
    };
    let pad_x = t.space(Space::Sm).px();
    let gap = t.space(Space::Xs).px();
    let action_gap = t.space(Space::Xxs).px();
    // Let indentation shrink before the disclosure slides under the hover strip.
    let indent = (slots.depth > 0).then(|| {
        rune::el()
            .w(slots.depth as f32 * TREE_STEP_PX - gap)
            .shrink()
            .a11y_hidden()
    });
    let inline = slots.overflow_trigger.is_none() && !slots.inline_actions.is_empty();
    let min_select_width = if inline {
        slots.inline_actions.len() as f32 * (INLINE_ACTION_TARGET + action_gap) - action_gap
    } else {
        0.0
    };
    let glyph = if is_subsession {
        &icons::BOT
    } else {
        &icons::USER
    };
    let icon_color = t.color(if is_subsession {
        "message-assistant-border"
    } else {
        "message-user-border"
    });
    let active_bg = t.color(if is_subsession {
        "session-assistant-active-bg"
    } else {
        "session-user-active-bg"
    });
    let ink = t.color(if selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let mut icon_el = rune::icon(glyph, t.length(Length::Icon).px())
        .color(icon_color)
        .a11y_hidden();
    if !selected {
        icon_el = icon_el.group_opacity(0.5, 1.0);
    }

    let select = Rc::new(select);
    let press = select.clone();
    let mut select_btn = apply_focus_ring(
        row()
            .key(row_key)
            .role("treeitem")
            .focusable(true)
            .focus_selected(selected)
            .disabled(disabled)
            .label(title)
            .w(0.0)
            .grow(1.0)
            .shrink()
            .min_w(min_select_width)
            .min_h(min_h)
            .py(pad_y)
            .items_center()
            .gap(t.space(Space::Sm).px()),
        dark,
        RowFocusRing::Accent,
    )
    .child(icon_el)
    .child(
        row_title(title, t.text(TextRole::UiSmall), ink)
            .help_when_truncated(title)
            .dir(Direction::Auto),
    );
    let archived_el = if let Some((mut pill, archived_desc)) = slots.archived_pill {
        if slots.status_pill.is_none() {
            select_btn = select_btn.description(archived_desc);
        }
        if !disabled {
            let archived_select = select.clone();
            pill = pill.on_press(move |s: &mut S, tx: &mut rune::Tx| archived_select(s, tx));
        }
        Some(pill)
    } else {
        None
    };
    let status_el = if let Some((mut pill, status_desc)) = slots.status_pill {
        select_btn = select_btn.description(status_desc);
        // Match Solid `session-list.tsx`: non-clearable status badges (e.g. Working)
        // never swallow clicks; clicking them selects/opens the session row.
        if !disabled && !slots.status_clearable {
            let status_select = select.clone();
            pill = pill.on_press(move |s: &mut S, tx: &mut rune::Tx| status_select(s, tx));
        }
        Some(pill)
    } else {
        None
    };
    let favorite_pin = slots.favorite_pin.map(|pin| {
        if disabled {
            pin
        } else {
            let pin_select = select.clone();
            pin.on_press(move |s: &mut S, tx: &mut rune::Tx| pin_select(s, tx))
        }
    });
    if !disabled {
        select_btn = select_btn
            .on_press(move |s: &mut S, tx: &mut rune::Tx| press(s, tx))
            .on_key(enter_action(select.clone()));
    }

    let mut top = row()
        .w_full()
        .min_w(0.0)
        .min_h((min_h - pad_y * 2.0).max(0.0))
        .gap(gap)
        .items_center()
        .children(indent)
        .children(slots.checkbox)
        .children(slots.expander)
        .child(select_btn);

    if let Some(pill) = archived_el {
        top = top.child(pill);
    }

    if let Some(pill) = status_el {
        top = top.child(pill);
    }

    let inline_overlay = if inline && reveal_actions {
        Some(
            RowActions::new(RowActionReveal::Always)
                .gap(action_gap)
                .overlay(
                    pad_x,
                    t.color("surface-secondary"),
                    if selected {
                        active_bg
                    } else {
                        t.color("surface-hover-overlay")
                    },
                )
                .children(slots.inline_actions)
                .build_for(dark),
        )
    } else {
        None
    };

    if let Some(trigger) = slots.overflow_trigger {
        if comfortable {
            if let Some(pin) = favorite_pin {
                top = top.child(pin);
            }
            top = top.child(trigger);
        } else if reveal_actions {
            // Docked desktop compact row (e.g. badged row): swap the far-right 20px slot
            // from the star pin (or reserved 20px spacer) to `…` on hover/focus so title & badge never shift.
            top = top.child(trigger);
        } else if let Some(pin) = favorite_pin {
            top = top.child(pin);
        } else {
            top = top.child(
                rune::el()
                    .size(INLINE_ACTION_TARGET, INLINE_ACTION_TARGET)
                    .a11y_hidden(),
            );
        }
    } else if let Some(pin) = favorite_pin {
        top = top.child(pin);
    }

    let inner = selectable_row_shell(
        dark,
        selected,
        RowSelection::Custom {
            selected_fill: active_bg,
            hover_fill: t.color("surface-hover-overlay"),
            selected_border: Some(t.color("list-item-highlight-border")),
        },
        RowDivider::None,
        false,
    )
    .min_h(min_h)
    .px(pad_x)
    .child(top)
    .children(inline_overlay);

    let wrapper = row()
        .role("group")
        .label(title)
        .w_full()
        .min_w(0.0)
        .child(inner);
    if !is_last {
        apply_divider(wrapper, dark, RowDivider::Base)
    } else {
        wrapper
    }
}
