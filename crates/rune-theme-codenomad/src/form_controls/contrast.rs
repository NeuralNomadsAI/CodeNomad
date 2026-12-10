use crate::Tokens;
use rune::Color;

fn srgb_encode(linear: f32) -> f32 {
    let c = linear.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

pub(super) fn srgb_decode(encoded: f32) -> f32 {
    let c = encoded.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Composite `fg` over opaque linear `bg` in linear light.
pub(super) fn composite_linear(fg: Color, bg: Color) -> Color {
    let a = fg.a.clamp(0.0, 1.0);
    Color {
        r: fg.r.clamp(0.0, 1.0) * a + bg.r.clamp(0.0, 1.0) * (1.0 - a),
        g: fg.g.clamp(0.0, 1.0) * a + bg.g.clamp(0.0, 1.0) * (1.0 - a),
        b: fg.b.clamp(0.0, 1.0) * a + bg.b.clamp(0.0, 1.0) * (1.0 - a),
        a: 1.0,
    }
}

/// Composite `fg` over opaque linear `bg` in sRGB-encoded space, returning linear light.
pub(super) fn composite_srgb(fg: Color, bg: Color) -> Color {
    let a = fg.a.clamp(0.0, 1.0);
    let mix = |f: f32, b: f32| srgb_decode(srgb_encode(f) * a + srgb_encode(b) * (1.0 - a));
    Color {
        r: mix(fg.r, bg.r),
        g: mix(fg.g, bg.g),
        b: mix(fg.b, bg.b),
        a: 1.0,
    }
}

/// WCAG relative luminance of an opaque linear-sRGB `Color`.
fn linear_luminance(c: Color) -> f64 {
    0.2126 * f64::from(c.r.clamp(0.0, 1.0))
        + 0.7152 * f64::from(c.g.clamp(0.0, 1.0))
        + 0.0722 * f64::from(c.b.clamp(0.0, 1.0))
}

fn linear_contrast(a: Color, b: Color) -> f64 {
    let la = linear_luminance(a);
    let lb = linear_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

pub(super) fn worst_contrast(fg: Color, backgrounds: &[Color]) -> f64 {
    backgrounds
        .iter()
        .map(|&bg| {
            let lin = linear_contrast(composite_linear(fg, bg), bg);
            let srgb = linear_contrast(composite_srgb(fg, bg), bg);
            lin.min(srgb)
        })
        .fold(f64::INFINITY, f64::min)
}

pub(super) fn try_contrasting_color(
    t: &Tokens,
    candidates: &[&str],
    backgrounds: &[Color],
    min_ratio: f64,
) -> Option<Color> {
    for &token in candidates {
        let candidate = t.color(token);
        if worst_contrast(candidate, backgrounds) >= min_ratio {
            return Some(candidate);
        }
    }
    const FALLBACKS: [Color; 8] = [
        Color::BLACK,
        Color::WHITE,
        Color {
            r: 0.12,
            g: 0.12,
            b: 0.12,
            a: 1.0,
        },
        Color {
            r: 0.16,
            g: 0.16,
            b: 0.16,
            a: 1.0,
        },
        Color {
            r: 0.18,
            g: 0.18,
            b: 0.18,
            a: 1.0,
        },
        Color {
            r: 0.22,
            g: 0.22,
            b: 0.22,
            a: 1.0,
        },
        Color {
            r: 0.26,
            g: 0.26,
            b: 0.26,
            a: 1.0,
        },
        Color {
            r: 0.30,
            g: 0.30,
            b: 0.30,
            a: 1.0,
        },
    ];
    let best = FALLBACKS
        .into_iter()
        .max_by(|&a, &b| {
            worst_contrast(a, backgrounds)
                .partial_cmp(&worst_contrast(b, backgrounds))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(Color::BLACK);
    (worst_contrast(best, backgrounds) >= min_ratio).then_some(best)
}

pub(super) fn contrasting_color(
    t: &Tokens,
    candidates: &[&str],
    backgrounds: &[Color],
    min_ratio: f64,
) -> Color {
    if let Some(color) = try_contrasting_color(t, candidates, backgrounds, min_ratio) {
        return color;
    }
    if worst_contrast(Color::BLACK, backgrounds) >= worst_contrast(Color::WHITE, backgrounds) {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

pub(super) fn effective_backgrounds(surface: Color, base: Color) -> [Color; 2] {
    [
        composite_linear(surface, base),
        composite_srgb(surface, base),
    ]
}

pub(super) fn composite_over(fg: Color, bgs: &[Color]) -> Vec<Color> {
    let mut out = Vec::with_capacity(bgs.len() * 2);
    for &bg in bgs {
        out.push(composite_linear(fg, bg));
        out.push(composite_srgb(fg, bg));
    }
    out
}

pub(super) fn card_fill(t: &Tokens, selected: bool, disabled: bool) -> Color {
    let raw = if selected && !disabled {
        t.color("menu-item-selected-bg")
    } else {
        t.color("surface-control")
    };
    if disabled {
        return raw;
    }
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let bgs = effective_backgrounds(raw, base);
    if try_contrasting_color(t, &["text-primary", "text-secondary"], &bgs, 4.5).is_some() {
        raw
    } else {
        // When a translucent card fill straddles the 4.5:1 luminance boundary across linear
        // vs sRGB compositing, flatten it once so text always achieves >= 4.5:1.
        composite_srgb(raw, base)
    }
}

pub(super) fn card_hover_fill(t: &Tokens, card_fill: Color) -> Color {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let rest = effective_backgrounds(card_fill, base);
    let raw_hover = t.color("surface-hover");
    let hover = effective_backgrounds(raw_hover, base);
    let backgrounds = [rest[0], rest[1], hover[0], hover[1]];
    let focus_ok = try_contrasting_color(
        t,
        &[
            "focus-ring-color",
            "accent-primary",
            "text-primary",
            "text-secondary",
        ],
        &backgrounds,
        3.0,
    )
    .is_some();
    let text_ok =
        try_contrasting_color(t, &["text-primary", "text-secondary"], &backgrounds, 4.5).is_some();
    if focus_ok && text_ok {
        raw_hover
    } else {
        card_fill
    }
}

pub(super) fn card_text_colors(
    t: &Tokens,
    selected: bool,
    disabled: bool,
    card_fill: Color,
    hover_fill: Color,
) -> (Color, Color) {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let rest = effective_backgrounds(card_fill, base);
    if disabled {
        let muted = contrasting_color(
            t,
            &["text-muted", "text-secondary", "text-primary"],
            &rest,
            4.5,
        );
        return (muted, muted);
    }
    if selected {
        let label = contrasting_color(t, &["text-primary", "text-secondary"], &rest, 4.5);
        let desc = contrasting_color(t, &["text-secondary", "text-primary"], &rest, 4.5);
        (label, desc)
    } else {
        let hover = effective_backgrounds(hover_fill, base);
        let backgrounds = [rest[0], rest[1], hover[0], hover[1]];
        let label = contrasting_color(t, &["text-primary", "text-secondary"], &backgrounds, 4.5);
        let desc = contrasting_color(t, &["text-secondary", "text-primary"], &backgrounds, 4.5);
        (label, desc)
    }
}

pub(super) fn disabled_indicator_colors(t: &Tokens, card_fill: Color) -> (Color, Color, Color) {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let rest = effective_backgrounds(card_fill, base);
    let mut fill = t.color("surface-control");
    let mut ind_bgs = composite_over(fill, &rest);
    let border_candidates = [
        "border-muted",
        "border-strong",
        "text-muted",
        "text-secondary",
        "text-primary",
    ];
    let mut all_bgs = Vec::with_capacity(rest.len() + ind_bgs.len());
    all_bgs.extend_from_slice(&rest);
    all_bgs.extend_from_slice(&ind_bgs);
    let border = if let Some(color) = try_contrasting_color(t, &border_candidates, &all_bgs, 3.0) {
        color
    } else {
        fill = card_fill;
        ind_bgs = rest.to_vec();
        contrasting_color(t, &border_candidates, &rest, 3.0)
    };
    let mark = contrasting_color(
        t,
        &["text-muted", "text-secondary", "text-primary"],
        &ind_bgs,
        3.0,
    );
    (fill, border, mark)
}

pub(super) fn unchecked_indicator_colors(
    t: &Tokens,
    card_fill: Color,
    hover_fill: Color,
) -> (Color, Color) {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let raw_fill = t.color("surface-field");
    let rest = effective_backgrounds(card_fill, base);
    let hover = effective_backgrounds(hover_fill, base);
    let card_bgs = [rest[0], rest[1], hover[0], hover[1]];
    let fill = composite_over(raw_fill, &card_bgs);
    let candidates = [
        "border-base",
        "text-muted",
        "text-secondary",
        "text-primary",
        "accent-primary",
    ];
    let mut all = Vec::with_capacity(fill.len() + card_bgs.len());
    all.extend_from_slice(&fill);
    all.extend_from_slice(&card_bgs);
    if let Some(border) = try_contrasting_color(t, &candidates, &all, 3.0) {
        return (raw_fill, border);
    }
    // Keep the fallback fill transparent so translucent card fills are never painted twice.
    (
        Color::TRANSPARENT,
        contrasting_color(t, &candidates, &card_bgs, 3.0),
    )
}

pub(super) fn checked_radio_colors(t: &Tokens, card_fill: Color) -> (Color, Color, Color) {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let raw_fill = t.color("surface-field");
    let rest = effective_backgrounds(card_fill, base);
    let candidates = [
        "accent-primary",
        "focus-ring-color",
        "text-primary",
        "text-secondary",
    ];
    let fill_bgs = composite_over(raw_fill, &rest);
    let mut border_bgs = Vec::with_capacity(fill_bgs.len() + rest.len());
    border_bgs.extend_from_slice(&fill_bgs);
    border_bgs.extend_from_slice(&rest);
    let (indicator_fill, indicator_border) =
        if let Some(border) = try_contrasting_color(t, &candidates, &border_bgs, 3.0) {
            (raw_fill, border)
        } else {
            (
                Color::TRANSPARENT,
                contrasting_color(t, &candidates, &rest, 3.0),
            )
        };
    let active_fill_bgs = composite_over(indicator_fill, &rest);
    let mark = contrasting_color(t, &candidates, &active_fill_bgs, 3.0);
    (indicator_fill, indicator_border, mark)
}

pub(super) fn checked_checkbox_colors(t: &Tokens, card_fill: Color) -> (Color, Color, Color) {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let accent = t.color("accent-primary");
    let rest = effective_backgrounds(card_fill, base);
    let accent_bgs = composite_over(accent, &rest);
    let border_candidates = [
        "accent-primary",
        "focus-ring-color",
        "text-primary",
        "text-secondary",
    ];
    let mut accent_and_rest = Vec::with_capacity(accent_bgs.len() + rest.len());
    accent_and_rest.extend_from_slice(&accent_bgs);
    accent_and_rest.extend_from_slice(&rest);
    let (indicator_fill, indicator_border) = if worst_contrast(accent, &rest) >= 3.0 {
        (accent, accent)
    } else if let Some(border) = try_contrasting_color(t, &border_candidates, &accent_and_rest, 3.0)
    {
        (accent, border)
    } else {
        // Transparent fallback avoids painting a translucent selected card fill twice underneath
        // the checkmark.
        (
            Color::TRANSPARENT,
            contrasting_color(t, &border_candidates, &rest, 3.0),
        )
    };
    let active_fill_bgs = composite_over(indicator_fill, &rest);
    let preferred_mark = crate::selection_controls::selection_mark_on(indicator_fill);
    let mark =
        if indicator_fill.a >= 0.99 && worst_contrast(preferred_mark, &active_fill_bgs) >= 3.0 {
            preferred_mark
        } else {
            contrasting_color(
                t,
                &["text-on-accent", "text-primary", "surface-field"],
                &active_fill_bgs,
                3.0,
            )
        };
    (indicator_fill, indicator_border, mark)
}

pub(super) fn card_focus_ring_color(
    t: &Tokens,
    selected: bool,
    card_fill: Color,
    hover_fill: Color,
) -> Color {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let rest = effective_backgrounds(card_fill, base);
    let candidates = [
        "focus-ring-color",
        "accent-primary",
        "text-primary",
        "text-secondary",
    ];
    if selected {
        contrasting_color(t, &candidates, &rest, 3.0)
    } else {
        let hover = effective_backgrounds(hover_fill, base);
        let backgrounds = [rest[0], rest[1], hover[0], hover[1]];
        contrasting_color(t, &candidates, &backgrounds, 3.0)
    }
}

pub(super) fn surface_text_color(t: &Tokens, candidates: &[&str]) -> Color {
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    contrasting_color(t, candidates, &[base], 4.5)
}
