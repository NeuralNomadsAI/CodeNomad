use super::*;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn unique_scope(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("test-{tag}-{}-{nanos}", std::process::id())
}

fn wait_for_owner(scope: &str) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while {
        #[cfg(windows)]
        {
            !win::pipe_ready(scope)
        }
        #[cfg(all(unix, not(target_os = "android")))]
        {
            !unix_launch::socket_ready(scope)
        }
    } {
        assert!(
            Instant::now() < deadline,
            "owner endpoint did not become ready in time"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn no_running_owner_returns_false_immediately() {
    let scope = unique_scope("empty");
    assert!(!LaunchCoordinator::try_focus_existing(&scope));
}

#[test]
fn closing_during_focus_dispatch_keeps_the_new_launch_alive() {
    let scope = unique_scope("closing");
    let focus = Arc::new(AtomicBool::new(true));
    let closing = Arc::clone(&focus);
    let _owner = LaunchCoordinator::start(&scope, Arc::clone(&focus), move || {
        // Window release wins the race to the registered handle after the focus offer.
        closing.store(false, Ordering::Release);
    })
    .unwrap();
    wait_for_owner(&scope);
    assert!(!LaunchCoordinator::try_focus_existing(&scope));
    assert!(!focus.load(Ordering::Acquire));
}

#[test]
fn coordinator_respects_live_toggle_and_transfers_ownership_on_close() {
    let scope = unique_scope("handoff");
    let focus_a = Arc::new(AtomicBool::new(false));
    let hits_a = Arc::new(AtomicUsize::new(0));
    let hits_a_cb = Arc::clone(&hits_a);
    let owner_a = LaunchCoordinator::start(&scope, Arc::clone(&focus_a), move || {
        hits_a_cb.fetch_add(1, Ordering::SeqCst);
    })
    .expect("primary coordinator must start");

    wait_for_owner(&scope);

    // Default false: second launch receives OPEN and does not focus A.
    assert!(!LaunchCoordinator::try_focus_existing(&scope));
    assert_eq!(hits_a.load(Ordering::SeqCst), 0);

    // Enable focusExistingWindowOnSecondLaunch on A: second launch focuses A.
    focus_a.store(true, Ordering::Release);
    assert!(
        LaunchCoordinator::try_focus_existing(&scope),
        "second launch must focus A once enabled"
    );
    assert_eq!(hits_a.load(Ordering::SeqCst), 1);

    // Start surviving secondary window B on the same scope.
    let focus_b = Arc::new(AtomicBool::new(true));
    let hits_b = Arc::new(AtomicUsize::new(0));
    let hits_b_cb = Arc::clone(&hits_b);
    let owner_b = LaunchCoordinator::start(&scope, Arc::clone(&focus_b), move || {
        hits_b_cb.fetch_add(1, Ordering::SeqCst);
    })
    .expect("secondary coordinator must start");

    // Close window A: window B must acquire ownership and receive the next launch.
    drop(owner_a);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut focused_b = false;
    while Instant::now() < deadline {
        if LaunchCoordinator::try_focus_existing(&scope) {
            focused_b = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        focused_b,
        "surviving window B must take over after A closes"
    );
    assert_eq!(hits_b.load(Ordering::SeqCst), 1);
    assert_eq!(hits_a.load(Ordering::SeqCst), 1);

    // After B closes too, no owner remains.
    drop(owner_b);
    assert!(!LaunchCoordinator::try_focus_existing(&scope));
}
