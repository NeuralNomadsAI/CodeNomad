use super::*;
use crate::transport::{
    Command,
    HistoryEdge::{After, Before},
};

fn plain_assistant(id: &str, text: &str) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": id,
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [{ "type": "text", "text": text }]
    }))
    .unwrap()
    .into()
}

fn plain_user(id: &str, text: &str) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": id,
        "type": "user",
        "text": text
    }))
    .unwrap()
    .into()
}

fn history_window_messages() -> Vec<crate::history::Row> {
    let mut rows: Vec<crate::history::Row> = (22..220)
        .map(|i| plain_assistant(&format!("message-{i:05}"), &format!("Fixture passage {i}")))
        .collect();
    rows.push(plain_user("message-00223", "Existing project history"));
    rows.push(plain_assistant("message-00224", "Existing answer"));
    rows
}

fn history_window_with_tall_head() -> Vec<crate::history::Row> {
    let tall = "Remeasured earlier passage expanding above the viewport.\n\n".repeat(6);
    let mut rows: Vec<crate::history::Row> = (0..180)
        .map(|i| plain_assistant(&format!("tall-{i:05}"), &tall))
        .collect();
    for i in 180..200 {
        rows.push(plain_assistant(
            &format!("short-{i:05}"),
            &format!("Short tail {i}"),
        ));
    }
    rows
}

fn history_window_with_short_head() -> Vec<crate::history::Row> {
    let tall = "Tall tail passage raising the virtual list row height estimate.\n\n".repeat(6);
    let mut rows: Vec<crate::history::Row> = (0..180)
        .map(|i| plain_assistant(&format!("short-{i:05}"), &format!("Short head {i}")))
        .collect();
    for i in 180..200 {
        rows.push(plain_assistant(&format!("tall-{i:05}"), &tall));
    }
    rows
}

fn history_window_with_tall_tail() -> Vec<crate::history::Row> {
    let tall = "Remeasured later passage expanding toward the bottom edge.\n\n".repeat(6);
    let mut rows: Vec<crate::history::Row> = (0..20)
        .map(|i| plain_assistant(&format!("short-{i:05}"), &format!("Short head {i}")))
        .collect();
    for i in 20..200 {
        rows.push(plain_assistant(&format!("tall-{i:05}"), &tall));
    }
    rows
}

fn history_window_with_short_tail() -> Vec<crate::history::Row> {
    let tall = "Tall head passage raising the virtual list row height estimate.\n\n".repeat(6);
    let mut rows: Vec<crate::history::Row> = (0..20)
        .map(|i| plain_assistant(&format!("tall-{i:05}"), &tall))
        .collect();
    for i in 20..200 {
        rows.push(plain_assistant(
            &format!("short-{i:05}"),
            &format!("Short tail {i}"),
        ));
    }
    rows
}

fn drain_page_commands(
    commands: &codenomad_client::Receiver<Command>,
) -> Vec<crate::transport::HistoryEdge> {
    let mut requested = Vec::new();
    while let Ok(cmd) = commands.try_recv() {
        if let Command::Page(edge, _) = cmd {
            requested.push(edge);
        }
    }
    requested
}

