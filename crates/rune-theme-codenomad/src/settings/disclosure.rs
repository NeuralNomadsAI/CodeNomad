use super::{blend, memory_badge, server_action_icon_button, setting_label_style};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};

/// Compact muted pill tag for profile badges (`Ouvert`, `Suivant`).
pub fn profile_tag(label: &str, accent: bool) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let tone = if accent {
        t.color("accent-primary")
    } else {
        t.color("text-secondary")
    };
    let fill = if accent {
        blend(
            tone,
            t.color("surface-inset"),
            if dark { 0.14 } else { 0.12 },
        )
    } else {
        t.color("surface-inset")
    };
    el().px(6.0)
        .py(1.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(fill)
        .border(1.0, t.color("border-base"))
        .child(text(label).text_role(TextRole::Small).color(tone))
}

/// Disclosure whose accessible name differs from its visible summary (e.g. `sr-only` "Entries "
/// prefix in memory) and renders trailing pill badges next to the count.
pub fn disclosure_with_badges<S: 'static>(
    a11y_label: &str,
    visible_label: &str,
    badges: &[(&str, bool)],
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let toggle = std::rc::Rc::new(toggle);
    let press = toggle.clone();
    let glyph = if open {
        kit.glyph.triangle_down
    } else {
        kit.glyph.triangle_right
    };
    let mut arrow = rune::icon(glyph, 13.0).color(t.color("text-muted"));
    if !open {
        arrow = arrow.mirror_in_rtl();
    }
    let label_group = row()
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .child(el().size(16.0, 16.0).center().child(arrow))
        .child(
            text(visible_label)
                .text_role(TextRole::Label)
                .color(t.color("text-secondary"))
                .shrink()
                .wrap(),
        );
    let mut trigger_inner = row()
        .shrink()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .separate(Space::Sm)
        .a11y_hidden()
        .child(label_group);
    if !badges.is_empty() {
        let mut badge_group = row()
            .shrink()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .separate(Space::Xs);
        for &(badge_label, warning) in badges {
            badge_group = badge_group.child(memory_badge(badge_label, warning));
        }
        trigger_inner = trigger_inner.child(badge_group);
    }
    let trigger = row()
        .key("trigger")
        .role("button")
        .label(a11y_label)
        .expanded(open)
        .focusable(true)
        .shrink()
        .min_w(0.0)
        .min_h(28.0)
        .center_y()
        .hover(t.color("surface-hover-overlay"))
        .child(trigger_inner)
        .on_press(move |s| press(s))
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            match event.key {
                rune::Key::Enter => {
                    if !tx.key_repeat() {
                        toggle(s);
                    }
                    true
                }
                rune::Key::Text(ref ch) if ch == " " => {
                    if !tx.key_repeat() {
                        toggle(s);
                    }
                    true
                }
                _ => false,
            }
        })
        .focus_ring(2.0, 2.0, kit.c.border_focus);
    let mut root = col()
        .role("group")
        .full_width()
        .min_w(0.0)
        .separate(Space::Sm)
        .motion(rune::Spring::NONE)
        .child(
            row()
                .key("header")
                .full_width()
                .min_w(0.0)
                .center_y()
                .child(trigger),
        );
    if open {
        root = root.child(
            col()
                .key("content")
                .role("region")
                .label(a11y_label)
                .full_width()
                .min_w(0.0)
                .child(body),
        );
    }
    root
}

