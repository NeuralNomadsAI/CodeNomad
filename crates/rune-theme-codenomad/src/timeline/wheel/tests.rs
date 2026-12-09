use super::*;
use crate::timeline::{VIEWPORT, scroll_rail_to};
use rune::{Env, GesturePhase, Runtime, ScrollSpec, WheelEvent};
use std::{cell::Cell, rc::Rc};

#[test]
fn rail_wheel_override_preserves_same_frame_gestures_and_releases_next_gesture() {
    struct State {
        scroll: Rc<Cell<(Option<f32>, RailWheelOverride, rune::ScrollPos, bool)>>,
    }
    let scroll = Rc::new(Cell::new((
        None,
        RailWheelOverride::default(),
        rune::ScrollPos::default(),
        false,
    )));
    let view_fn = |s: &State, _cx: &mut rune::Cx<State>| {
        let wheel_scroll = s.scroll.clone();
        let offset_scroll = s.scroll.clone();
        let rail = rune::col()
            .key(VIEWPORT)
            .w(40.0)
            .h(120.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(rune::el().w(40.0).h(800.0))
            .on_wheel(move |_s: &mut State, event, tx| {
                let (mut prog, mut wheel, at, _) = wheel_scroll.get();
                let taken = wheel.apply(&mut prog, at, event, tx);
                wheel_scroll.set((prog, wheel, at, taken));
                taken
            })
            .on_scroll_offset(move |at| {
                let (prog, mut wheel, _, taken) = offset_scroll.get();
                wheel.clear_frame();
                offset_scroll.set((prog, wheel, at, taken));
            });
        rune::col().w(40.0).h(120.0).child(rail)
    };
    let mut rt = Runtime::new(
        State {
            scroll: scroll.clone(),
        },
        view_fn,
        (40.0, 120.0),
        Env::new(false, 1.0),
    );
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt.update(|_, tx| scroll_rail_to(300.0, tx));
    rt.frame(0.016);
    assert!((scroll.get().2.offset[1] - 300.0).abs() <= 0.5);

    // Colliding phased gesture: verify ownership & taken=true BEFORE Ended arrives.
    rt.update(|s, tx| {
        let (_, wheel, at, _) = s.scroll.get();
        scroll_rail_to(500.0, tx);
        s.scroll.set((Some(500.0), wheel, at, false));
    });
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Began),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 80.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert!(
        (scroll.get().2.offset[1] - 220.0).abs() <= 1.0 && scroll.get().3,
        "phased delta must override reveal on the colliding frame: {:?}",
        scroll.get().2
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Ended),
    );
    rt.frame(0.016);
    assert!(
        !scroll.get().3,
        "post-commit Ended must release RailWheelOverride back to Rune"
    );

    // Next gesture scrolls natively via Rune without RailWheelOverride taking ownership.
    rt.frame(0.06);
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Began),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 30.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert!(
        (scroll.get().2.offset[1] - 190.0).abs() <= 1.0 && !scroll.get().3,
        "subsequent gesture must scroll natively via Rune: {:?}",
        scroll.get().2
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Ended),
    );
    rt.frame(0.016);
    rt.frame(0.06);

    // Same-frame momentum-chained follow-up: an intercepted gesture ends and a chained
    // gesture begins + moves in the SAME frame while the first jump is still pending;
    // both deltas must combine on the pending jump.
    rt.update(|s, tx| {
        let (_, wheel, at, _) = s.scroll.get();
        scroll_rail_to(500.0, tx);
        s.scroll.set((Some(500.0), wheel, at, false));
    });
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Began),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 40.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Moved),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Ended),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Began),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 25.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert!(
        (scroll.get().2.offset[1] - 125.0).abs() <= 1.0 && scroll.get().3,
        "same-frame follow-up must accumulate on pending jump instead of being overwritten: {:?}",
        scroll.get().2
    );
    // Next-frame gesture scrolls natively via Rune.
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Ended),
    );
    rt.frame(0.016);
    rt.wheel_event(
        WheelEvent::new(0.0, 0.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Began),
    );
    rt.wheel_event(
        WheelEvent::new(0.0, 20.0)
            .at(20.0, 60.0)
            .phase(GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert!(
        (scroll.get().2.offset[1] - 105.0).abs() <= 1.0 && !scroll.get().3,
        "next-frame gesture must scroll natively: {:?}",
        scroll.get().2
    );
}

#[test]
fn rail_wheel_override_clamps_same_frame_reversals_and_releases_outside_to_sibling() {
    let mut at = rune::ScrollPos::default();
    at.offset = [0.0, 20.0];
    at.max = [0.0, 680.0];
    at.viewport = [40.0, 80.0];
    at.drawn = [40.0, 120.0];
    let mut tx = rune::Tx::default();

    // 1. Clamp-then-reverse in the same frame clamps each delta before applying the next.
    let mut wheel = RailWheelOverride::default();
    let mut prog = Some(500.0);
    assert!(wheel.apply(
        &mut prog,
        at,
        WheelEvent::new(0.0, 50.0).phase(GesturePhase::Moved),
        &mut tx,
    ));
    assert_eq!(wheel.target, Some(0.0));
    assert!(wheel.apply(
        &mut prog,
        at,
        WheelEvent::new(0.0, -15.0).phase(GesturePhase::Moved),
        &mut tx,
    ));
    assert_eq!(wheel.target, Some(15.0));

    // 2. contains_point uses presented drawn geometry (falling back to viewport).
    assert!(RailWheelOverride::contains_point(at, 20.0, 100.0));
    assert!(!RailWheelOverride::contains_point(at, -10.0, 60.0));

    // 3. Drifting outside an owned rail burst releases wheel ownership to the live sibling under
    //    the pointer via `Tx::release_wheel_owner`.
    struct PaneState {
        rail: Rc<Cell<(Option<f32>, RailWheelOverride, rune::ScrollPos, bool)>>,
        sibling: Rc<Cell<rune::ScrollPos>>,
    }
    let rail_state = Rc::new(Cell::new((
        None,
        RailWheelOverride::default(),
        rune::ScrollPos::default(),
        false,
    )));
    let sibling_state = Rc::new(Cell::new(rune::ScrollPos::default()));
    let view = |s: &PaneState, _cx: &mut rune::Cx<PaneState>| {
        let wheel_rail = s.rail.clone();
        let offset_rail = s.rail.clone();
        let offset_sib = s.sibling.clone();
        rune::row()
            .w(240.0)
            .h(120.0)
            .child(
                rune::col()
                    .key("transcript")
                    .w(200.0)
                    .h(120.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .on_scroll_offset(move |pos| offset_sib.set(pos))
                    .child(rune::el().w(200.0).h(800.0)),
            )
            .child(
                rune::col()
                    .key(VIEWPORT)
                    .w(40.0)
                    .h(120.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .on_wheel(move |_s: &mut PaneState, event, tx| {
                        let (mut prog, mut wheel, pos, _) = wheel_rail.get();
                        let taken = wheel.apply_claiming(&mut prog, pos, event, tx);
                        wheel_rail.set((prog, wheel, pos, taken));
                        taken
                    })
                    .on_scroll_offset(move |pos| {
                        let (prog, mut wheel, _, taken) = offset_rail.get();
                        wheel.clear_frame();
                        offset_rail.set((prog, wheel, pos, taken));
                    })
                    .child(rune::el().w(40.0).h(800.0)),
            )
    };
    let mut rt = Runtime::new(
        PaneState {
            rail: rail_state.clone(),
            sibling: sibling_state.clone(),
        },
        view,
        (240.0, 120.0),
        Env::new(false, 1.0),
    );
    rt.set_wheel_glide(false);
    rt.set_trackpad_momentum(false);
    rt.frame(0.0);
    // Claim gesture on the rail, then drift onto the sibling transcript in the same gesture.
    rt.wheel_event(
        WheelEvent::new(0.0, -30.0)
            .at(220.0, 60.0)
            .phase(GesturePhase::Began)
            .precise(true),
    );
    rt.frame(0.016);
    assert!((rail_state.get().2.offset[1] - 30.0).abs() <= 1.0 && rail_state.get().3);
    rt.wheel_event(
        WheelEvent::new(0.0, -45.0)
            .at(100.0, 60.0)
            .phase(GesturePhase::Moved)
            .precise(true),
    );
    rt.frame(0.016);
    assert!(
        (sibling_state.get().offset[1] - 45.0).abs() <= 1.0
            && (rail_state.get().2.offset[1] - 30.0).abs() <= 1.0
            && !rail_state.get().3,
        "drifting outside rail must release wheel owner to sibling transcript: rail={:?}, sib={:?}",
        rail_state.get().2,
        sibling_state.get()
    );
}
