//! Real OpenCode qualification, using Rune's CPU-only runtime and an owned fault proxy.
use super::recovery::{check_anchor, control, live_window_installed, send_and_scroll_back};
use crate::{Phase, State, init, latest, poll, setup, view};
use rune::{Env, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};
fn wait(rt: &mut Runtime<State>, label: &str, predicate: impl Fn(&State) -> bool) {
    wait_frames(rt, label, predicate, |_| {});
}

fn wait_frames(
    rt: &mut Runtime<State>,
    label: &str,
    predicate: impl Fn(&State) -> bool,
    mut sample: impl FnMut(&Runtime<State>),
) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !predicate(&rt.state) {
        assert!(
            rt.state.phase != Phase::Failed,
            "real history operation failed: {label}"
        );
        assert!(Instant::now() < deadline, "real history timed out: {label}");
        rt.frame(1.0 / 60.0);
        sample(rt);
        std::thread::sleep(Duration::from_millis(15));
    }
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
        sample(rt);
    }
}
pub(super) fn count_reconnecting(state: &State, frames: &mut usize) {
    if state.phase.reconnecting() {
        *frames += 1;
    }
}
fn canonical(rt: &Runtime<State>, rows: &[serde_json::Value]) {
    assert_eq!(
        rt.state.messages.len(),
        rows.len(),
        "the entire authoritative slice is visible"
    );
    let mut ids = std::collections::HashSet::new();
    for (row, stored) in rt.state.messages.iter().zip(rows) {
        assert!(ids.insert(&row.id), "no duplicate native row");
        assert_eq!(row.id, stored["id"]);
        assert_eq!(row.body, stored["body"], "exact stored text");
    }
}
pub fn run() {
    let mut rt = Runtime::new(init(), view, (960.0, 760.0), Env::new(true, 1.0));
    rt.poll = Some(poll);
    setup(&mut rt.state, std::sync::Arc::new(|| {}));
    let at_latest = |s: &State| live_window_installed(s) && s.messages.len() == 200;
    wait(&mut rt, "latest native window", at_latest);
    let expected = control("expected");
    let rows = expected["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 600);
    canonical(&rt, &rows[400..]);
    // The bounded windows overlap; together they must cover all 600 stored rows.
    for (first, end) in [(216, 416), (32, 232), (0, 48)] {
        let anchor = super::native_store::wheel_older(&mut rt);
        wait(&mut rt, "older native page", |s| !s.paging);
        assert!(rt.state.history_detached && !rt.state.history_error);
        canonical(&rt, &rows[first..end]);
        check_anchor(&rt, &anchor);
    }
    assert!(!rt.state.can_older);
    rt.update(latest);
    wait(&mut rt, "return to latest", at_latest);
    canonical(&rt, &rows[400..]);
    let reading = send_and_scroll_back(
        &mut rt,
        "Sans aucun outil ni fichier à créer, réponds uniquement par un bloc de code Rust. \
         Dans main, écris soixante déclarations explicites et distinctes, de let value_01 = 1; \
         à let value_60 = 60;, chacune sur sa ligne, puis println!(\"RUNE-REAL-REPRISE\");. \
         Ne remplace pas les déclarations par une boucle.",
    );
    let (mut max_jump, mut frames, mut reconnecting) = (0.0f32, 0, 0);
    let mut sample = |rt: &Runtime<State>| {
        frames += 1;
        count_reconnecting(&rt.state, &mut reconnecting);
        max_jump = max_jump.max(check_anchor(rt, &reading));
    };
    sample(&rt);
    wait_frames(
        &mut rt,
        "real streamed response and recovery",
        |s| {
            if s.phase != Phase::Ready
                || !s
                    .messages
                    .iter()
                    .any(|r| r.role == "assistant" && r.body.contains("RUNE-REAL-REPRISE"))
            {
                return false;
            }
            let stats = control("stats");
            stats["terminals"] == 1
                && stats["cuts"] == 1
                && stats["lastOutcome"] == "session.execution.succeeded"
        },
        sample,
    );
    assert!(
        reconnecting > 0 && frames > reconnecting,
        "sample both the outage and recovery"
    );
    let expected = control("expected");
    let rows = expected["rows"]
        .as_array()
        .expect("expected rows array after recovery");
    assert!(
        rows.len() >= 400,
        "expected at least 400 stored rows after recovery, got {}",
        rows.len()
    );
    canonical(&rt, &rows[400..]);
    let stats = control("stats");
    assert_eq!(stats["prompts"], 1);
    assert_eq!(stats["cuts"], 1);
    assert_eq!(stats["tools"], 0);
    assert_eq!(stats["lastOutcome"], "session.execution.succeeded");
    assert!(
        stats["nativeFragments"]
            .as_u64()
            .expect("nativeFragments counter")
            >= 2
    );
    assert!(
        stats["sseConnections"]
            .as_u64()
            .expect("sseConnections counter")
            >= 2
    );
    println!(
        "{}",
        json!({"result":"real-opencode-history-recovery-ok","nativeRows":rt.state.messages.len(),"maxAnchorJumpPoints":max_jump,"sampledFrames":frames,"reconnectingFrames":reconnecting,"stats":stats})
    );
}
