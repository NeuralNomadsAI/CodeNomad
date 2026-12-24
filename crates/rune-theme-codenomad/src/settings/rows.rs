use super::{icons, stacked_controls};
use crate::{
    Space,
    card::{Card, CardBorder, CardPadding},
    layout::{self, Layout},
    section_header::{HeaderScale, SectionHeader, heading},
    tokens,
};
use rune::{El, col, el, row, text};

pub fn card(child: El) -> El {
    Card::section().child(child).build()
}

/// A [`card`] listed inside a settings section, whose own line closes the last one.
pub fn listed_card(child: El, last: bool) -> El {
    if !last {
        return card(child);
    }
    let closing = Card::section().frame_border(CardBorder::None);
    closing.child(child).build().pb(0.0)
}

pub(crate) fn setting_label_style() -> rune::TextStyle {
    let t = tokens(layout::dark());
    let size = t.number("font-size-sm").px();
    rune::TextStyle::new(size, t.number("font-weight-medium").px())
        .lh(size * t.number("line-height-normal").px())
}

/// Card heading one step above the 12px setting labels (Solid `.settings-card-title`).
pub fn card_title(title: &str) -> El {
    heading(title, HeaderScale::Card)
}

pub fn card_title_with_icon(title: &str, icon: &'static rune::Icon) -> El {
    SectionHeader::new(title)
        .scale(HeaderScale::Card)
        .icon(icon)
        .wrap_row(false)
        .build()
}

pub const INFO_CARD_ICON: &rune::Icon = &icons::INFO;
pub const CONNECTIVITY_CARD_ICON: &rune::Icon = &icons::NETWORK;

/// Full-width medium-weight status line placed below a section/card heading (Solid `.settings-toggle-title`).
pub fn setting_status_title(status: &str) -> El {
    let t = tokens(layout::dark());
    text(status)
        .font(setting_label_style())
        .color(t.color("text-primary"))
        .full_width()
        .wrap()
        .role("status")
}

pub fn card_header(title: &str, status: Option<&str>) -> El {
    SectionHeader::new(title)
        .scale(HeaderScale::Card)
        .maybe_status(status)
        .build()
}

pub fn input_action_row(input: El, action: El) -> El {
    layout::action_row().child(input.grow(1.0)).child(action)
}

pub fn input_with_actions(input: El, actions: impl IntoIterator<Item = El>) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .child(input.grow(1.0).shrink().min_w(0.0))
        .children(actions)
}

pub fn text_field<S: 'static>(
    edit: &rune::edit::TextEdit,
    key: &str,
    label: &str,
    placeholder: &str,
    ltr: bool,
    disabled: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::edit::TextEdit + 'static,
) -> El {
    let field = if ltr {
        layout::literal_field(edit)
    } else {
        layout::field(edit)
    };
    field
        .label(label)
        .placeholder(placeholder)
        .disabled(disabled)
        .on_edit(on_edit)
        .build(&crate::field_kit(layout::dark()))
        .key(key)
}

/// Literal numeric settings input (`InputMode::Numeric` for integers, `InputMode::Decimal` for
/// decimals, `Autofill::Off`, LTR direction, and live `aria-invalid`) backed by
/// `rune_kit::TextInput` + `field_kit`.
#[allow(clippy::too_many_arguments)]
pub fn number_text_field<S: 'static>(
    edit: &rune::edit::TextEdit,
    key: &str,
    label: &str,
    placeholder: &str,
    integer: bool,
    invalid: bool,
    disabled: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::edit::TextEdit + 'static,
) -> El {
    layout::literal_field(edit)
        .label(label)
        .placeholder(placeholder)
        .input_mode(if integer {
            rune::InputMode::Numeric
        } else {
            rune::InputMode::Decimal
        })
        .autofill(rune::Autofill::Off)
        .invalid(invalid)
        .disabled(disabled)
        .on_edit(on_edit)
        .build(&crate::field_kit(layout::dark()))
        .key(key)
}

#[allow(clippy::too_many_arguments)]
pub fn tracked_text_field<S: 'static>(
    edit: &rune::edit::TextEdit,
    key: &str,
    label: &str,
    placeholder: Option<&str>,
    secret: bool,
    disabled: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::edit::TextEdit + 'static,
    on_change: impl Fn(&mut S) + 'static,
) -> El {
    let input = match placeholder {
        Some(hint) => layout::hinted_field(edit, hint),
        None => layout::field(edit),
    }
    .label(label)
    .disabled(disabled)
    .on_edit(on_edit)
    .on_change(move |s, _| on_change(s));
    let input = if secret {
        input.secure().revealed(false)
    } else {
        input
    };
    input.build(&crate::field_kit(layout::dark())).key(key)
}

pub fn label_with_info(label: El, info: El) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Xs)
        .child(label)
        .child(info)
}

pub fn card_header_control(title: &str, control: El) -> El {
    SectionHeader::new(title)
        .scale(HeaderScale::Card)
        .separate(Space::Md)
        .trailing(control)
        .build()
}

pub fn trailing_action_row() -> El {
    if stacked_controls() {
        layout::action_row()
            .motion(rune::Spring::NONE)
            .justify_start()
    } else {
        end_aligned_actions()
    }
}

pub fn end_aligned_actions() -> El {
    layout::action_row()
        .motion(rune::Spring::NONE)
        .justify_end()
}

