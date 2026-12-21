//! Workspace file content search bar, status chrome, and match result rows.
use crate::{
    Length, Space, TextRole,
    button::{Button, ControlSize},
    feedback,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    list_row::{
        DESKTOP_ROW_MIN_HEIGHT, ListRow, RowActivation, RowDivider, RowFocusRing, RowSelection,
        TOUCH_ROW_MIN_HEIGHT,
    },
    loading::{LoaderSize, LoadingIndicator},
    search_field::{FieldSize, SearchField},
    tokens, workspace_tree,
};
use rune::{Direction, El, TextHighlight, Tx, col, icon, row, text};
use std::ops::Range;

/// Upper bound on per-line submatch highlight ranges honored by the UI.
pub const MAX_SUBMATCH_HIGHLIGHTS: usize = 32;

/// Filters and caps submatch byte ranges to sorted, disjoint, non-empty, valid
/// UTF-8 boundaries within `text`. Used strictly for visual highlighting.
pub fn submatch_ranges(text_slice: &str, submatches: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut prev_end = 0usize;
    for range in submatches.iter().take(MAX_SUBMATCH_HIGHLIGHTS) {
        if range.start >= prev_end
            && range.start < range.end
            && range.end <= text_slice.len()
            && text_slice.is_char_boundary(range.start)
            && text_slice.is_char_boundary(range.end)
        {
            out.push(range.clone());
            prev_end = range.end;
        }
    }
    out
}

/// Builds themed highlight overlays for validated submatch ranges.
pub fn submatch_highlights(
    dark: bool,
    text_slice: &str,
    submatches: &[Range<usize>],
) -> Vec<TextHighlight> {
    let bg = tokens(dark).color("transcript-search-mark");
    submatch_ranges(text_slice, submatches)
        .into_iter()
        .map(|range| TextHighlight::new(range, bg).radius(0.0))
        .collect()
}

pub struct BarSpec<'a> {
    pub aria_label: &'a str,
    pub clear_visible: bool,
    pub clear_label: &'a str,
    pub case_sensitive: bool,
    pub case_label: &'a str,
    pub case_disabled: bool,
    pub submit_label: &'a str,
    pub submit_disabled: bool,
    pub divider: bool,
    pub touch: bool,
    pub rtl: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn bar<S: 'static>(
    input: rune_kit::TextInput,
    spec: BarSpec<'_>,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    on_toggle_case: impl Fn(&mut S, &mut Tx) + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    layout::with_touch_controls(spec.touch, || {
        let case_btn = IconButton::toggle(
            &workspace_tree::icons::CASE_SENSITIVE,
            spec.case_label,
            spec.case_sensitive,
        )
        .profile(IconButtonProfile::Compact)
        .disabled(spec.case_disabled)
        .key("files-content-search-case")
        .on_press_tx(on_toggle_case)
        .build();
        let submit_btn = IconButton::action(&crate::shell::icons::SEARCH, spec.submit_label)
            .profile(IconButtonProfile::Compact)
            .disabled(spec.submit_disabled)
            .key("files-content-search-submit")
            .on_press_tx(on_submit)
            .build();
        let field = SearchField::boxed(input, "files-content-search-input")
            .row_key("files-content-search-row")
            .field_size(FieldSize::Compact)
            .touch(spec.touch)
            .without_leading_icon()
            .clear_button_with_key(
                spec.clear_visible,
                "files-content-search-clear",
                spec.clear_label,
                on_clear,
            )
            .filter_toggle(case_btn)
            .trailing(submit_btn)
            .build();
        let mut container = col()
            .full_width()
            .dir(if spec.rtl {
                Direction::Rtl
            } else {
                Direction::Ltr
            })
            .px(t.space(Space::Md).px())
            .py(t.space(Space::Sm).px())
            .role("search")
            .label(spec.aria_label)
            .key("files-content-search-bar")
            .child(field);
        if spec.divider {
            container = container
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
                .border_layout();
        }
        container
    })
}

pub fn validation_error(message: &str, rtl: bool) -> El {
    let t = tokens(layout::dark());
    col()
        .full_width()
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .px(t.space(Space::Md).px())
        .pb(t.space(Space::Xs).px())
        .child(feedback::inline_error(message).key("files-content-search-validation-error"))
}

pub fn saved_results_bar<S: 'static>(
    count_label: &str,
    show_label: &str,
    touch: bool,
    rtl: bool,
    on_show: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let size = if touch {
        ControlSize::Large
    } else {
        ControlSize::Small
    };
    row()
        .full_width()
        .min_w(0.0)
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .key("files-content-search-saved-bar")
        .child(
            text(count_label)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .min_w(0.0)
                .grow(1.0)
                .shrink(),
        )
        .child(
            Button::ghost(show_label)
                .control_size(size)
                .key("files-content-search-show-results")
                .on_press_tx(on_show)
                .build(),
        )
}

pub fn loading_bar<S: 'static>(
    searching_label: &str,
    cancel_label: &str,
    touch: bool,
    rtl: bool,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let size = if touch {
        ControlSize::Large
    } else {
        ControlSize::Small
    };
    row()
        .full_width()
        .min_w(0.0)
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .key("files-content-search-summary")
        .child(
            row()
                .min_w(0.0)
                .grow(1.0)
                .shrink()
                .center_y()
                .gap(t.space(Space::Xs).px())
                .child(
                    LoadingIndicator::spinner()
                        .size(LoaderSize::Small)
                        .color(t.color("text-muted"))
                        .key("files-content-search-spinner")
                        .build_for(dark),
                )
                .child(
                    text(searching_label)
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .role("status")
                        .key("files-content-search-loading")
                        .truncate()
                        .min_w(0.0)
                        .shrink(),
                ),
        )
        .child(
            Button::secondary(cancel_label)
                .control_size(size)
                .key("files-content-search-cancel")
                .on_press_tx(on_cancel)
                .build(),
        )
}

