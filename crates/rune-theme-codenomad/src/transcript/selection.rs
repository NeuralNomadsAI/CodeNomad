use crate::{Length, Space, kit, layout, tokens};
use rune::{El, PopupItem, PopupMenu, Tx, row};
use std::rc::Rc;

#[derive(Clone, Copy)]
pub enum Action {
    Quote,
    Code,
    Copy,
}

impl Action {
    fn key(self) -> &'static str {
        match self {
            Self::Quote => "selection-quote",
            Self::Code => "selection-code",
            Self::Copy => "selection-copy",
        }
    }
}

pub type Actions = [(Action, &'static str, bool); 3];

pub fn menu<S: 'static>(
    actions: Actions,
    point: (f32, f32),
    look: layout::PopupMenuLook,
    tx: &mut Tx,
    pick: impl FnOnce(&mut S, Action, &mut Tx) + 'static,
) {
    let mut menu = PopupMenu::new().style(look.into_style());
    for (action, label, enabled) in actions {
        menu = menu.item(PopupItem::new(action.key(), label).enabled(enabled));
    }
    tx.popup_menu(menu, point, move |s, id, tx| {
        if let Some((action, _, _)) = actions
            .into_iter()
            .find(|(action, _, enabled)| *enabled && Some(action.key()) == id)
        {
            pick(s, action, tx);
        }
    });
}

/// Keep the commands on the opposite edge of the selection so handles remain usable.
pub fn touch_bar<S: 'static>(
    actions: Actions,
    host: [f32; 4],
    history: [f32; 4],
    selection: &[[f32; 4]],
    pick: impl Fn(&mut S, Action, &mut Tx) + 'static,
) -> Option<El> {
    let [x, y, w, h] = history;
    let top = y.max(host[1]);
    let bottom = (y + h).min(host[1] + host[3]);
    let first = selection
        .iter()
        .find(|r| r[1] < bottom && r[1] + r[3] > top)?;
    let t = tokens(layout::dark());
    let k = kit(layout::dark());
    let gap = t.space(Space::Xs).px();
    let above = first[1] > (top + bottom) / 2.0;
    let pick = Rc::new(pick);
    let controls = row()
        .key("selection-actions")
        .unmirrored()
        .pin(
            Some(x - host[0] + gap),
            above.then_some(top - host[1] + gap),
            Some((host[0] + host[2] - x - w).max(0.0) + gap),
            (!above).then_some(host[1] + host[3] - bottom + gap),
        )
        .center()
        .flex_wrap()
        .gap(gap)
        .padding(gap)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .keeps_text_selection()
        .children(actions.map(|(action, label, enabled)| {
            let pick = pick.clone();
            layout::button_tx(label, !enabled, move |s: &mut S, tx| pick(s, action, tx))
                .key(action.key())
                .min_h(t.length(Length::TouchTarget).px())
                .keeps_text_selection()
        }));
    Some(k.elevate(controls, &k.elevation.floating).raise())
}
