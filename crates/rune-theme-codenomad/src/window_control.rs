//! Shared X control for dismissal, clearing and closing.
use crate::{Length, Tokens, icon_button::IconButton, icons::X_MARK, layout, tokens};
use rune::{El, Key, Mods, Tx, row};
use std::rc::Rc;

#[derive(Clone, Copy)]
pub enum CloseKind {
    Window,
    Toolbar,
    CanvasToolbar,
    ProjectTab,
    Clear,
    Dismiss,
}

pub(crate) fn project_tab_close_side(t: &Tokens) -> f32 {
    t.metric("tabCloseGlyph", "width").px() + 2.0 * t.metric("tabClose", "paddingLeft").px()
}

pub fn close_button<S: 'static>(
    kind: CloseKind,
    label: &str,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    close_button_with_disabled(kind, label, false, on_close)
}

pub fn close_button_with_disabled<S: 'static>(
    kind: CloseKind,
    label: &str,
    disabled: bool,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let button = if matches!(kind, CloseKind::CanvasToolbar) {
        let mut builder = IconButton::<S>::danger(&X_MARK, label)
            .profile(crate::icon_button::IconButtonProfile::CanvasToolbar)
            .disabled(disabled);
        if layout::touch_controls() {
            let side = t.length(Length::TouchTarget).px();
            builder = builder.size(side);
        }
        builder.build()
    } else {
        let (width, height) = match kind {
            CloseKind::ProjectTab => {
                let side = project_tab_close_side(t);
                (side, side)
            }
            _ if layout::touch_controls() => {
                let side = t.length(Length::TouchTarget).px();
                (side, side)
            }
            CloseKind::Window => (
                t.metric("windowIcon", "width").px(),
                t.metric("windowIcon", "height").px(),
            ),
            CloseKind::Toolbar | CloseKind::Clear | CloseKind::Dismiss => {
                let side = t.length(Length::ControlSmall).px();
                (side, side)
            }
            CloseKind::CanvasToolbar => unreachable!(),
        };
        let glyph_metric = if matches!(kind, CloseKind::ProjectTab) {
            "tabCloseGlyph"
        } else {
            "windowIconGlyph"
        };
        IconButton::<S>::danger(&X_MARK, label)
            .dimensions(width, height)
            .radius(t.metric("windowIcon", "borderRadius").px())
            .icon_size(t.metric(glyph_metric, "width").px())
            .disabled(disabled)
            .build()
    };
    if disabled {
        return button;
    }

    let on_close = Rc::new(on_close);
    let on_key = on_close.clone();
    button
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_close(s, tx))
        .on_key(move |s, event, tx| {
            // Shift+Enter and repeated Enter work like ordinary window dismissal.
            if event.key == Key::Enter
                && !(event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo)
            {
                on_key(s, tx);
                return true;
            }
            if matches!(&event.key, Key::Text(ch) if ch == " ") && event.mods == Mods::default() {
                if !tx.key_repeat() {
                    on_key(s, tx);
                }
                return true;
            }
            false
        })
}

/// An exact component crop: its CSS control dimensions also define the scene.
pub fn gallery_surface(dark: bool, control: El) -> El {
    row()
        .w_full()
        .h_full()
        .fill(tokens(dark).color("surface-overlay"))
        .child(control)
}