pub fn summary_bar<S: 'static>(
    count_label: Option<&str>,
    back_label: &str,
    touch: bool,
    rtl: bool,
    on_back: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let size = if touch {
        ControlSize::Large
    } else {
        ControlSize::Small
    };
    let status = match count_label {
        Some(label) => text(label)
            .text_role(TextRole::Small)
            .color(t.color("text-muted"))
            .role("status")
            .key("files-content-search-count")
            .truncate()
            .min_w(0.0)
            .grow(1.0)
            .shrink(),
        None => rune::el().grow(1.0).min_w(0.0),
    };
    row()
        .full_width()
        .min_w(0.0)
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .key("files-content-search-summary")
        .child(status)
        .child(
            Button::ghost(back_label)
                .control_size(size)
                .key("files-content-search-back")
                .on_press_tx(on_back)
                .build(),
        )
}

pub fn truncated_note(message: &str, rtl: bool) -> El {
    let t = tokens(layout::dark());
    col()
        .full_width()
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(feedback::inline_status(message).key("files-content-search-truncated"))
}

pub fn error_block<S: 'static>(
    message: &str,
    retry_label: Option<&str>,
    retry_disabled: bool,
    touch: bool,
    rtl: bool,
    on_retry: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let size = if touch {
        ControlSize::Large
    } else {
        ControlSize::Small
    };
    let mut block = col()
        .full_width()
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .child(feedback::inline_error(message).key("files-content-search-error"));
    if let Some(label) = retry_label {
        block = block.child(
            layout::action_row().child(
                Button::secondary(label)
                    .control_size(size)
                    .disabled(retry_disabled)
                    .key("files-content-search-retry")
                    .on_press_tx(on_retry)
                    .build(),
            ),
        );
    }
    block
}

pub struct ResultRow<'a> {
    pub path: &'a str,
    pub line: usize,
    pub text: &'a str,
    pub submatches: &'a [Range<usize>],
    pub aria_label: &'a str,
    pub selected: bool,
    pub disabled: bool,
    pub touch: bool,
    pub rtl: bool,
}

pub fn result_row<S: 'static>(
    key: impl Into<String>,
    row_spec: ResultRow<'_>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let file_name = row_spec
        .path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(row_spec.path);
    let glyph = workspace_tree::entry_icon(file_name, None);
    let path_ink = t.color(if row_spec.selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let muted = t.color("text-muted");
    let excerpt_ink = t.color("text-primary");
    let line_suffix = format!(":{}", row_spec.line);
    let header = row()
        .full_width()
        .min_w(0.0)
        .dir(if row_spec.rtl {
            Direction::Rtl
        } else {
            Direction::Ltr
        })
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(
            icon(glyph, t.length(Length::Icon).px())
                .color(muted)
                .a11y_hidden(),
        )
        .child(
            row()
                .min_w(0.0)
                .grow(1.0)
                .shrink()
                .literal_direction()
                .center_y()
                .child(
                    text(row_spec.path)
                        .text_role(TextRole::Small)
                        .color(path_ink)
                        .truncate()
                        .min_w(0.0)
                        .shrink()
                        .a11y_hidden(),
                )
                .child(
                    text(line_suffix)
                        .text_role(TextRole::Small)
                        .color(muted)
                        .a11y_hidden(),
                ),
        );
    let highlights = submatch_highlights(dark, row_spec.text, row_spec.submatches);
    let excerpt = text(row_spec.text)
        .full_width()
        .min_w(0.0)
        .text_role(TextRole::MonoSmall)
        .color(excerpt_ink)
        .dir(Direction::Auto)
        .wrap_anywhere()
        .text_highlights(highlights)
        .a11y_hidden();
    let content = col()
        .full_width()
        .min_w(0.0)
        .gap(t.space(Space::Xxs).px())
        .child(header)
        .child(excerpt);
    let min_h = if row_spec.touch {
        TOUCH_ROW_MIN_HEIGHT
    } else {
        DESKTOP_ROW_MIN_HEIGHT
    };
    ListRow::button(row_spec.aria_label)
        .key(key)
        .help(format!("{}:{}", row_spec.path, row_spec.line))
        .selected(row_spec.selected)
        .disabled(row_spec.disabled)
        .selection(RowSelection::NeutralStrong)
        .focus_ring(RowFocusRing::Accent)
        .divider(RowDivider::Base)
        .activation(RowActivation::None)
        .min_height(min_h)
        .padding(t.space(Space::Md).px(), t.space(Space::Sm).px())
        .center_y(false)
        .child(content)
        .on_press_tx(on_press)
        .build()
}

pub fn results_list(rows: Vec<El>, aria_label: &str, rtl: bool) -> El {
    col()
        .full_width()
        .min_w(0.0)
        .dir(if rtl { Direction::Rtl } else { Direction::Ltr })
        .role("list")
        .label(aria_label)
        .key("files-content-search-results")
        .children(rows)
}
