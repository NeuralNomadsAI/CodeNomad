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
    assert_eq!(LaunchCoordinator::query_attach(&scope), AttachProbe::None);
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
    assert_eq!(
        LaunchCoordinator::try_enter(&scope, true),
        SecondLaunch::Proceed
    );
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

#[test]
fn second_launch_attaches_to_owner_when_focus_disabled_or_new_window_requested() {
    let scope = unique_scope("attach");
    let focus = Arc::new(AtomicBool::new(false));
    let attach = Arc::new(Mutex::new(AttachState::Booting));
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let owner = LaunchCoordinator::start_with_attach(
        &scope,
        Arc::clone(&focus),
        Arc::clone(&attach),
        move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        },
    )
    .expect("coordinator must start");

    wait_for_owner(&scope);

    // While booting, query_attach reports Wait so second launches can retry cleanly.
    assert_eq!(LaunchCoordinator::query_attach(&scope), AttachProbe::Wait);
    assert_eq!(
        LaunchCoordinator::try_enter(&scope, true),
        SecondLaunch::Proceed
    );

    let target = AttachTarget {
        url: "http://127.0.0.1:43210/".to_owned(),
        cookie_name: "codenomad_session_42".to_owned(),
        session_id: "sess_token_1234567890".to_owned(),
    };
    *attach.lock().unwrap() = AttachState::Ready(target.clone());

    // With focus_existing=false (default), normal second launch attaches without focusing.
    assert_eq!(
        LaunchCoordinator::try_enter(&scope, true),
        SecondLaunch::Attach(target.clone())
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // With focus_existing=true, allow_focus=false (--new-window) still attaches without focus.
    focus.store(true, Ordering::Release);
    assert_eq!(
        LaunchCoordinator::try_enter(&scope, false),
        SecondLaunch::Attach(target.clone())
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // With focus_existing=true and allow_focus=true, owner focuses instead of attaching.
    assert_eq!(
        LaunchCoordinator::try_enter(&scope, true),
        SecondLaunch::FocusedExisting
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Non-loopback or malformed targets are never published or parsed.
    assert!(
        !AttachTarget {
            url: "http://example.com:3000/".into(),
            cookie_name: "c".into(),
            session_id: "s".into(),
        }
        .is_valid()
    );
    assert!(
        !AttachTarget {
            url: "http://127.0.0.1:3000/".into(),
            cookie_name: "bad;name".into(),
            session_id: "s".into(),
        }
        .is_valid()
    );

    drop(owner);
}

#[test]
#[cfg(windows)]
fn busy_renewal_is_transient_but_an_owner_refusal_is_final() {
    use std::{sync::mpsc, thread};

    let scope = unique_scope("busy");
    let (entered, active) = mpsc::channel();
    let (release, proceed) = mpsc::channel();
    let first = AtomicBool::new(true);
    let _owner = LaunchCoordinator::start_with_attach_and_renew(
        &scope,
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(AttachState::Inactive)),
        || {},
        move || {
            if first.swap(false, Ordering::AcqRel) {
                entered.send(()).unwrap();
                proceed.recv_timeout(Duration::from_secs(3)).unwrap();
                return Some(AttachState::Booting);
            }
            None
        },
    )
    .unwrap();
    wait_for_owner(&scope);
    let peer = scope.clone();
    let request = thread::spawn(move || LaunchCoordinator::request_renew(&peer));
    active.recv_timeout(Duration::from_secs(2)).unwrap();
    let concurrent = LaunchCoordinator::request_renew(&scope);
    release.send(()).unwrap();
    assert_eq!(request.join().unwrap(), AttachProbe::Wait);
    assert_eq!(concurrent, AttachProbe::Wait);
    assert_eq!(LaunchCoordinator::request_renew(&scope), AttachProbe::None);
}

#[test]
fn request_renew_invokes_owner_callback_and_returns_refreshed_target() {
    let scope = unique_scope("renew");
    let focus = Arc::new(AtomicBool::new(false));
    let initial = AttachTarget {
        url: "http://127.0.0.1:43211/".to_owned(),
        cookie_name: "codenomad_session_42".to_owned(),
        session_id: "sess_initial_1".to_owned(),
    };
    let refreshed = AttachTarget {
        url: "http://127.0.0.1:43211/".to_owned(),
        cookie_name: "codenomad_session_42".to_owned(),
        session_id: "sess_refreshed_2".to_owned(),
    };
    let attach = Arc::new(Mutex::new(AttachState::Ready(initial.clone())));
    let attach_cb = Arc::clone(&attach);
    let refreshed_cb = refreshed.clone();
    let deny_next = Arc::new(AtomicBool::new(false));
    let deny_cb = Arc::clone(&deny_next);
    let owner = LaunchCoordinator::start_with_attach_and_renew(
        &scope,
        focus,
        attach,
        || {},
        move || {
            if deny_cb.load(Ordering::Acquire) {
                return None;
            }
            let next = AttachState::Ready(refreshed_cb.clone());
            *attach_cb.lock().unwrap() = next.clone();
            Some(next)
        },
    )
    .expect("coordinator must start");

    wait_for_owner(&scope);
    assert_eq!(
        LaunchCoordinator::query_attach(&scope),
        AttachProbe::Ready(initial)
    );
    assert_eq!(
        LaunchCoordinator::request_renew(&scope),
        AttachProbe::Ready(refreshed.clone())
    );
    assert_eq!(
        LaunchCoordinator::query_attach(&scope),
        AttachProbe::Ready(refreshed)
    );
    // A denied renewal (`None`) must report `AttachProbe::None`, never stale `Ready`.
    deny_next.store(true, Ordering::Release);
    assert_eq!(LaunchCoordinator::request_renew(&scope), AttachProbe::None);
    drop(owner);
    assert_eq!(LaunchCoordinator::request_renew(&scope), AttachProbe::None);
}
