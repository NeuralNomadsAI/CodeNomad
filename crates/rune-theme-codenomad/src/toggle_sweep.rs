use rune::{El, Phase, Pick, Tx};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

type Point = [f32; 2];

#[derive(Clone, Copy)]
pub enum Timing {
    Live,
    OnRelease,
}

pub struct Sweep<K> {
    owner: Arc<()>,
    gesture: Rc<RefCell<Option<Gesture<K>>>>,
    suppress_click: Rc<Cell<bool>>,
}

struct Gesture<K> {
    group: &'static str,
    start: Point,
    previous: Point,
    value: bool,
    sweeping: bool,
    visited: Vec<K>,
}

struct Target<K> {
    owner: Arc<()>,
    group: &'static str,
    key: K,
    checked: bool,
}

impl<K> Default for Sweep<K> {
    fn default() -> Self {
        Self {
            owner: Arc::new(()),
            gesture: Rc::default(),
            suppress_click: Rc::default(),
        }
    }
}

impl<K: Clone + Eq + Send + Sync + 'static> Sweep<K> {
    pub fn preview(&self, key: &K) -> Option<bool> {
        let gesture = self.gesture.borrow();
        let gesture = gesture.as_ref()?;
        gesture.visited.contains(key).then_some(gesture.value)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn control<S: 'static>(
        &self,
        button: El,
        group: &'static str,
        key: K,
        checked: bool,
        timing: Timing,
        click: impl Fn(&mut S, &mut Tx) + 'static,
        apply: impl Fn(&mut S, Vec<K>, bool, &mut Tx) + 'static,
    ) -> El {
        let target = Target {
            owner: self.owner.clone(),
            group,
            key: key.clone(),
            checked,
        };
        let owner = self.owner.clone();
        let gesture = self.gesture.clone();
        let apply = Rc::new(apply);
        let suppress_click = self.suppress_click.clone();
        let press = suppress_click.clone();
        button
            .data(target)
            // Let vertical touch scrolling win on the first contact of a hybrid device.
            .touch_drag_axis(true)
            .on_press(move |s: &mut S, tx: &mut rune::Tx| {
                if tx.press_point().is_some() && press.replace(false) && !tx.touch_tap() {
                    tx.live_only();
                } else {
                    click(s, tx);
                }
            })
            .on_drag(move |_: &mut S, drag, tx| {
                let point = drag.window_point();
                let mut state = gesture.borrow_mut();
                if drag.phase == Phase::Down {
                    // Rune's transaction hover is absent while a finger drives input.
                    if tx.hovered().is_none() {
                        tx.live_only();
                        return;
                    }
                    suppress_click.set(false);
                    let previous = state.replace(Gesture {
                        group,
                        start: point,
                        previous: point,
                        value: !checked,
                        sweeping: false,
                        visited: Vec::new(),
                    });
                    if previous.is_none_or(|active| active.visited.is_empty()) {
                        tx.live_only();
                    }
                    return;
                }
                let Some(active) = state.as_mut().filter(|active| {
                    active.group == group
                        && (point[0] - drag.dx - active.start[0]).abs() < 0.01
                        && (point[1] - drag.dy - active.start[1]).abs() < 0.01
                }) else {
                    tx.live_only();
                    return;
                };
                if drag.cancelled() {
                    suppress_click.set(false);
                    if state.take().is_none_or(|active| active.visited.is_empty()) {
                        tx.live_only();
                    }
                    return;
                }
                let release = drag.phase == Phase::Up;
                let previous = std::mem::replace(&mut active.previous, point);
                let mut crossed = Vec::new();
                if !active.sweeping {
                    let inside = (0.0..drag.w).contains(&drag.x) && (0.0..drag.h).contains(&drag.y);
                    // Rune still treats motion of up to four points per axis as a click.
                    if inside || drag.dx.abs().max(drag.dy.abs()) <= 4.0 {
                        if release {
                            *state = None;
                        }
                        tx.live_only();
                        return;
                    }
                    active.sweeping = true;
                    crossed.push((key.clone(), checked));
                }
                if release {
                    suppress_click.set(true);
                }
                drop(state);

                let crossed = Rc::new(RefCell::new(crossed));
                let [dx, dy] = [point[0] - previous[0], point[1] - previous[1]];
                let steps = ((dx.hypot(dy) / 6.0).ceil() as usize).clamp(1, 256);
                for step in 1..=steps {
                    let f = step as f32 / steps as f32;
                    let (owner, gesture, crossed, apply) = (
                        owner.clone(),
                        gesture.clone(),
                        crossed.clone(),
                        apply.clone(),
                    );
                    tx.element_at_with(
                        previous[0] + f * dx,
                        previous[1] + f * dy,
                        Pick::new().interactive(true),
                        move |s: &mut S, hit, tx| {
                            let mut crossed = crossed.borrow_mut();
                            if let Some(target) =
                                hit.as_ref().and_then(|hit| hit.data::<Target<K>>())
                                && target.group == group
                                && Arc::ptr_eq(&target.owner, &owner)
                            {
                                crossed.push((target.key.clone(), target.checked));
                            }
                            if step != steps {
                                return;
                            }
                            let mut state = gesture.borrow_mut();
                            let Some(active) = state.as_mut() else {
                                return;
                            };
                            let value = active.value;
                            let mut updates = Vec::new();
                            for (key, checked) in crossed.drain(..) {
                                if checked != value && !active.visited.contains(&key) {
                                    active.visited.push(key.clone());
                                    updates.push(key);
                                }
                            }
                            if release {
                                let finished = state.take().expect("active sweep");
                                if matches!(timing, Timing::OnRelease) {
                                    updates = finished.visited;
                                }
                            }
                            drop(state);
                            if !updates.is_empty() && (release || matches!(timing, Timing::Live)) {
                                apply(s, updates, value, tx);
                            }
                        },
                    );
                }
            })
    }
}

#[cfg(test)]
#[test]
fn returning_to_the_origin_keeps_the_sweep_and_preserves_a_later_click() {
    #[derive(Default)]
    struct State {
        sweep: Sweep<usize>,
        checked: [bool; 4],
    }

    let mut rt = rune::Runtime::new(
        State::default(),
        |s, _| {
            rune::col().children((0..4).map(|key| {
                let button = rune::el()
                    .key(format!("check-{key}"))
                    .size(20.0, 20.0)
                    .role("checkbox")
                    .checked(s.checked[key]);
                s.sweep.control(
                    button,
                    if key == 2 { "other" } else { "column" },
                    key,
                    s.checked[key],
                    Timing::OnRelease,
                    move |s: &mut State, _| s.checked[key] = !s.checked[key],
                    |s: &mut State, keys, on, _| {
                        for key in keys {
                            s.checked[key] = on;
                        }
                    },
                )
            }))
        },
        (120.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("check-0").unwrap();
    let (end_x, end_y) = rt.find("check-3").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_move(end_x, end_y);
    rt.frame(0.02);
    assert_eq!(rt.state.checked, [false; 4]);
    rt.pointer_move(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.checked, [true, true, false, true]);

    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.checked, [false, true, false, true]);

    rt.touch(1, rune::TouchPhase::Started, x, y, 0.1);
    rt.frame(0.02);
    rt.touch(1, rune::TouchPhase::Moved, end_x, end_y, 0.2);
    rt.frame(0.02);
    rt.touch(1, rune::TouchPhase::Ended, end_x, end_y, 0.3);
    rt.frame(0.02);
    assert_eq!(rt.state.checked, [false, true, false, true]);
}
