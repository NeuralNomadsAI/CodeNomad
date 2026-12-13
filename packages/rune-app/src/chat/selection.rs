use crate::{State, composer, strings::t};
use rune::{Cx, El, Tx};
use rune_theme_codenomad::transcript::selection::{self, Action};
use std::rc::Rc;

fn can_insert(s: &State) -> bool {
    composer::can_insert_text(s)
        && !s.composer.device.busy()
        && crate::launcher::pending_selection(s).is_none()
}

fn block(text: &str, action: Action) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    match action {
        Action::Quote => {
            let mut out = String::new();
            for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
                out.push_str("> ");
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
        _ if can_insert(s) => composer::literal::insert_block(s, block(text, action), tx),
        _ => return,
    }
    tx.clear_text_selection();
}

pub(super) fn attach(s: &State, cx: &Cx<State>, history: El, overlays: &mut Vec<El>) -> El {
    let scope = s.input_scope.clone();
    let history = history.on_selection_change(move |s: &mut State, change, tx| {
        if !s.current_scope(&scope) {
            return;
        }
        let settled = !change.dragging()
            && change
                .selection()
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
    let insert = can_insert(s);
    let actions = [
        (Action::Quote, t("messageSection.quote.addAsQuote"), insert),
        (Action::Code, t("messageSection.quote.addAsCode"), insert),
        (Action::Copy, t("messageSection.quote.copy"), true),
    ];
    let scope = s.input_scope.clone();
    let boxes = cx.selection_rects();
    if cx.touch_controls() {
        if let (Some(host), Some(view)) = (
            cx.window_layout(crate::timeline::search::HOST),
            cx.window_layout("history"),
        ) {
            overlays.extend(selection::touch_bar(
                actions,
                host,
                view,
                &boxes,
                move |s: &mut State, action, tx| {
                    if s.current_scope(&scope)
                        && let Some(sel) = tx.text_selection().filter(|sel| !sel.truncated())
                    {
                        apply(s, action, &sel.text().to_owned(), tx);
                    }
                },
            ));
        }
        return history;
    }
    let look = rune_theme_codenomad::layout::popup_menu_look();
    history.on_secondary_press(move |s: &mut State, point, tx| {
        if !s.current_scope(&scope)
            || !boxes.iter().any(|r| {
                point.x >= r[0]
                    && point.x <= r[0] + r[2]
                    && point.y >= r[1]
                    && point.y <= r[1] + r[3]
            })
        {
            return;
        }
        let Some(sel) = tx.text_selection().filter(|sel| !sel.truncated()) else {
            return;
        };
        let text = sel.text().to_owned();
        let scope = scope.clone();
        selection::menu(
            actions,
            (point.x, point.y),
            look.clone(),
            tx,
            move |s: &mut State, action, tx| {
                if s.current_scope(&scope) {
                    apply(s, action, &text, tx);
                }
            },
        );
    })
}
