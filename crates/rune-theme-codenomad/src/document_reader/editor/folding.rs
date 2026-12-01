use super::*;
use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT};
use std::{fmt::Write, rc::Rc};

pub struct FoldGutter<'a> {
    pub ends: &'a [usize],
    pub closed: &'a [bool],
    pub visible: Option<&'a [usize]>,
}

pub fn fold_gutter<S: 'static>(
    dark: bool,
    displayed: &str,
    layout: SourceLayout,
    folds: FoldGutter<'_>,
    label: impl Fn(usize, bool) -> String,
    press: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    let m = metrics(dark);
    let width = gutter_width(m.style, folds.ends.len());
    let gap = t.space(Space::Lg).px() - m.padding;
    let side = m.style.line_px();
    let press = Rc::new(press);
    let mut numbers = String::new();
    let mut controls = Vec::new();
    let mut y = m.padding;
    for (row, value) in displayed.split('\n').enumerate() {
        let line = folds.visible.map_or(row, |lines| lines[row]);
        let rows = wrapped_rows(value, m.style, layout.wrap_width());
        if row != 0 {
            numbers.push('\n');
        }
        let _ = write!(numbers, "{}", line + 1);
        if folds.ends[line] != 0 {
            let closed = folds.closed[line];
            let help = label(line + 1, closed);
            let icon = if closed {
                &CHEVRON_RIGHT
            } else {
                &CHEVRON_DOWN
            };
            let press = press.clone();
            let run = Rc::new(move |s: &mut S, tx: &mut Tx| press(s, line, tx));
            let click = run.clone();
            controls.push(
                rune::row()
                    .key(format!("file-fold-{line}"))
                    .size(side, side)
                    .center()
                    .role("button")
                    .label(help.clone())
                    .help(help)
                    .expanded(!closed)
                    .focusable(true)
                    .hover(t.color("surface-hover"))
                    .focus_ring(
                        t.metric("windowIconFocus", "outlineWidth").px(),
                        t.metric("windowIconFocus", "outlineOffset").px(),
                        t.color("focus-ring-color"),
                    )
                    .on_press_tx(move |s, tx| click(s, tx))
                    .on_key(crate::layout::enter_action(run))
                    .child(rune::icon(icon, t.length(Length::Icon).px()).a11y_hidden())
                    .pin(Some(width - t.space(Space::Sm).px()), Some(y), None, None),
            );
        }
        y += rows as f32 * side;
        numbers.extend(std::iter::repeat_n('\n', rows - 1));
    }
    rune::col()
        .w(width + gap)
        .literal_direction()
        .child(
            rune::text(numbers.trim_end_matches('\n'))
                .key("file-line-numbers")
                .font(m.style)
                .w(width)
                .pt(m.padding)
                .pr(t.space(Space::Sm).px())
                .align(rune::Align::End)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .children(controls)
}

pub fn projected_source(
    dark: bool,
    path: &str,
    text: &str,
    wrap: bool,
    highlights: Option<SearchHighlights<'_>>,
) -> El {
    let m = metrics(dark);
    let field = rune::rich(text, source_spans(dark, path, text, highlights))
        .key("file-source-text")
        .literal_direction()
        .selectable(true)
        .font(m.style)
        .pad(Space::Sm);
    if wrap {
        field.grow(1.0).min_w(0.0).wrap_anywhere()
    } else {
        field
    }
}
