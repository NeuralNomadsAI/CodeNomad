use super::{blend, icons, setting_label_style, table_width};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};

#[allow(clippy::too_many_arguments)]
pub fn shortcut_row<S: 'static>(
    row_key: String,
    label: &str,
    binding: &str,
    empty_label: &str,
    clear_label: &str,
    clear_disabled: bool,
    on_clear: impl Fn(&mut S) + 'static,
    actions: Vec<El>,
    extra: Vec<El>,
    description: Option<String>,
    help: Option<&str>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    use crate::window_control::{CloseKind, close_button_with_disabled};
    let clear_btn = close_button_with_disabled(
        CloseKind::Clear,
        clear_label,
        clear_disabled,
        move |s, _| on_clear(s),
    );
    let binding_text = if binding.is_empty() {
        text(empty_label)
            .text_role(TextRole::Small)
            .color(t.color("text-muted"))
            .truncate()
    } else {
        text(binding)
            .text_role(TextRole::Mono)
            .color(t.color("text-primary"))
            .literal_direction()
            .truncate()
    };
    let shortcut_box = row()
        .w(184.0)
        .min_w(128.0)
        .min_h(30.0)
        .center_y()
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .pl(t.space(Space::Sm).px())
        .pr(2.0)
        .separate(Space::Xs)
        .child(el().grow(1.0).shrink().min_w(0.0).child(binding_text))
        .child(clear_btn);
    let left = col()
        .grow(1.0)
        .shrink()
        .min_w(140.0)
        .separate(Space::Xxs)
        .child(text(label).text_role(TextRole::Body).wrap())
        .children(extra);
    let mut group = row()
        .key(row_key)
        .role("group")
        .label(label)
        .full_width()
        .min_w(0.0)
        .min_h(38.0)
        .py(6.0)
        .flex_wrap()
        .center_y()
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
        .child(left)
        .child(shortcut_box)
        .children(
            (!actions.is_empty()).then(|| row().center_y().separate(Space::Xs).children(actions)),
        );
    if let Some(description) = description {
        group = group.description(description);
    }
    if let Some(help) = help {
        group = group.help(help);
    }
    group
}

pub fn setting_table_frame(label: &str, header: El, rows: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .role("table")
        .label(label)
        .full_width()
        .min_w(0.0)
        .border(1.0, t.color("border-base"))
        .child(header)
        .children(rows)
}

pub fn setting_table_header(item: &str, state: &str, compact: bool) -> El {
    let t = tokens(layout::dark());
    let header_bg = blend(t.color("surface-inset"), t.color("surface-secondary"), 0.25);
    row()
        .role("row")
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Md)
        .px(14.0)
        .py(10.0)
        .fill(header_bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(
            col()
                .role("columnheader")
                .label(item)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text(item.to_uppercase())
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                ),
        )
        .child(
            col()
                .role("columnheader")
                .label(state)
                .w(table_width(compact))
                .child(
                    text(state.to_uppercase())
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                ),
        )
}

pub fn setting_table_row_with_icon(
    icon_key: &str,
    label: &str,
    control: El,
    compact: bool,
    first: bool,
) -> El {
    let t = tokens(layout::dark());
    let mut r = row()
        .role("row")
        .full_width()
        .min_w(0.0)
        .min_h(42.0)
        .center_y()
        .separate(Space::Md)
        .px(12.0)
        .py(5.0);
    if !first {
        r = r.border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-row"));
    }
    r.child(
        row()
            .role("rowheader")
            .label(label)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .center_y()
            .separate(Space::Sm)
            .child(
                rune::icon(icons::content_icon(icon_key), 16.0)
                    .color(t.color("text-secondary"))
                    .a11y_hidden(),
            )
            .child({
                let size = t.number("font-size-sm").px();
                let mono = rune::TextStyle::new(size, t.number("font-weight-regular").px())
                    .lh(size * t.number("line-height-normal").px())
                    .mono();
                text(label)
                    .font(mono)
                    .color(t.color("text-primary"))
                    .shrink()
                    .wrap()
                    .a11y_hidden()
            }),
    )
    .child(el().role("cell").w(table_width(compact)).child(control))
}

fn table_header(label: &str, role: &'static str) -> El {
    col()
        .role(role)
        .label(label)
        .child(text(label).font(setting_label_style()).wrap().a11y_hidden())
}

pub fn checkbox_table_header_with_info(sr_label: &str, columns: [(&str, El); 3]) -> El {
    let t = tokens(layout::dark());
    if super::stacked_controls() {
        let mut cols = row().full_width().min_w(0.0).center_y().separate(Space::Xs);
        for (title, info) in columns {
            cols = cols.child(
                row()
                    .role("columnheader")
                    .label(title)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .center()
                    .separate(Space::Xxs)
                    .child(
                        text(title)
                            .text_role(TextRole::Label)
                            .color(t.color("text-secondary"))
                            .shrink()
                            .truncate()
                            .a11y_hidden(),
                    )
                    .child(info),
            );
        }
        return col()
            .role("row")
            .full_width()
            .min_w(0.0)
            .min_h(34.0)
            .pb(t.space(Space::Xs).px())
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
            .child(el().role("columnheader").label(sr_label).h(0.0))
            .child(cols);
    }
    let mut header = row()
        .role("row")
        .full_width()
        .min_w(0.0)
        .min_h(34.0)
        .center_y()
        .separate(Space::Sm)
        .pb(t.space(Space::Xs).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(
            col()
                .role("columnheader")
                .label(sr_label)
                .grow(1.0)
                .min_w(0.0),
        );
    for (title, info) in columns {
        header = header.child(
            row()
                .role("columnheader")
                .label(title)
                .w(108.0)
                .center()
                .separate(Space::Xxs)
                .child(
                    text(title)
                        .text_role(TextRole::Label)
                        .color(t.color("text-secondary"))
                        .a11y_hidden(),
                )
                .child(info),
        );
    }
    header
}

pub fn checkbox_table_row(label: &str, cells: [El; 3]) -> El {
    let t = tokens(layout::dark());
    if super::stacked_controls() {
        return col()
            .role("row")
            .full_width()
            .min_w(0.0)
            .py(6.0)
            .separate(Space::Xs)
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
            .child(table_header(label, "rowheader").full_width().min_w(0.0))
            .child(
                row()
                    .full_width()
                    .min_w(0.0)
                    .center_y()
                    .separate(Space::Xs)
                    .children(cells.map(|cell| {
                        col()
                            .role("cell")
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .center()
                            .child(cell)
                    })),
            );
    }
    row()
        .role("row")
        .full_width()
        .min_w(0.0)
        .min_h(36.0)
        .py(4.0)
        .center_y()
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
        .child(table_header(label, "rowheader").grow(1.0).min_w(0.0))
        .children(cells.map(|cell| col().role("cell").w(108.0).center().child(cell)))
}
