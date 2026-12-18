use super::super::{responsive::Section, web::open};
use super::{click_key, inline_runtime, press_escape};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_panel_close_drains_pending_writes_without_blocking_ui_and_warns_only_on_unconfirmed_save()
{
    use codenomad_client::bounded;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    for saved in [false, true] {
        let (listener, addr) = crate::platform::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            (listener, addr)
        });
        let base = format!("http://{addr}/");
        let backend = crate::backend::Backend::unauthenticated(&base).unwrap();

        let (release_tx, release_rx) = bounded(1);
        let (done_tx, done_rx) = bounded(1);
        crate::platform::spawn(async move {
            let mut handled_patch = false;
            while let Ok(Ok((mut socket, _))) =
                timeout(Duration::from_secs(3), listener.accept()).await
            {
                let mut buf = vec![0u8; 4096];
                let Ok(Ok(n)) = timeout(Duration::from_secs(2), socket.read(&mut buf)).await else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                let first = text.lines().next().unwrap_or_default().to_owned();
                if first.starts_with("PATCH /api/storage/config/ui") {
                    handled_patch = true;
                    let _ = timeout(Duration::from_secs(3), release_rx.recv()).await;
                    if saved {
                        let payload = r#"{"settings":{"locale":"he"}}"#;
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = socket.write_all(reply.as_bytes()).await;
                        let _ = done_tx.send(()).await;
                        break;
                    } else {
                        drop(socket);
                    }
                } else if first.starts_with("GET /api/storage/config/ui") {
                    let payload = r#"{"settings":{"locale":"en"}}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    if handled_patch {
                        let _ = done_tx.send(()).await;
                        break;
                    }
                } else {
                    let payload = if first.starts_with("GET /api/storage/state/ui") {
                        r#"{"appearancePreferences":{"mode":"dark"}}"#
                    } else {
                        r#"{"localRequest":false,"capabilities":[]}"#
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                }
            }
        });

        let mut rt = inline_runtime((411.0, 890.0));
        rt.state.settings.shared.borrow_mut().bind(Some(backend));
        for _ in 0..80 {
            rt.update(|s, _| {
                let _ = s.settings.shared.borrow_mut().poll();
            });
            if rt.state.settings.shared.borrow().locale_ready()
                && rt.state.settings.shared.borrow().palette_ready()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        rt.update(|s, _| open(s));
        rt.frame(0.02);
        rt.state.settings.shared.borrow_mut().set_locale("he");

        // Clicking close starts the non-blocking drain and mounts the non-editable closing overlay
        // while the PATCH is still held open on the server (no UI-thread blocking / ANR).
        click_key(&mut rt, "settings-close");
        assert!(
            rt.state.settings.web.closing_drain.is_some(),
            "close must begin an asynchronous drain while the write is in flight"
        );
        assert!(rt.find("settings-closing-drain-status").is_some());
        assert!(rt.state.settings.web.shown());
        assert!(done_rx.try_recv().is_err());

        // A second Back/Escape while a healthy write is still settling is idempotent and never
        // aborts the drain or flashes a premature save-failure warning.
        press_escape(&mut rt);
        assert!(rt.state.settings.web.closing_drain.is_some());
        assert!(!rt.state.settings.web.save_warning);

        // Release the held HTTP response and drive settlement via the single drain poll path.
        assert!(release_tx.try_send(()).is_ok());
        for _ in 0..100 {
            rt.update(|s, _| {
                let mut prefs = s.settings.shared.borrow_mut();
                let _ = s.settings.web.poll(&mut prefs, &s.wake, true);
            });
            rt.frame(0.02);
            if rt.state.settings.web.closing_drain.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            done_rx.try_recv().is_ok(),
            "drain must settle the in-flight preference write (saved={saved})"
        );
        if saved {
            assert!(!rt.state.settings.web.shown());
            assert!(!rt.state.settings.web.save_warning);
            assert_eq!(rt.state.settings.shared.borrow().locale(), Some("he"));
        } else {
            assert!(
                rt.state.settings.web.shown(),
                "unconfirmed save must keep Settings open to show the warning"
            );
            assert!(rt.state.settings.web.save_warning);
            assert!(rt.find("settings-save-warning-ok").is_some());
            click_key(&mut rt, "settings-save-warning-ok");
            assert!(!rt.state.settings.web.shown());
            assert!(!rt.state.settings.web.save_warning);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn android_unconfirmed_marker_survives_same_process_reopen_without_lock_leak() {
    crate::platform::block_on(async {
        let dir = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let store_dir = dir.join("state");

        // When no Android app-data directory is available, marker persistence must fail closed.
        crate::platform::storage::reset_android_unconfirmed_dir_for_test(None);
        let gen0 = crate::platform::storage::begin_android_startup_check();
        assert!(
            crate::platform::storage::persist_unconfirmed_preference_writes(gen0)
                .await
                .is_err(),
            "marker persistence must fail closed when app data directory is unavailable"
        );

        // Configure the Android marker directory independently of `Store` (`state.lock`).
        crate::platform::storage::reset_android_unconfirmed_dir_for_test(Some(dir.clone()));
        let gen1 = crate::platform::storage::begin_android_startup_check();
        assert!(!crate::platform::storage::peek_unconfirmed_preference_writes_async(gen1).await);
        crate::platform::storage::persist_unconfirmed_preference_writes(gen1)
            .await
            .unwrap();

        // Opening and closing `Store` in the same process never collides with the marker.
        let store = crate::platform::storage::Store::open(store_dir.clone())
            .await
            .unwrap();
        drop(store);
        let reopened = crate::platform::storage::Store::open(store_dir.clone())
            .await
            .unwrap();
        drop(reopened);

        // Simulate same-process Activity recreation WITHOUT resetting process-global marker state:
        // Activity 2 gets a new startup generation, a stale clear cannot delete the flag, a delayed
        // worker from Activity 1 (`gen1`) is rejected before writing/dispatching, and even if
        // Activity 2 persists a new write before startup peeks, startup peek still detects the
        // leftover flag and preserves it until explicitly acknowledged by Activity 2.
        let gen2 = crate::platform::storage::begin_android_startup_check();
        assert!(
            crate::platform::storage::persist_unconfirmed_preference_writes(gen1)
                .await
                .is_err(),
            "delayed worker admitted by an earlier Activity generation must fail closed after Activity recreation"
        );
        crate::platform::storage::clear_unconfirmed_preference_writes();
        crate::platform::sleep(std::time::Duration::from_millis(20)).await;
        let flag_path = dir.join("preferences-unconfirmed.flag");
        assert!(
            flag_path.exists(),
            "stale clear must not erase the leftover marker before the new Activity peeks"
        );
        crate::platform::storage::persist_unconfirmed_preference_writes(gen2)
            .await
            .unwrap();
        assert!(
            crate::platform::storage::peek_unconfirmed_preference_writes_async(gen2).await,
            "same-process Activity recreation must detect the leftover crash flag even without resetting globals"
        );
        // Clearing BEFORE acknowledging the startup warning (or acknowledging with a stale
        // generation) must leave the flag on disk so pre-connection kills never lose the warning.
        crate::platform::storage::acknowledge_startup_unconfirmed_warning(gen1);
        crate::platform::sleep(std::time::Duration::from_millis(20)).await;
        crate::platform::storage::clear_unconfirmed_preference_writes();
        crate::platform::sleep(std::time::Duration::from_millis(40)).await;
        assert!(
            flag_path.exists(),
            "unacknowledged startup warning must keep the flag on disk"
        );

        // Once the warning is delivered and acknowledged for the current generation, clear removes
        // the flag cleanly.
        crate::platform::storage::acknowledge_startup_unconfirmed_warning(gen2);
        crate::platform::sleep(std::time::Duration::from_millis(20)).await;
        crate::platform::storage::clear_unconfirmed_preference_writes();
        let mut cleared = false;
        for _ in 0..40 {
            if !flag_path.exists() {
                cleared = true;
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            cleared,
            "clear must remove the flag once acknowledged and resolved"
        );
        crate::platform::storage::reset_android_unconfirmed_dir_for_test(None);
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn config_files_discard_preserves_unconfirmed_write_and_triggers_save_warning() {
    let mut rt = inline_runtime((412.0, 915.0));
    rt.update(|s, _| {
        open(s);
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.fixture();
        drop(prefs);
        s.settings.web.section = Section::ConfigFiles;
        s.settings.web.config_files.seed_dirty_unconfirmed_for_test(
            "opencode-json",
            "{\"a\":1}",
            "{\"a\":2}",
        );
    });
    rt.frame(0.02);

    // Closing Settings while the config draft is dirty opens the discard confirmation first.
    press_escape(&mut rt);
    assert!(
        rt.state.settings.web.confirm_config_close,
        "dirty Config Files draft must prompt to confirm discard"
    );
    assert!(rt.state.settings.web.shown());

    // Accepting discard drops only the dirty draft; the unconfirmed write must remain armed and
    // immediately surface the save warning instead of silently closing Settings.
    click_key(&mut rt, "file-decision-confirm");
    rt.frame(0.04);
    assert!(!rt.state.settings.web.confirm_config_close);
    assert!(
        rt.state.settings.web.config_files.has_unconfirmed_write(),
        "discarding the draft must not clear an unconfirmed Config Files write"
    );
    assert!(
        rt.state.settings.web.save_warning,
        "close flow must show save_warning when an unconfirmed Config Files write remains"
    );
    assert!(rt.state.settings.web.shown());

    // Acknowledging save_warning clears the unconfirmed flag and closes Settings.
    press_escape(&mut rt);
    assert!(!rt.state.settings.web.save_warning);
    assert!(!rt.state.settings.web.config_files.has_unconfirmed_write());
    assert!(!rt.state.settings.web.shown());
}