#[test]
fn continuous_notched_wheel_burst_to_top_edge_requests_before() {
    for (label, rows) in [
        ("fixture-rows", history_window_messages()),
        ("tall-head-rows", history_window_with_tall_head()),
        ("short-head-rows", history_window_with_short_head()),
    ] {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.messages = rows;
        s.can_older = true;
        let (out, commands) = bounded(8);
        s.commands = Some(out);
        owner(&mut s).width = 900.0;
        let mut rt = Runtime::new(s, view, (900.0, 650.0), Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        settle(&mut rt);

        let hist = rt.presented("history").expect("history presented").0;
        let (hx, hy) = (hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0);
        let start_pos = owner(&mut rt.state).scroll.get().viewport;
        assert!(
            start_pos.max[1] > 500.0 && start_pos.offset[1] >= start_pos.max[1] - 2.0,
            "{label}: precondition at bottom failed: offset={}, max={}",
            start_pos.offset[1],
            start_pos.max[1]
        );

        // Continuous notched mouse wheel burst (< 100 ms WHEEL_IDLE between notches).
        rt.wheel_event(rune::WheelEvent::new(0.0, 100000.0).at(hx, hy).notch(true));
        let mut at_edge_notches = 0;
        for _ in 0..160 {
            for _ in 0..3 {
                rt.frame(0.016);
            }
            let pos = owner(&mut rt.state).scroll.get().viewport;
            if pos.offset[1] <= 0.5 {
                at_edge_notches += 1;
            }
            rt.wheel_event(rune::WheelEvent::new(0.0, 150.0).at(hx, hy).notch(true));
            if at_edge_notches >= 4 {
                break;
            }
        }
        settle(&mut rt);

        let end_pos = owner(&mut rt.state).scroll.get().viewport;
        let requested = drain_page_commands(&commands);
        assert!(
            end_pos.offset[1] <= 0.5,
            "{label}: burst must reach top edge: offset={}, max={}",
            end_pos.offset[1],
            end_pos.max[1]
        );
        assert_eq!(
            requested,
            vec![Before],
            "{label}: continuous upward wheel burst reaching top edge must request Before once (offset={}, max={}, paging={})",
            end_pos.offset[1],
            end_pos.max[1],
            rt.state.paging
        );

        // Installing the loaded page filling the screen must not start a pagination loop.
        rt.update(|s, tx| {
            let mut prepended: Vec<crate::history::Row> = (0..30)
                .map(|i| plain_assistant(&format!("older-{i:05}"), &format!("Older passage {i}")))
                .collect();
            prepended.append(&mut s.messages);
            s.messages = prepended;
            s.paging = false;
            s.can_older = true;
            tx.instant();
            tx.scroll_to_instant("history", 0.0, 1200.0);
        });
        settle(&mut rt);
        assert_eq!(
            drain_page_commands(&commands),
            Vec::new(),
            "{label}: installing loaded older page must not trigger another page request"
        );
    }
}

#[test]
fn continuous_notched_wheel_burst_to_bottom_edge_requests_after() {
    for (label, rows) in [
        ("fixture-rows", history_window_messages()),
        ("tall-tail-rows", history_window_with_tall_tail()),
        ("short-tail-rows", history_window_with_short_tail()),
    ] {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.messages = rows;
        s.history_detached = true;
        let (reader, _lane) = crate::chat::reader::Reader::fixture_open();
        s.reader = Some(reader);
        let (out, commands) = bounded(8);
        s.commands = Some(out);
        owner(&mut s).width = 900.0;
        let mut rt = Runtime::new(s, view, (900.0, 650.0), Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        rt.frame(0.016);
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_to_instant("history", 0.0, 0.0);
        });
        settle(&mut rt);
        let _ = drain_page_commands(&commands);

        let hist = rt.presented("history").expect("history presented").0;
        let (hx, hy) = (hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0);
        let start_pos = owner(&mut rt.state).scroll.get().viewport;
        assert!(
            start_pos.max[1] > 500.0 && start_pos.offset[1] <= 0.5,
            "{label}: precondition at top failed: offset={}, max={}",
            start_pos.offset[1],
            start_pos.max[1]
        );

        rt.wheel_event(rune::WheelEvent::new(0.0, -100000.0).at(hx, hy).notch(true));
        let mut at_edge_notches = 0;
        for _ in 0..80 {
            for _ in 0..3 {
                rt.frame(0.016);
            }
            let pos = owner(&mut rt.state).scroll.get().viewport;
            if pos.offset[1] >= pos.max[1] - 0.5 {
                at_edge_notches += 1;
            }
            rt.wheel_event(rune::WheelEvent::new(0.0, -150.0).at(hx, hy).notch(true));
            if at_edge_notches >= 4 {
                break;
            }
        }
        settle(&mut rt);

        let end_pos = owner(&mut rt.state).scroll.get().viewport;
        let requested = drain_page_commands(&commands);
        assert!(
            end_pos.offset[1] >= end_pos.max[1] - 0.5,
            "{label}: burst must reach bottom edge: offset={}, max={}",
            end_pos.offset[1],
            end_pos.max[1]
        );
        assert_eq!(
            requested,
            vec![After],
            "{label}: continuous downward wheel burst reaching bottom edge must request After once (offset={}, max={}, paging={})",
            end_pos.offset[1],
            end_pos.max[1],
            rt.state.paging
        );

        // Installing the loaded newer page filling the screen must not start a pagination loop.
        rt.update(|s, tx| {
            for i in 0..30 {
                s.messages.push(plain_assistant(
                    &format!("newer-{i:05}"),
                    &format!("Newer passage {i}"),
                ));
            }
            s.paging = false;
            s.history_detached = true;
            tx.instant();
            tx.scroll_to_instant("history", 0.0, end_pos.offset[1]);
        });
        settle(&mut rt);
        assert_eq!(
            drain_page_commands(&commands),
            Vec::new(),
            "{label}: installing loaded newer page must not trigger another page request"
        );
    }
}

