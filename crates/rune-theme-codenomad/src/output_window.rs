use crate::{
    Space, TextRole, kit,
    layout::{self, Layout},
    tokens, window_control,
};
use rune::{El, Phase, ScrollSpec, col, el, row, text};
use std::{cell::Cell, rc::Rc};

type Point = [f32; 2];

#[derive(Default)]
pub struct Position(Rc<Geometry>);

struct Geometry {
    viewport: Cell<Point>,
    position: Cell<Option<Point>>,
    drag: Cell<Option<DragOrigin>>,
}

#[derive(Clone, Copy)]
struct DragOrigin {
    placed: Point,
    saved: Option<Point>,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            viewport: Cell::new([800.0, 600.0]),
            position: Cell::default(),
            drag: Cell::default(),
        }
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
    let t = tokens(dark);
    let kit = kit(dark);
    let [w, h] = position.0.viewport.get();
    let width = (w - 32.0).clamp(w.min(280.0), 960.0);
    let height = (h * 0.8).min(620.0);
    let [left, top] = position
        .0
        .position
        .get()
        .unwrap_or([(w - width) / 2.0, (h - height) / 2.0]);
    let left = left.clamp(0.0, (w - width).max(0.0));
    let top = top.clamp(0.0, (h - height).max(0.0));

    let mut heading = col().grow(1.0).min_w(0.0).child(
        text(title)
            .text_role(TextRole::Title)
            .role("heading")
            .truncate(),
    );
    if let Some(subtitle) = subtitle {
        heading = heading.child(
            text(single_line(subtitle))
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .literal_direction()
                .truncate(),
        );
    }

    let close_key = format!("{key}-close");
    let return_focus = return_focus.map(str::to_owned);
    let close = Rc::new(move |s: &mut S, tx: &mut rune::Tx| {
        close(s);
        if let Some(target) = &return_focus {
            tx.return_focus(target.clone(), tx.focus_visible());
        }
    });
    let (cw, ch) = if layout::touch_controls() {
        let side = t.length(crate::Length::TouchTarget).px();
        (side, side)
    } else {
        (
            t.metric("windowIcon", "width").px(),
            t.metric("windowIcon", "height").px(),
        )
    };
    let button = crate::icon_button::IconButton::action(&window_control::CLOSE, close_label)
        .key(close_key.clone())
        .dimensions(cw, ch)
        .icon_size(t.metric("windowIconGlyph", "width").px())
        .radius(t.metric("windowIcon", "borderRadius").px())
        .activate_on_space(false)
        .on_press_rc(close.clone())
        .build_for(dark);
    let drag_position = position.0.clone();
    let header = row()
        .key(format!("{key}-drag"))
        .full_width()
        .center_y()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .cursor(rune::Cursor::Grab)
        .preserve_focus_on_press(true)
        .touch_drags_at_once()
        .on_drag(move |_: &mut S, drag, tx| match drag.phase {
            Phase::Down => {
                drag_position.drag.set(Some(DragOrigin {
                    placed: [left, top],
                    saved: drag_position.position.get(),
                }));
                tx.live_only();
            }
            Phase::Move | Phase::Up => {
                let Some(DragOrigin {
                    placed: [x, y],
                    saved,
                }) = drag_position.drag.get()
                else {
                    tx.live_only();
                    return;
                };
                if drag.phase == Phase::Up {
                    drag_position.drag.set(None);
                }
                let next = if drag.cancelled() || (drag.dx == 0.0 && drag.dy == 0.0) {
                    saved
                } else {
                    Some([x + drag.dx, y + drag.dy])
                };
                if drag_position.position.replace(next) == next {
                    tx.live_only();
                } else {
                    tx.instant();
                }
            }
        })
        .child(heading)
        .child(actions.shrink())
        .child(button);
    let window = col()
        .key(key)
        .absolute(left, top)
        .unmirrored()
        .size(width, height)
        .role("dialog")
        .label(title)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .on_background_press_tx(|_: &mut S, tx| tx.live_only())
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
        })
        .child(header)
        .child(
            // Keyed so the reading position survives each rebuild; streaming output keeps
            // following its end while the reader stays at the bottom.
            col()
                .key(format!("{key}-body"))
                .full_width()
                .remaining()
                .scroll(ScrollSpec {
                    stick_bottom: follow_tail,
                })
                .pad(Space::Md)
                .separate(Space::Sm)
                .child(body),
        );
    let geometry = position.0.clone();
    el().key(format!("{key}-layer"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_layout_tx(move |_: &mut S, [_, _, w, h], tx| {
            if geometry.viewport.replace([w, h]) == [w, h] {
                tx.live_only();
            } else {
                tx.instant();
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
        rt.state.position.0.position.get()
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
