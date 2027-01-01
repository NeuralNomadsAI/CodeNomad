//! What a panel script names instead of style values.

use rune::{Color, El, Tx, col, text};

use crate::{
    Space, TextRole,
    chip::{Chip, ChipTone},
    disclosure, layout,
    segmented::{self, SegmentedActivation},
    tokens,
};

/// A script's semantic status badge (`ui.badge`): the shared pill chip (`--chip-radius`).
pub fn badge(label: &str, tone: &str) -> El {
    let chip_tone = match tone {
        "accent" => ChipTone::AccentSoft,
        "success" => ChipTone::Success,
        "warning" => ChipTone::Warning,
        "danger" => ChipTone::Danger,
        "muted" => ChipTone::Metadata,
        _ => ChipTone::Neutral,
    };
    Chip::new(label).tone(chip_tone).build()
}

/// A script's collapsible section (`ui.section`): animated disclosure chevron, heading,
/// optional count chip, and collapsible body.
pub fn section<S: 'static>(
    title: &str,
    open: bool,
    count: Option<&str>,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    body: Vec<El>,
) -> El {
    let t = tokens(layout::dark());
    let count = count.map(str::trim).filter(|c| !c.is_empty());
    let a11y_label = match count {
        Some(count) => format!("{title} ({count})"),
        None => title.to_owned(),
    };

    let header = disclosure::DisclosureHeader::<S>::new(open)
        .key(format!("panel-section-{title}"))
        .label(a11y_label)
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .chevron(disclosure::chevron_rtl(open, 12.0).color(t.color("text-muted")))
        .child(
            text(title)
                .font(t.text(TextRole::Caption))
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0)
                .a11y_hidden(),
        )
        .maybe_child(count.map(|count| {
            Chip::new(count)
                .tone(ChipTone::Metadata)
                .hide_inner_text()
                .build()
        }))
        .on_toggle_tx(toggle)
        .build();

    let mut container = col().gap(t.space(Space::Xs).px()).child(header);
    if open && !body.is_empty() {
        container = container.children(body);
    }
    container
}

/// A script's one-of-a-few choice (`ui.choice`): the shared segmented control.
pub fn choice<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    segmented::kit_fit(
        None,
        label,
        options,
        selected,
        false,
        SegmentedActivation::FollowsFocus,
        None,
        choose,
    )
}

/// A script's text field (`ui.field`): the shared text area, `rows` lines high and growing up
/// to twelve. `bind` reaches its `TextEdit` in the application's state; `changed` runs after
/// each edit of the text, and `focus_changed` tracks the inner editor's focus.
#[allow(clippy::too_many_arguments)]
pub fn field<S: 'static>(
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    rows: usize,
    disabled: bool,
    bind: impl for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + 'static,
    changed: impl Fn(&mut S, &mut Tx) + 'static,
    focus_changed: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    layout::textarea(edit)
        .label(label)
        .placeholder(placeholder)
        .auto_grow(rows, rows.max(12))
        .scroll_bar_styled(layout::scroll_bar_style())
        .read_only(disabled)
        .on_edit(bind)
        .on_change(changed)
        .on_focus_change(focus_changed)
        .build(&crate::field_kit(layout::dark()))
}

/// Wraps a script's scrollable viewport (`scrollX`, `scrollY`, or `ui.virtualList`) with the
/// shared overlay scrollbars in the active palette.
pub fn scroll_wrap(viewport: El, axes: (bool, bool), dark: bool) -> El {
    use rune_kit::ScrollBar;
    let style = layout::scroll_bar_style_for(dark);
    match axes {
        (true, true) => viewport.scroll_bars_xy_styled(style, style.horizontal()),
        (false, true) => viewport.scroll_bar_styled(style),
        (true, false) => viewport.scroll_bar_styled(style.horizontal()),
        (false, false) => viewport,
    }
}

/// A script's colour role (`fill = "surface"`, `color = "muted"`) in the active palette.
pub fn color(role: &str, dark: bool) -> Option<Color> {
    let token = match role {
        "background" => "surface-secondary",
        "surface" => "surface-canvas",
        "inset" => "surface-inset",
        "control" => "surface-control",
        "hover" => "surface-hover",
        "text" => "text-primary",
        "muted" => "text-muted",
        "border" => "border-base",
        "accent" => "accent-primary",
        "danger" => "status-error",
        "success" => "status-success",
        "warning" => "status-warning",
        _ => return None,
    };
    Some(tokens(dark).color(token))
}
