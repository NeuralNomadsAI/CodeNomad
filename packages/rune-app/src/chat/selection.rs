use crate::{State, strings::t};
use rune::{Cx, El, Tx};
use rune_theme_codenomad::transcript::selection::{self, Action};
use std::rc::Rc;

fn can_insert(s: &State) -> bool {
    s.composer.can_insert_text(s)
        && !s.composer.device.busy()
        && crate::launcher::pending_selection(s).is_none()
}

fn block(text: &str, action: Action) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    match action {
        Action::Quote => {
            let mut out = String::new();
            for line in text.trim_matches('\n').lines() {
                out.push_str(if line.is_empty() { ">" } else { "> " });
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
            out
        }
        Action::Code => {
            let body = text.trim_matches('\n');
            let longest = body.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
            let fence = "`".repeat(3.max(longest + 1));
            format!("{fence}\n{body}\n{fence}\n\n")
        }
        Action::Copy => unreachable!(),
    }
}

fn apply(s: &mut State, action: Action, text: &str, tx: &mut Tx) {
    if text.trim().is_empty() {
        return;
    }
    match action {
        Action::Copy => {
            s.transcript_display.children.cancel_copy();
            tx.copy(text);
        }
        _ if can_insert(s)
            && (s.composer.chat_hooks().insert_literal_block)(s, block(text, action), tx) => {}
        _ => return,
    }
    tx.clear_text_selection();
}

/// Acts on what is selected when the command is picked: a message undone or deleted since takes its
/// selection with it. While the conversation is changing, Rune leaves the undrawn lines of a long
/// diff out of it: the text read when the menu `opened`, if it was whole, is used then, as long as
/// its messages are all still there.
fn pick(
    scope: Rc<()>,
    opened: Option<(String, Vec<String>)>,
) -> impl Fn(&mut State, Action, &mut Tx) {
    move |s, action, tx| {
        let Some(sel) = tx.text_selection().filter(|_| s.current_scope(&scope)) else {
            return;
        };
        let text = match &opened {
            _ if !sel.truncated() => sel.text().to_owned(),
            Some((text, ids)) => {
                let rows = s.transcript_display.messages.visible(&s.messages);
                let from = rows.iter().position(|row| Some(&row.id) == ids.first());
                let kept = from
                    .is_some_and(|at| rows[at..].iter().map(|row| &row.id).take(ids.len()).eq(ids));
                if !kept {
                    return;
                }
                text.clone()
            }
            None => return,
        };
        apply(s, action, &text, tx);
    }
}

/// Resolve the active text selection inside an `El::on_selection_change` handler.
///
/// Workaround for a Rune behaviour added by `anomalyco/rune#10270`: while
/// `prefix_hydration_state_untrusted()` is true, `selection_changes_impl` wraps
/// virtual-list selections in `HeardSelection::Lazy` even without a
/// `virtual_document_copy` provider, leaving `change.selection()` as `None` even
/// though `tx.text_selection()` already holds the mounted/pinned snapshot.
/// Guarding with `virtual_document_selection()` preserves cleared/out-of-element
/// checks; remove once `change.selection()` returns that snapshot.
pub(in crate::chat) fn resolved<'a>(
    change: &'a rune::SelectionChange,
    tx: &'a Tx,
) -> Option<&'a rune::TextSelection> {
    change.selection().or_else(|| {
        change
            .virtual_document_selection()
            .and_then(|_| tx.text_selection())
    })
}

pub(super) fn attach(s: &State, cx: &Cx<State>, history: El, overlays: &mut Vec<El>) -> El {
    let scope = s.input_scope.clone();
    let history = history.on_selection_change(move |s: &mut State, change, tx| {
        if !s.current_scope(&scope) {
            return;
        }
        let settled = !change.dragging()
            && resolved(change, tx)
                .is_some_and(|sel| !sel.truncated() && !sel.text().trim().is_empty());
        if settled {
            s.transcript_display.selection_scope = Rc::downgrade(&scope);
        } else if s.transcript_display.selection_scope.upgrade().is_some() {
            s.transcript_display.selection_scope = Default::default();
        } else {
            tx.live_only();
        }
    });
    if !s
        .transcript_display
        .selection_scope
        .ptr_eq(&Rc::downgrade(&s.input_scope))
    {
        return history;
    }
    let boxes = cx.selection_rects();
    if cx.touch_controls() {
        if let (Some(host), Some(view)) = (
            cx.window_layout(crate::timeline::search::HOST),
            cx.window_layout("history"),
        ) {
            overlays.extend(selection::touch_bar(
                actions(s),
                host,
                view,
                &boxes,
                pick(s.input_scope.clone(), None),
            ));
        }
        return history;
    }
    s.transcript_display.selection_boxes.replace(boxes);
    let look = rune_theme_codenomad::layout::popup_menu_look();
    let locale = crate::strings::locale();
    let scope = s.input_scope.clone();
    history.on_secondary_press(move |s: &mut State, point, tx| {
        if s.current_scope(&scope) {
            open_menu(s, (point.x, point.y), locale, &look, tx);
        }
    })
}

fn actions(s: &State) -> selection::Actions {
    let insert = can_insert(s);
    [
        (Action::Quote, t("messageSection.quote.addAsQuote"), insert),
        (Action::Code, t("messageSection.quote.addAsCode"), insert),
        (Action::Copy, t("messageSection.quote.copy"), true),
    ]
}

pub(super) fn open_menu(
    s: &State,
    (x, y): (f32, f32),
    locale: &'static str,
    look: &rune_theme_codenomad::layout::PopupMenuLook,
    tx: &mut Tx,
) -> bool {
    if !s
        .transcript_display
        .selection_scope
        .ptr_eq(&Rc::downgrade(&s.input_scope))
        || (!tx.by_keys()
            && !s
                .transcript_display
                .selection_boxes
                .borrow()
                .iter()
                .any(|r| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]))
    {
        return false;
    }
    let Some(sel) = tx.text_selection() else {
        return false;
    };
    // The press itself can leave a long diff's selection partial: no text is kept from it then.
    let opened = (!sel.truncated()).then(|| {
        let rows = s.transcript_display.messages.visible(&s.messages);
        let ids = rows.iter().map(|row| row.id.clone()).collect();
        (sel.text().to_owned(), ids)
    });
    selection::menu(
        crate::strings::with_locale(locale, || actions(s)),
        (x, y),
        look.clone(),
        tx,
        pick(s.input_scope.clone(), opened),
    );
    true
}
