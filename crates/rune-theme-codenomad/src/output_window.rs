use crate::{
    Space,
    floating_window::{self, FloatingWindow},
    kit,
    layout::{self, Layout},
    window_control,
    window_frame::{HeaderSurface, UtilityHeader, WindowFrame},
};
#[cfg(test)]
use rune::text;
use rune::{El, ScrollSpec, col, el, row};
use std::{cell::RefCell, rc::Rc};

pub struct Position(Rc<RefCell<FloatingWindow>>);

impl Default for Position {
    fn default() -> Self {
        let mut window = FloatingWindow::default();
        window.set_host_bounds([0.0, 0.0, 800.0, 600.0]);
        Self(Rc::new(RefCell::new(window)))
    }
}

pub fn actions() -> El {
    row().items_center().separate(Space::Xs)
}

fn single_line(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for part in value.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn view<S: 'static>(
    key: &'static str,
    title: &str,
    subtitle: Option<&str>,
    close_label: &str,
    return_focus: Option<&str>,
    position: &Position,
    actions: El,
    body: El,
    follow_tail: bool,
    close: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let kit = kit(dark);
    let [w, h] = position.0.borrow().viewport();
    let width = (w - 32.0).clamp(w.min(280.0), 960.0);
    let height = (h * 0.8).min(620.0);
    let [left, top] =
        position
            .0
            .borrow()
            .pin_in([(w - width) / 2.0, (h - height) / 2.0], [w, h], width, 0.0);

    let close_key = format!("{key}-close");
    let return_focus = return_focus.map(str::to_owned);
    let close = Rc::new(move |s: &mut S, tx: &mut rune::Tx| {
        close(s);
        if let Some(target) = &return_focus {
            tx.return_focus(target.clone(), tx.focus_visible());
        }
    });
    let button = window_control::close_button(window_control::CloseKind::Window, close_label, {
        let close = close.clone();
        move |s, tx| close(s, tx)
    })
    .key(close_key.clone());
    let drag_position = position.0.clone();
    let header = floating_window::drag_surface(
        UtilityHeader::new(title)
            .key(format!("{key}-drag"))
            .surface(HeaderSurface::Plain)
            .bottom_divider(true)
            .pad_uniform(Space::Sm)
            .maybe_subtitle(subtitle.map(single_line))
            .action(actions.shrink())
            .close_control(button)
            .build_for(dark),
        move |_: &mut S, gesture, tx| {
            drag_position.borrow_mut().drag(gesture, tx);
        },
    );
    let scroll_body = col()
        // Keyed so the reading position survives each rebuild; streaming output keeps
        // following its end while the reader stays at the bottom.
        .key(format!("{key}-body"))
        .full_width()
        .remaining()
        .scroll(ScrollSpec {
            stick_bottom: follow_tail,
        })
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(body);
    let window = position.0.borrow().track_frame::<S>(
        WindowFrame::new(title)
            .key(key)
            .header(header)
            .child(scroll_body.hover_scrollbar())
            .build_surface_for(dark)
            .absolute(left, top)
            .unmirrored()
            .size(width, height)
            .on_background_press(|_: &mut S, tx: &mut rune::Tx| tx.live_only())
            .on_secondary_press(|_: &mut S, _, tx| tx.live_only())
            .on_mount(move |_: &mut S, tx| tx.focus(close_key.clone(), tx.focus_visible()))
            .on_key(move |s, event, tx| {
                if event.key != rune::Key::Escape
                    || event.mods != rune::Mods::default()
                    || tx.key_repeat()
                {
                    return false;
                }
                close(s, tx);
                true
            }),
    );
    let geometry = position.0.clone();
    el().key(format!("{key}-layer"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_layout_tx(move |_: &mut S, bounds, tx| {
            if geometry.borrow_mut().set_host_bounds(bounds) {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .child(kit.elevate(window, &kit.elevation.overlay))
}

#[cfg(test)]
#[test]
fn diagnostic_window_moves_and_leaves_the_background_interactive() {
    #[derive(Default)]
    struct State {
        open: bool,
        clicks: usize,
        position: Position,
    }

    let mut rt = rune::Runtime::new(
        State {
            open: true,
            ..State::default()
        },
        |s, _| {
            let trigger = layout::button("Background", false, |s: &mut State| s.clicks += 1)
                .key("background");
            let window = s.open.then(|| {
                view(
                    "diagnostics",
                    "Diagnostics",
                    None,
                    "Close",
                    Some("background"),
                    &s.position,
                    el(),
                    text("Output"),
                    false,
                    |s: &mut State| s.open = false,
                )
            });
            rune_kit::root(col().child(trigger), window)
        },
        (1280.0, 700.0),
        rune::Env::new(false, 1.0),
    );
    for _ in 0..3 {
        rt.frame(0.02);
    }
    let (x, y) = rt.find("diagnostics-drag").expect("draggable title bar");
    rt.pointer_down(x, y);
    rt.pointer_move(x + 40.0, y + 40.0);
    rt.frame(0.02);
    rt.pointer_up(x + 40.0, y + 40.0);
    rt.frame(0.02);
    let (moved_x, moved_y) = rt.find("diagnostics-drag").unwrap();
    assert!(
        (moved_x - x - 40.0).abs() < 1.0 && (moved_y - y - 40.0).abs() < 1.0,
        "x={x} y={y} moved_x={moved_x} moved_y={moved_y} pos={:?}",
        rt.state.position.0.borrow().position()
    );

    let (x, y) = rt.find("background").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.clicks, 1);
    assert!(rt.state.open);

    let (x, y) = rt.find("diagnostics-close").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(!rt.state.open);
}

#[cfg(test)]
#[test]
fn diagnostic_window_drags_physically_right_in_rtl_without_teleportation() {
    #[derive(Default)]
    struct State {
        position: Position,
    }

    let mut rt = rune::Runtime::new(
        State::default(),
        |s, _| {
            let window = Some(view(
                "diagnostics",
                "Diagnostics",
                None,
                "Close",
                None,
                &s.position,
                el(),
                text("Output"),
                false,
                |_: &mut State| {},
            ));
            rune_kit::root(col(), window).dir(rune::Direction::Rtl)
        },
        (1280.0, 700.0),
        rune::Env::new(false, 1.0),
    );
    for _ in 0..3 {
        rt.frame(0.02);
    }
    let (x, y) = rt.find("diagnostics-drag").expect("draggable title bar");
    rt.pointer_down(x, y);
    rt.frame(0.02);
    let (down_x, down_y) = rt.find("diagnostics-drag").unwrap();
    assert!(
        (down_x - x).abs() < 1.0 && (down_y - y).abs() < 1.0,
        "RTL pointer_down must not teleport output window: before=({x},{y}) down=({down_x},{down_y})"
    );
    rt.pointer_move(x + 40.0, y + 30.0);
    rt.frame(0.02);
    rt.pointer_up(x + 40.0, y + 30.0);
    rt.frame(0.02);
    let (moved_x, moved_y) = rt.find("diagnostics-drag").unwrap();
    assert!(
        (moved_x - (x + 40.0)).abs() < 1.0 && (moved_y - (y + 30.0)).abs() < 1.0,
        "RTL drag right must move physically right: before=({x},{y}) after=({moved_x},{moved_y})"
    );
}
