use super::{
    FORM_FOCUS_ANCHOR,
    contrast::{
        card_fill, card_focus_ring_color, card_hover_fill, card_text_colors, composite_linear,
        contrasting_color, effective_backgrounds, try_contrasting_color, worst_contrast,
    },
};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, el, row, text};

pub fn clear_choice_button<S: 'static>(
    key: &str,
    text_label: &str,
    accessible_label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let mut fill = card_fill(t, false, disabled);
    let mut hover = card_hover_fill(t, fill);
    let border = if disabled {
        let rest = effective_backgrounds(fill, base);
        let disabled_candidates = [
            "border-muted",
            "border-base",
            "text-muted",
            "text-secondary",
            "text-primary",
        ];
        if worst_contrast(fill, &[base]) >= 3.0 {
            t.color("border-muted")
        } else if let Some(color) =
            try_contrasting_color(t, &disabled_candidates, &[base, rest[0], rest[1]], 3.0)
        {
            color
        } else {
            fill = base;
            contrasting_color(t, &disabled_candidates, &[base], 3.0)
        }
    } else {
        let rest = effective_backgrounds(fill, base);
        let hover_bgs = effective_backgrounds(hover, base);
        let rest_visible = worst_contrast(fill, &[base]) >= 3.0;
        let hover_visible = worst_contrast(hover, &[base]) >= 3.0;
        let candidates = [
            "border-base",
            "border-strong",
            "text-secondary",
            "text-primary",
        ];
        if rest_visible && hover_visible {
            t.color("border-base")
        } else {
            let mut boundary_bgs = vec![base];
            if !rest_visible {
                boundary_bgs.extend_from_slice(&rest);
            }
            if !hover_visible {
                boundary_bgs.extend_from_slice(&hover_bgs);
            }
            if let Some(color) = try_contrasting_color(t, &candidates, &boundary_bgs, 3.0) {
                color
            } else if !rest_visible {
                if let Some(color) =
                    try_contrasting_color(t, &candidates, &[base, rest[0], rest[1]], 3.0)
                {
                    hover = fill;
                    color
                } else {
                    // When the control surface sits in the 2.5-2.9:1 gap where neither the fill
                    // nor any single border reaches 3:1 against both dock and fill, match the
                    // dock surface so a single high-contrast border meets >= 3:1 cleanly.
                    fill = base;
                    hover = card_hover_fill(t, fill);
                    let next_hover_bgs = effective_backgrounds(hover, base);
                    let next_hover_visible = worst_contrast(hover, &[base]) >= 3.0;
                    if next_hover_visible {
                        contrasting_color(t, &candidates, &[base], 3.0)
                    } else if let Some(color) = try_contrasting_color(
                        t,
                        &candidates,
                        &[base, next_hover_bgs[0], next_hover_bgs[1]],
                        3.0,
                    ) {
                        color
                    } else {
                        hover = fill;
                        contrasting_color(t, &candidates, &[base], 3.0)
                    }
                }
            } else {
                hover = fill;
                t.color("border-base")
            }
        }
    };
    let focus_color = card_focus_ring_color(t, false, fill, hover);
    let (label_color, _) = card_text_colors(t, false, disabled, fill, hover);
    let mut button = row()
        .key(key.to_string())
        .role("button")
        .label(accessible_label)
        .focusable(!disabled)
        .disabled(disabled)
        .focus_return(FORM_FOCUS_ANCHOR)
        .self_start()
        .min_h(t.metric("button", "minHeight").px())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .center()
        .radius(0.0)
        .fill(fill)
        .border(1.0, border)
        .focus_ring(2.0, -4.0, focus_color)
        .focus_ring_radius(0.0)
        .child(
            text(text_label)
                .key("label")
                .text_role(TextRole::Button)
                .color(label_color)
                .wrap_anywhere()
                .a11y_hidden(),
        );
    if !disabled {
        let action = std::rc::Rc::new(press);
        let click = action.clone();
        button = button
            .hover(hover)
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(layout::enter_action(action));
    }
    button
}

pub fn actions_row(actions: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    let mut r = row()
        .w_full()
        .flex_wrap()
        .justify_end()
        .center_y()
        .gap(t.space(Space::Sm).px())
        .pt(t.space(Space::Sm).px())
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout();
    for action in actions {
        r = r.child(action);
    }
    r
}

pub fn form_actions_row(cancel: El, submit: El) -> El {
    actions_row([cancel, submit])
}

/// Primary submit action button for interruption forms, matching Solid
/// `.selector-button.selector-button-primary` (`--accent-primary` fill, `--text-on-accent` ink)
/// while preserving WCAG 4.5:1 label contrast across all palettes.
pub fn primary_button<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let accent_primary = t.color("accent-primary");
    let accent_hover = t.color("accent-hover");
    let primary_bgs = effective_backgrounds(accent_primary, base);
    let hover_bgs = effective_backgrounds(accent_hover, base);
    let (fill, ink) = if let Some(on_accent) =
        try_contrasting_color(t, &["text-on-accent"], &primary_bgs, 4.5)
    {
        (accent_primary, on_accent)
    } else if let Some(on_accent) = try_contrasting_color(t, &["text-on-accent"], &hover_bgs, 4.5) {
        (accent_hover, on_accent)
    } else {
        (
            accent_primary,
            contrasting_color(
                t,
                &["text-on-accent", "text-primary", "surface-field"],
                &primary_bgs,
                4.5,
            ),
        )
    };
    let fill_bgs = effective_backgrounds(fill, base);
    let hover_fill = if fill != accent_hover && worst_contrast(ink, &hover_bgs) >= 4.5 {
        accent_hover
    } else if fill != accent_primary && worst_contrast(ink, &primary_bgs) >= 4.5 {
        accent_primary
    } else {
        fill
    };
    let focus_color = contrasting_color(
        t,
        &[
            "focus-ring-color",
            "accent-primary",
            "text-primary",
            "text-secondary",
        ],
        &[base, fill_bgs[0], fill_bgs[1]],
        3.0,
    );
    let action = std::rc::Rc::new(on_press);
    let click = action.clone();
    let mut btn = el()
        .key(key.to_string())
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .min_h(t.length(crate::Length::Control).px())
        .px(t.space(Space::Md).px())
        .center()
        .fill(fill)
        .border(1.0, fill)
        .motion(rune::Spring::NONE)
        .child(
            text(label)
                .key("label")
                .text_role(TextRole::UiSmall)
                .color(ink)
                .nowrap()
                .a11y_hidden(),
        );
    if disabled {
        btn = btn.opacity(0.55);
    } else {
        btn = btn
            .cursor(rune::Cursor::Pointer)
            .hover(hover_fill)
            .on_press(move |s: &mut S| click(s))
            .on_key(move |s: &mut S, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match event.key {
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            action(s);
                        }
                        true
                    }
                    rune::Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            action(s);
                        }
                        true
                    }
                    _ => false,
                }
            });
    }
    btn.focus_ring(2.0, 2.0, focus_color)
}
