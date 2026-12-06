use super::{CHIP_HEIGHT, GRIP_VERTICAL, SHIELD, ZAP, section_drag};
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{Cursor, El, Span, TextStyle, Tx, col, el, icon, rich, row, text};
use std::rc::Rc;

/// Full-width two-segment Permissions mode toggle matching Solid `ConversationPermissions`:
/// square `.window-action.icon-toggle` buttons with `Zap`/`Shield` icons and blue active tint.
pub fn permissions_toggle<S: 'static>(
    label: &str,
    options: [&str; 2],
    selected: Option<usize>,
    disabled: bool,
    locale: &str,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = &*kit(dark);
    let rtl = crate::catalogue::direction(locale) == "rtl";
    let (active_bg, active_hover) = t.icon_toggle_active_fills();
    let control_bg = t.color("surface-control");
    let inactive_hover = t.color("surface-hover");
    let border = t.color("border-base");
    let control_h = t
        .length(if layout::touch_controls() {
            Length::TouchTarget
        } else {
            Length::Control
        })
        .px();
    let icons = [&ZAP, &SHIELD];

    let mut group = row()
        .full_width()
        .role("radiogroup")
        .focus_group()
        .label(label)
        .aria_disabled(disabled)
        .fill(control_bg);

    for (index, option) in options.iter().enumerate() {
        let active = selected == Some(index);
        let fg = if active {
            t.color("text-primary")
        } else {
            t.color("text-secondary")
        };
        let (fill, hover_fill) = if active {
            (active_bg, active_hover)
        } else {
            (control_bg, inactive_hover)
        };
        let borders = if index == 0 {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            [1.0, 1.0, 1.0, 0.0]
        };
        let on_pick = choose.clone();
        let mut segment = row()
            .key(format!("segment{index}"))
            .grow(1.0)
            .min_w(0.0)
            .shrink()
            .min_h(control_h)
            .center()
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .gap(t.space(Space::Xs).px())
            .radius(0.0)
            .fill(fill)
            .border_sides(borders, border)
            .border_layout()
            .role("radio")
            .label(*option)
            .position_in_set(index + 1, 2)
            .checked(active)
            .focusable(true)
            .focus_selected(active)
            .focus_ring(2.0, 2.0, k.c.border_focus)
            .child(
                icon(icons[index], 14.0)
                    .key(format!("permission-mode-icon-{index}"))
                    .color(fg)
                    .a11y_hidden(),
            )
            .child(
                text(*option)
                    .text_role(TextRole::Small)
                    .color(fg)
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .a11y_hidden(),
            );
        if !disabled {
            segment = segment
                .hover(hover_fill)
                .on_press(move |s: &mut S| on_pick(s, index));
        } else {
            segment = segment.opacity(0.65);
        }
        group = group.child(segment);
    }

    let on_commit = choose;
    group.on_key(move |s, event, tx| {
        if event.mods != rune::Mods::default() {
            return false;
        }
        let Some(index) = tx
            .focused()
            .and_then(|key| key.strip_prefix("segment"))
            .and_then(|idx| idx.parse::<usize>().ok())
            .filter(|idx| *idx < 2)
        else {
            return false;
        };
        let next = match event.key {
            rune::Key::Left if !rtl => (index + 1) % 2,
            rune::Key::Right if rtl => (index + 1) % 2,
            rune::Key::Right | rune::Key::Left | rune::Key::Down | rune::Key::Up => (index + 1) % 2,
            rune::Key::Home => 0,
            rune::Key::End => 1,
            rune::Key::Enter => {
                if !disabled && !tx.key_repeat() {
                    on_commit(s, index);
                }
                return true;
            }
            rune::Key::Text(ref ch) if ch == " " => {
                if !disabled && !tx.key_repeat() {
                    on_commit(s, index);
                }
                return true;
            }
            _ => return false,
        };
        tx.focus(format!("segment{next}"), true);
        true
    })
}

