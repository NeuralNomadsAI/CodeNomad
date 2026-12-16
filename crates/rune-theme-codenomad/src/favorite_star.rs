use crate::{
    icon_button::{ButtonIntent, IconButton, ToggleKind},
    icons::STAR,
    kit, layout,
    shell::icons::STAR_FILLED,
};
use rune::{El, Icon, icon};

fn glyph(active: bool) -> &'static Icon {
    if active { &STAR_FILLED } else { &STAR }
}

pub fn mark(active: bool, size: f32) -> El {
    let c = kit(layout::dark()).c;
    icon(glyph(active), size)
        .color(if active { c.icon_accent } else { c.icon_muted })
        .a11y_hidden()
}

pub fn toggle<S: 'static>(label: &str, active: bool) -> IconButton<S> {
    let button = IconButton::new(
        glyph(active),
        label,
        ButtonIntent::Toggle(ToggleKind::Favorite(active)),
    );
    if active {
        button.fixed_ink(kit(layout::dark()).c.icon_accent)
    } else {
        button
    }
}

pub(crate) fn action<S: 'static>(label: &str) -> IconButton<S> {
    IconButton::action(glyph(false), label)
}