#[test]
fn edge_paging_ignores_programmatic_momentum_and_edge_return_even_on_instant_frames() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = history_window_messages();
    s.can_older = true;
    s.history_detached = true;
    let (reader, _lane) = crate::chat::reader::Reader::fixture_open();
    s.reader = Some(reader);
    let (out, commands) = bounded(8);
    s.commands = Some(out);
    owner(&mut s).width = 900.0;
    let mut rt = Runtime::new(s, view, (900.0, 650.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);
    let _ = drain_page_commands(&commands);

    // 1. Programmatic jump straight to top edge must never request Before.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_instant("history", 0.0, 0.0);
    });
    settle(&mut rt);
    assert_eq!(
        drain_page_commands(&commands),
        Vec::new(),
        "programmatic scroll to top edge must not request Before"
    );

    // 2. Inward wheel from top edge must not request Before.
    let hist = rt.presented("history").expect("history presented").0;
    let (hx, hy) = (hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, -80.0).at(hx, hy).notch(true));
    settle(&mut rt);
    assert_eq!(
        drain_page_commands(&commands),
        Vec::new(),
        "inward downward wheel from top edge must not request a page"
    );

    // 3. Momentum reaching top edge while tx.instant() runs must not request Before.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_instant("history", 0.0, 12.0);
    });
    settle(&mut rt);
    let mut mom = rune::WheelEvent::new(0.0, 40.0)
        .at(hx, hy)
        .phase(rune_theme_codenomad::timeline::GesturePhase::Began);
    mom.momentum = true;
    rt.wheel_event(mom);
    rt.update(|_, tx| tx.instant());
    settle(&mut rt);
    assert!(owner(&mut rt.state).scroll.get().viewport.offset[1] <= 0.5);
    assert_eq!(
        drain_page_commands(&commands),
        Vec::new(),
        "momentum reaching top edge on an instant frame must not request Before"
    );

    // 4a. Touch overscroll elastic return (EdgeReturn) back to 0.0 must not request Before
    //     even if tx.instant() runs mid-rebound.
    rt.update(|s, _| s.can_older = false);
    rt.touch(1, TouchPhase::Started, hx, hy, 2.0);
    for step in 1..=6 {
        rt.touch(
            1,
            TouchPhase::Moved,
            hx,
            hy + step as f32 * 24.0,
            2.0 + step as f64 * 0.016,
        );
        rt.frame(0.016);
    }
    // Let poll_edge consume the final Moved step while can_older is still false.
    rt.frame(0.016);
    let _ = drain_page_commands(&commands);
    rt.update(|s, _| s.can_older = true);
    rt.touch(1, TouchPhase::Ended, hx, hy + 144.0, 2.2);
    for _ in 0..20 {
        rt.update(|_, tx| tx.instant());
        rt.frame(0.016);
    }
    settle(&mut rt);
    assert_eq!(
        drain_page_commands(&commands),
        Vec::new(),
        "elastic EdgeReturn back to top edge must not request Before"
    );

    // 4b. Touch fling releasing before the top edge that coasts into 0.0 via Momentum + EdgeReturn
    //     must not request Before even with tx.instant() on every frame.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_instant("history", 0.0, 120.0);
    });
    settle(&mut rt);
    let _ = drain_page_commands(&commands);
    rt.touch(2, TouchPhase::Started, hx, hy, 3.0);
    rt.touch(2, TouchPhase::Moved, hx, hy + 40.0, 3.016);
    rt.frame(0.016);
    rt.touch(2, TouchPhase::Moved, hx, hy + 90.0, 3.032);
    rt.frame(0.016);
    assert!(
        owner(&mut rt.state).scroll.get().viewport.offset[1] > 5.0,
        "precondition: fling must release before reaching top edge"
    );
    rt.touch(2, TouchPhase::Ended, hx, hy + 90.0, 3.040);
    for _ in 0..45 {
        rt.update(|_, tx| tx.instant());
        rt.frame(0.016);
    }
    settle(&mut rt);
    assert!(owner(&mut rt.state).scroll.get().viewport.offset[1] <= 0.5);
    assert_eq!(
        drain_page_commands(&commands),
        Vec::new(),
        "touch fling coasting into top edge via Momentum and EdgeReturn must not request Before"
    );
}