/// Semantic drag event reported by [`status_section_header`]'s reorder grip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SectionDrag {
    Start,
    Move {
        indicator_y: Option<f32>,
        ghost_y: f32,
        pointer: [f32; 2],
    },
    Step(i8),
    End,
}

/// Status section header with chevron, small muted regular title, optional
/// inline content (e.g. Tokens chips directly on the title row), info icon, and reorder grip.
#[allow(clippy::too_many_arguments)]
pub fn status_section_header<S: 'static>(
    section_id: &str,
    title: &str,
    expanded: bool,
    inline_chips: Option<Vec<El>>,
    summary: Option<&str>,
    info: Option<El>,
    grip_label: &str,
    dragging: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    on_drag: impl Fn(&mut S, SectionDrag, &mut Tx) + 'static,
    on_move_key: impl Fn(&mut S, i8, &mut Tx) + 'static,
) -> El {
    status_section_header_with_extra(
        section_id,
        title,
        expanded,
        inline_chips,
        None,
        summary,
        info,
        grip_label,
        dragging,
        toggle,
        on_drag,
        on_move_key,
    )
}

/// Status section header supporting an optional custom trailing summary element when collapsed
/// (such as a compact quota bar or status pill), well-spaced from the section title.
#[allow(clippy::too_many_arguments)]
pub fn status_section_header_with_extra<S: 'static>(
    section_id: &str,
    title: &str,
    expanded: bool,
    inline_chips: Option<Vec<El>>,
    header_extra: Option<El>,
    summary: Option<&str>,
    info: Option<El>,
    grip_label: &str,
    dragging: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    on_drag: impl Fn(&mut S, SectionDrag, &mut Tx) + 'static,
    on_move_key: impl Fn(&mut S, i8, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let chev = crate::disclosure::chevron_rtl(expanded, 14.0).color(t.color("text-secondary"));
    let header_font = TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-regular").px(),
    );
    let action = Rc::new(toggle);
    let on_press = action.clone();
    let has_inline_chips = inline_chips.is_some();
    let section_left = row()
        .min_h(22.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(chev)
        .child(
            text(title)
                .font(header_font)
                .color(t.color("text-secondary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    let trigger_min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        36.0
    };
    let mut trigger = row()
        .key("trigger")
        .label(title)
        .grow(1.0)
        .min_w(0.0)
        .min_h(trigger_min_h)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
        .hover(t.color("surface-hover-overlay"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(section_left);
    if let Some(chips) = inline_chips {
        if let Some(summary_text) = summary {
            trigger = trigger
                .label(format!("{title} · {summary_text}"))
                .help(summary_text);
        }
        if expanded {
            // Solid `status-tokens.css`: expanded chips start right beside `Tokens` and wrap
            // cleanly on the title row.
            trigger = trigger.flex_wrap().children(chips);
        } else {
            // Solid `status-tokens.css`: collapsed chips stay inline on one clipped strip,
            // spaced cleanly away from the title.
            trigger = trigger.child(
                row()
                    .key("status-session-usage-strip")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .pl(t.space(Space::Sm).px())
                    .items_center()
                    .justify_end()
                    .gap(t.space(Space::Xs).px())
                    .clip_rounded(0.0)
                    .children(chips),
            );
        }
    } else if let Some(extra) = header_extra {
        if let Some(summary_text) = summary {
            trigger = trigger
                .label(format!("{title} · {summary_text}"))
                .help(summary_text);
        }
        trigger = trigger.child(
            row()
                .key(format!("status-section-extra-{section_id}"))
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .pl(t.space(Space::Md).px())
                .items_center()
                .justify_end()
                .gap(t.space(Space::Xs).px())
                .child(extra),
        );
    } else if let Some(summary) = summary {
        trigger = trigger
            .label(format!("{title} · {summary}"))
            .help(summary)
            .child(
                row()
                    .key(format!("status-section-summary-{section_id}"))
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .pl(t.space(Space::Md).px())
                    .items_center()
                    .justify_end()
                    .child(
                        text(summary)
                            .text_role(TextRole::Small)
                            .color(t.color("text-muted"))
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    ),
            );
    } else {
        trigger = trigger.child(el().grow(1.0).min_w(0.0));
    }

    let grip_key = format!("status-grip-{section_id}");
    let dragged_key = grip_key.clone();
    let on_drag = Rc::new(on_drag);
    let (grip_w, grip_h) = if layout::touch_controls() {
        let side = t.length(Length::TouchTarget).px();
        (side, side)
    } else {
        (20.0, 24.0)
    };
    let grip = row()
        .key(grip_key)
        .size(grip_w, grip_h)
        .center()
        .role("button")
        .label(grip_label)
        .help(grip_label)
        .focusable(true)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
        .cursor(if dragging {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
        .hover(kit(layout::dark()).c.hover)
        .hover_group_pointer()
        .press_color(kit(layout::dark()).c.icon_base)
        .on_drag(
            move |s: &mut S, drag: &mut rune::Drag, tx: &mut Tx| match drag.phase {
                rune::Phase::Down => {
                    on_drag(s, SectionDrag::Start, tx);
                    let point = drag.window_point();
                    let key = dragged_key.clone();
                    let on_drag = on_drag.clone();
                    tx.read_elements(move |s, elements, tx| {
                        if let Some(preview) = section_drag::drop_preview(elements, &key, point) {
                            on_drag(
                                s,
                                SectionDrag::Move {
                                    indicator_y: preview.indicator_y,
                                    ghost_y: preview.ghost_y,
                                    pointer: point,
                                },
                                tx,
                            );
                        }
                    });
                }
                rune::Phase::Move => {
                    let point = drag.window_point();
                    let key = dragged_key.clone();
                    let on_drag = on_drag.clone();
                    tx.read_elements(move |s, elements, tx| {
                        if let Some(preview) = section_drag::drop_preview(elements, &key, point) {
                            on_drag(
                                s,
                                SectionDrag::Move {
                                    indicator_y: preview.indicator_y,
                                    ghost_y: preview.ghost_y,
                                    pointer: point,
                                },
                                tx,
                            );
                        }
                    });
                }
                rune::Phase::Up if drag.cancelled() => on_drag(s, SectionDrag::End, tx),
                rune::Phase::Up => {
                    let point = drag.window_point();
                    let key = dragged_key.clone();
                    let on_drag = on_drag.clone();
                    tx.read_elements(move |s, elements, tx| {
                        let distance = section_drag::drop_distance(elements, &key, point);
                        for _ in 0..distance.unsigned_abs() {
                            on_drag(s, SectionDrag::Step(distance.signum() as i8), tx);
                        }
                        on_drag(s, SectionDrag::End, tx);
                    });
                }
            },
        )
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            match event.key {
                rune::Key::Up => {
                    on_move_key(s, -1, tx);
                    true
                }
                rune::Key::Down => {
                    on_move_key(s, 1, tx);
                    true
                }
                _ => false,
            }
        })
        .child(
            icon(&GRIP_VERTICAL, 12.0)
                .color(kit(layout::dark()).c.icon_muted)
                .group_color(kit(layout::dark()).c.icon_base)
                .a11y_hidden(),
        );

    let trailing = row()
        .min_h(26.0)
        .items_center()
        .py(if has_inline_chips && expanded {
            t.space(Space::Xs).px()
        } else {
            0.0
        })
        .children(info)
        .child(grip);

    let mut bar = row()
        .key(format!("status-section-header-{section_id}"))
        .role("group")
        .w_full()
        .pr(t.space(Space::Xs).px())
        .child(trigger)
        .child(trailing);
    bar = if has_inline_chips && expanded {
        bar.items_start()
    } else {
        bar.items_center()
    };
    if dragging {
        bar = bar
            .fill(t.color("surface-hover"))
            .border(1.0, t.color("accent-primary").alpha(0.45))
            .border_layout();
    }
    bar
}

/// Accordion item container matching Solid `.right-panel-accordion-item` + `.right-panel-accordion-content`.
pub fn status_section_item(section_key: &'static str, header: El, body: Option<El>) -> El {
    status_section_item_dragging(section_key, header, body, false)
}

/// Accordion item container with visual dim while being dragged to reorder.
pub fn status_section_item_dragging(
    section_key: &'static str,
    header: El,
    body: Option<El>,
    dragging: bool,
) -> El {
    let t = tokens(layout::dark());
    let mut item = col()
        .key(section_key)
        .full_width()
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(header);
    if let Some(body) = body {
        item = item.child(
            col()
                .full_width()
                .px(t.space(Space::Md).px())
                .pb(t.space(Space::Md).px())
                .child(body),
        );
    }
    if dragging {
        item = item.opacity(0.42);
    }
    item
}

/// Out-of-flow horizontal accent insertion line pinned at `top` during Status section drag.
pub fn status_section_drop_indicator(top: f32) -> El {
    let t = tokens(layout::dark());
    let accent = t.color("accent-primary");
    row()
        .key("status-section-drop-indicator")
        .pin(Some(0.0), Some(top), Some(0.0), None)
        .h(2.0)
        .items_center()
        .fill(accent)
        .inert()
        .a11y_hidden()
        .child(el().size(6.0, 6.0).fill(accent).inert().a11y_hidden())
}

/// Floating lifted section preview following the pointer vertically during Status section drag.
pub fn status_section_drag_ghost(title: &str, top: f32) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Xs).px();
    let title_font = TextStyle::new(
        t.number("font-size-xs").px(),
        t.number("font-weight-semibold").px(),
    );
    let card = row()
        .key("status-section-drag-ghost")
        .pin(Some(inset), Some(top), Some(inset), None)
        .h(30.0)
        .px(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .items_center()
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("accent-primary"))
        .border_layout()
        .opacity(0.94)
        .inert()
        .a11y_hidden()
        .child(
            icon(&GRIP_VERTICAL, 12.0)
                .color(t.color("accent-primary"))
                .a11y_hidden(),
        )
        .child(
            text(title)
                .font(title_font)
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    k.elevate(card, &k.elevation.floating)
}

/// Flush-left gray italic empty-state copy matching Solid `.right-panel-empty-text` (no card).
pub fn empty_state_note(message: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-sm").px();
    let font = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    rich(message, vec![Span::new(0, message.len()).italic()])
        .font(font)
        .color(t.color("text-muted"))
        .opacity(0.55)
        .wrap()
        .role("status")
}

/// MCP server status card on `--surface-secondary` with a subtle border, matching Solid `InstanceServiceStatus`.
pub fn mcp_server_card(help_text: &str, child: El) -> El {
    let t = tokens(layout::dark());
    col()
        .full_width()
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base").alpha(0.5))
        .border_layout()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Xs)
        .help(help_text)
        .child(child)
}

/// Compact small-caps token metric chip matching Solid `usage-metrics.css`
/// (`ENTRÉE 669K`, `SORTIE 31K`, `RAISONNEMENT 32K`, `COÛT Inclus`).
pub fn token_metric_chip(label: &str, value: &str, full: &str) -> El {
    let t = tokens(layout::dark());
    let caption = format!("{label}: {full}");
    let label_font = TextStyle::new(9.0, t.number("font-weight-medium").px());
    let value_font = TextStyle::new(10.0, t.number("font-weight-semibold").px());
    row()
        .min_h(CHIP_HEIGHT)
        .items_center()
        .gap(5.0)
        .px(t.space(Space::Sm).px())
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .border(1.0, t.color("border-base"))
        .border_layout()
        .label(caption.clone())
        .help(caption)
        .child(
            text(label.to_uppercase())
                .font(label_font)
                .color(t.color("text-muted")),
        )
        .child(text(value).font(value_font).color(t.color("text-primary")))
}

/// Wrapping row of compact small-caps token chips for the Status tab.
pub fn token_metrics_row(key: &str, chips: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    row()
        .key(key)
        .full_width()
        .wrap()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .children(chips)
}
