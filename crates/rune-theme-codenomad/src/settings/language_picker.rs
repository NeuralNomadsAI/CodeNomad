use super::{LANGUAGE_PICKER_WIDTH, icons};
use crate::{
    Length, layout,
    select::{Select, SelectOption},
    tokens,
};
use rune::El;

/// Centered language dropdown matching Solid `LocaleSelector`: `[Languages icon  Centered Label  Chevron]`.
#[allow(clippy::too_many_arguments)]
pub fn build_language_picker<S: 'static>(
    key: &str,
    label: &str,
    options: &[&str],
    current: Option<&str>,
    open: bool,
    disabled: bool,
    layers: &mut Vec<El>,
    on_toggle: impl Fn(&mut S) + Clone + 'static,
    on_close: impl Fn(&mut S) + Clone + 'static,
    on_choose: impl Fn(&mut S, &'static str) + Clone + 'static,
) -> El {
    build_language_picker_in(
        key, label, options, current, open, disabled, layers, None, on_toggle, on_close, on_choose,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_language_picker_in<S: 'static>(
    key: &str,
    label: &str,
    options: &[&str],
    current: Option<&str>,
    open: bool,
    disabled: bool,
    layers: &mut Vec<El>,
    anchor_bounds: Option<&str>,
    on_toggle: impl Fn(&mut S) + Clone + 'static,
    on_close: impl Fn(&mut S) + Clone + 'static,
    on_choose: impl Fn(&mut S, &'static str) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let label_font = rune::TextStyle::new(14.0, t.number("font-weight-regular").px()).lh(20.0);
    let items: Vec<SelectOption> = options
        .iter()
        .enumerate()
        .map(|(index, &option)| {
            SelectOption::new(option, option).key(format!("{key}-option-{index}"))
        })
        .collect();
    Select::options(key, items)
        .label(label)
        .popover_key(format!("{key}-popover"))
        .list_key(format!("{key}-list"))
        .leading(
            rune::icon(&icons::LANGUAGES, 16.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .centered(true)
        .width(LANGUAGE_PICKER_WIDTH)
        .height(t.length(Length::Selector).px())
        .menu_width(LANGUAGE_PICKER_WIDTH)
        .row_height(32.0)
        .trigger_font(label_font)
        .current(current)
        .open(open)
        .disabled(disabled)
        .anchor_bounds(anchor_bounds)
        .on_toggle(on_toggle)
        .on_close(on_close)
        .on_choose(move |s: &mut S, chosen, _| {
            if let Some(name) = crate::catalogue::LANGUAGE_NAMES
                .iter()
                .map(|(_, name)| *name)
                .find(|name| *name == chosen)
            {
                on_choose(s, name);
            }
        })
        .build(layers)
}