/// Radio entry row for desktop data profile management under Startup State.
#[allow(clippy::too_many_arguments)]
pub fn profile_entry_row<S: 'static>(
    row_key: String,
    label: &str,
    details: &str,
    tag: Option<(&str, bool)>,
    selected: bool,
    disabled: bool,
    on_select: impl Fn(&mut S) + 'static,
    remove: Option<(String, String, bool, impl Fn(&mut S) + 'static)>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let accent = t.color("accent-primary");
    let dot = el()
        .size(14.0, 14.0)
        .radius(7.0)
        .center()
        .border(
            1.5,
            if selected {
                accent
            } else {
                t.color("border-base")
            },
        )
        .fill(t.color("surface-field"))
        .children(selected.then(|| el().size(6.0, 6.0).radius(3.0).fill(accent)))
        .a11y_hidden();
    let title_line = row()
        .center_y()
        .flex_wrap()
        .separate(Space::Xs)
        .child(
            text(label)
                .font(setting_label_style())
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .content_direction()
                .shrink()
                .wrap()
                .a11y_hidden(),
        )
        .children(tag.map(|(tag_label, is_accent)| profile_tag(tag_label, is_accent)));
    let body = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(title_line)
        .child(
            text(details)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap()
                .a11y_hidden(),
        );
    let select_rc = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| on_select(s));
    let click = select_rc.clone();
    let mut choice = row()
        .key(row_key)
        .role("radio")
        .label(label)
        .description(details)
        .checked(selected)
        .disabled(disabled)
        .focusable(!disabled)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .py(4.0)
        .px(4.0)
        .child(dot)
        .child(body);
    if !disabled {
        choice = choice
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(layout::enter_action(select_rc));
    }
    let choice = choice.focus_ring(1.0, 0.0, kit.c.border_focus);
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .child(choice);
    if let Some((rm_key, rm_label, rm_disabled, on_remove)) = remove {
        line = line.child(
            server_action_icon_button("trash-2", &rm_label, rm_disabled, on_remove).key(rm_key),
        );
    }
    line
}

pub fn disclosure<S: 'static>(
    label: &str,
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    disclosure_with_meta(label, None, None, None, open, body, toggle)
}

/// D11 leading-triangle disclosure (`▸`/`▾`) with muted summary, optional count, info tip, and
/// trailing badge (e.g. "Server setting").
#[allow(clippy::too_many_arguments)]
pub fn disclosure_with_meta<S: 'static>(
    label: &str,
    count: Option<&str>,
    info: Option<El>,
    trailing: Option<El>,
    open: bool,
    body: El,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let toggle = std::rc::Rc::new(toggle);
    let press = toggle.clone();
    let glyph = if open {
        kit.glyph.triangle_down
    } else {
        kit.glyph.triangle_right
    };
    let mut arrow = rune::icon(glyph, 13.0).color(t.color("text-muted"));
    if !open {
        arrow = arrow.mirror_in_rtl();
    }
    let mut trigger_inner = row()
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .a11y_hidden()
        .child(el().size(16.0, 16.0).center().child(arrow))
        .child(
            text(label)
                .text_role(TextRole::Label)
                .color(t.color("text-secondary"))
                .shrink()
                .wrap(),
        );
    if let Some(count) = count {
        trigger_inner = trigger_inner.child(
            text(count)
                .text_role(TextRole::Small)
                .color(t.color("text-muted")),
        );
    }
    let trigger = row()
        .key("trigger")
        .role("button")
        .label(label)
        .expanded(open)
        .focusable(true)
        .shrink()
        .min_w(0.0)
        .min_h(28.0)
        .center_y()
        .hover(t.color("surface-hover-overlay"))
        .child(trigger_inner)
        .on_press(move |s| press(s))
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            match event.key {
                rune::Key::Enter => {
                    if !tx.key_repeat() {
                        toggle(s);
                    }
                    true
                }
                rune::Key::Text(ref ch) if ch == " " => {
                    if !tx.key_repeat() {
                        toggle(s);
                    }
                    true
                }
                _ => false,
            }
        })
        .focus_ring(2.0, 2.0, kit.c.border_focus);
    let mut header = row()
        .key("header")
        .full_width()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(
            row()
                .center_y()
                .shrink()
                .min_w(0.0)
                .separate(Space::Xs)
                .child(trigger)
                .children(info),
        );
    if let Some(trailing) = trailing {
        header = header.child(trailing);
    }
    let mut root = col()
        .role("group")
        .full_width()
        .min_w(0.0)
        .separate(Space::Sm)
        .motion(rune::Spring::NONE)
        .child(header);
    if open {
        root = root.child(
            col()
                .key("content")
                .role("region")
                .label(label)
                .full_width()
                .min_w(0.0)
                .child(body),
        );
    }
    root
}