pub fn divided_rows(rows: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    let mut stack = col().full_width().min_w(0.0);
    for (index, item) in rows.into_iter().enumerate() {
        stack = stack.child(if index == 0 {
            item
        } else {
            el().full_width()
                .min_w(0.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-row"))
                .child(item)
        });
    }
    stack
}

/// A row of [`divided_rows`] with what explains or completes it underneath.
pub fn row_with_notes(content: El, notes: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    let notes: Vec<El> = notes.into_iter().collect();
    let bottom = if notes.is_empty() {
        0.0
    } else {
        t.space(Space::Xs).px()
    };
    col()
        .full_width()
        .min_w(0.0)
        .separate(Space::Xs)
        .pb(bottom)
        .child(content)
        .children(notes)
}

pub fn setting_row(label: &str, control: El) -> El {
    setting_row_with_info(label, None, control)
}

pub(super) fn stacked_row(label: &str, info: Option<El>, control: El) -> El {
    col()
        .full_width()
        .min_w(0.0)
        .py(4.0)
        .separate(Space::Xs)
        .child(
            row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .separate(Space::Xs)
                .child(text(label).font(setting_label_style()).shrink().wrap())
                .children(info),
        )
        .child(el().full_width().min_w(0.0).child(control))
}

/// Setting row holding a select/picker control: horizontal on desktop, stacked with a full-width
/// control below its label on narrow/mobile viewports (matching Solid `settings-screen.css`).
pub fn picker_row(label: &str, info: Option<El>, picker: El) -> El {
    if stacked_controls() {
        return stacked_row(label, info, picker);
    }
    setting_row_with_info(label, info, picker)
}

pub fn language_row(label: &str, picker: El) -> El {
    setting_row(label, picker)
}

pub fn field_row(label: &str, info: Option<El>, field: El) -> El {
    if stacked_controls() {
        return stacked_row(label, info, field);
    }
    row()
        .full_width()
        .min_w(0.0)
        .min_h(42.0)
        .py(6.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Md)
        .child(
            row()
                .center_y()
                .shrink()
                .min_w(0.0)
                .separate(Space::Xs)
                .child(text(label).font(setting_label_style()).shrink().wrap())
                .children(info),
        )
        .child(
            el().min_w(160.0)
                .max_w(360.0)
                .grow(1.0)
                .shrink()
                .child(field),
        )
}

pub fn info_row(label: &str, value: &str, muted: bool) -> El {
    info_row_styled(label, value, muted, true)
}

/// Info row with regular (non-monospace) value text, matching Solid `opencode-setup-panel.tsx`
/// plain `<span>` values inside `.settings-info-row` (`BA83`).
pub fn info_row_plain(label: &str, value: &str, muted: bool) -> El {
    info_row_styled(label, value, muted, false)
}

fn info_row_styled(label: &str, value: &str, muted: bool, mono: bool) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-sm").px();
    let mut value_style = rune::TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    if mono {
        value_style = value_style.mono();
    }
    let label_el = text(label)
        .font(setting_label_style())
        .color(t.color("text-secondary"))
        .shrink()
        .wrap();
    let value_el = text(value)
        .font(value_style)
        .color(t.color(if muted { "text-muted" } else { "text-primary" }))
        .literal_direction()
        .shrink()
        .wrap();
    if stacked_controls() {
        return col()
            .full_width()
            .min_w(0.0)
            .py(5.0)
            .separate(Space::Xxs)
            .child(label_el)
            .child(value_el);
    }
    row()
        .full_width()
        .min_w(0.0)
        .min_h(36.0)
        .py(5.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Md)
        .child(label_el)
        .child(value_el)
}

/// Framed bordered card with header divider matching Solid `.panel` / `.panel-header` / `.panel-body`
/// (`BA83`, e.g. OpenCode binary selector).
pub fn framed_panel(header: El, body: El) -> El {
    let t = tokens(layout::dark());
    Card::secondary()
        .pad_style(CardPadding::None)
        .no_gap()
        .child(
            el().full_width()
                .px(t.space(Space::Md).px())
                .py(t.space(Space::Sm).px())
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
                .child(header),
        )
        .child(el().full_width().pad(Space::Md).child(body))
        .build()
}

/// Bordered diagnostic/explanatory note box matching Solid `.settings-card-message` (`BA85`).
pub fn note_box(message: &str) -> El {
    crate::feedback::note_box(message)
}

pub fn setting_row_with_info(label: &str, info: Option<El>, control: El) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .min_h(36.0)
        .py(5.0)
        .center_y()
        .justify_between()
        .separate(Space::Md)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .separate(Space::Xs)
                .child(text(label).font(setting_label_style()).shrink().wrap())
                .children(info),
        )
        .child(control)
}

const INTEGRATION_SCOPE_PICKER_WIDTH: f32 = 112.0;

/// Wrapping row for an installable integration catalog entry (identity on the left, controls on the right).
#[allow(clippy::too_many_arguments)]
pub fn integration_catalog_row(
    key: String,
    name: &str,
    family_badge: El,
    info: Option<El>,
    docs: Option<El>,
    scope: super::SettingsSelect,
    layers: &mut Vec<El>,
    install: El,
) -> El {
    let scope = super::build_picker(scope.width(INTEGRATION_SCOPE_PICKER_WIDTH), layers);
    let identity = row()
        .flex_wrap()
        .items_center()
        .separate(Space::Xs)
        .grow(1.0)
        .shrink()
        .min_w(160.0)
        .child(
            text(name)
                .text_role(crate::TextRole::Button)
                .literal_direction()
                .wrap()
                .shrink()
                .min_w(0.0),
        )
        .child(el().child(family_badge))
        .children(info)
        .children(docs);
    let controls = row()
        .flex_wrap()
        .items_center()
        .separate(Space::Xs)
        .child(scope)
        .child(install);
    layout::action_row()
        .justify_between()
        .separate(Space::Xs)
        .child(identity)
        .child(controls)
        .key(key)
}
