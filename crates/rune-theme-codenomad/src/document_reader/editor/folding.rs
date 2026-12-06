use super::*;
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
            let press = press.clone();
            controls.push(
                crate::icon_button::IconButton::toggle(
                    &crate::workspace_tree::icons::CHEVRON_RIGHT,
                    help,
                    !closed,
                )
                .custom_glyph(crate::disclosure::chevron(
                    !closed,
                    t.length(Length::Icon).px(),
                ))
                .toggle_aria(crate::icon_button::ToggleAria::Expanded)
                .key(format!("file-fold-{line}"))
                .size(side)
                .activate_on_space(false)
                .on_press_tx(move |s, tx| press(s, line, tx))
                .build_for(dark)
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
