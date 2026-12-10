//! Offscreen fixture frame; the popup remains the public shared component.
use crate::{action_menu::MenuTrigger, layout, tokens};
use rune::El;

pub fn trigger(label: &str) -> MenuTrigger {
    let t = tokens(layout::dark());
    MenuTrigger::compact(label)
        .dimensions(
            t.metric("fileRowAction", "minWidth").px(),
            t.metric("fileRowAction", "minHeight").px(),
        )
        .icon_size(t.metric("fileRowActionGlyph", "width").px())
        .radius(t.metric("actionMenu", "borderRadius").px())
        .no_motion()
}
pub fn surface(trigger: El, layers: Vec<El>) -> El {
    rune_kit::root(
        rune::col()
            .w_full()
            .h_full()
            .fill(tokens(layout::dark()).color("surface-canvas"))
            .child(trigger.absolute(296.0, 24.0)),
        layers,
    )
}
pub fn dialog(button: El) -> El {
    rune::col()
        .absolute(150.0, 150.0)
        .padding(tokens(layout::dark()).space(crate::Space::Md).px())
        .fill(tokens(layout::dark()).color("surface-overlay"))
        .child(button)
}
