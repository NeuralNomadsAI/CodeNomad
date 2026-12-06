//! What a panel script names instead of style values.

use rune::{Color, El, Tx};
use rune_kit::SegmentedControl;

use crate::{kit, layout, tokens};

/// A script's one-of-a-few choice (`ui.choice`): the shared segmented control.
pub fn choice<S: 'static>(
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    let choose = std::rc::Rc::new(choose);
    SegmentedControl::new(options, selected)
        .label(label)
        .fit()
        .on_pick(move |s: &mut S, index, tx: &mut Tx| choose(s, index, tx))
        .build(&kit(layout::dark()))
}

/// A script's text field (`ui.field`): the shared text area, `rows` lines high and growing up
/// to twelve. `bind` reaches its `TextEdit` in the application's state; `changed` runs after
/// each edit of the text.
pub fn field<S: 'static>(
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    rows: usize,
    disabled: bool,
    bind: impl for<'a> Fn(&'a mut S) -> &'a mut rune::TextEdit + 'static,
    changed: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    layout::textarea(edit)
        .label(label)
        .placeholder(placeholder)
        .auto_grow(rows, rows.max(12))
        .read_only(disabled)
        .on_edit(bind)
        .on_change(changed)
        .build(&crate::field_kit(layout::dark()))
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
