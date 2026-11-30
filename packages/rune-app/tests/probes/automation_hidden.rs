//! Windows host integration: wake a natively hidden window with no platform redraws.

#[cfg(target_os = "windows")]
fn main() {
    use rune::{
        App, AppSpec, Color, ImageCache, PopupItem, PopupMenu, WindowOptions, col,
        raw_window_handle::RawWindowHandle, text,
    };
    use rune_theme_codenomad::{
        automation::{
            AutomationCompositor, LiveChannel, LiveCommand, LiveJob, LiveOutcome,
            LivePointerAction, LiveTarget,
        },
        layout,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
        time::Duration,
    };

    let app = App::new(AppSpec::new(
        "Rune hidden automation fixture",
        (240.0, 160.0),
        || false,
        |clicked: &bool, _| {
            col()
                .w_full()
                .h_full()
                .fill(if *clicked { Color::WHITE } else { Color::BLACK })
                .child(
                    layout::button_tx(
                        if *clicked { "Clicked" } else { "Click" },
                        false,
                        |state: &mut bool, tx| {
                            *state = true;
                            tx.instant();
                        },
                    )
                    .key("click")
                    .on_secondary_press(|_: &mut bool, _, tx| {
                        tx.popup_menu(
                            PopupMenu::new().item(PopupItem::new("item", "Native menu item")),
                            "click",
                            |_: &mut bool, _, _| {},
                        );
                    }),
                )
                .child(text("Native wake fixture"))
                .child(
                    layout::button_tx("File", false, |_: &mut bool, tx| {
                        tx.open_file(Default::default(), |_: &mut bool, result, _| {
                            assert!(result.is_err(), "automation must refuse the native picker");
                        });
                    })
                    .key("file"),
                )
        },
    ))
    .args([])
    .window_options(WindowOptions {
        visible: false,
        min_size: Some((0.0, 0.0)),
        ..WindowOptions::default()
    });
    let handle = app.handle();
    let wake = handle.clone();
    let channel = Arc::new(LiveChannel::new());
    let driver = channel.clone();
    let (created_tx, created_rx) = mpsc::sync_channel(1);
    let (trees_tx, trees_rx) = mpsc::channel();
    let redraws = Arc::new(AtomicUsize::new(0));
    let drawn = redraws.clone();
    let automation = AutomationCompositor::new(
        driver,
        || true,
        move |rt| {
            let _ = trees_tx.send(rt.accessibility_json().to_string());
        },
        move || wake.wake(),
    );
    let worker = thread::spawn(move || {
        let quit = handle.clone();
        let _quit_on_exit = OnExit(move || quit.quit());
        let limit = Duration::from_secs(5);
        let hwnd = created_rx
            .recv_timeout(limit)
            .expect("hidden native window");
        verify_background(hwnd);
        handle.wake();
        assert!(
            trees_rx
                .recv_timeout(limit)
                .unwrap()
                .contains("Native wake fixture")
        );
        minimize_hidden(hwnd);
        verify_background(hwnd);

        let click = |key: &str, right_button| {
            let (tx, rx) = mpsc::sync_channel(1);
            channel
                .install_job(LiveJob::new(
                    LiveCommand::Pointer(LivePointerAction::Click {
                        target: LiveTarget {
                            ref_id: "fixture".into(),
                            role: "button".into(),
                            key: Some(key.into()),
                            key_ambiguous: false,
                            disabled: false,
                            bounds: None,
                            in_modal: false,
                        },
                        right_button,
                    }),
                    tx,
                ))
                .unwrap();
            handle.wake();
            rx.recv_timeout(limit).unwrap()
        };
        assert_eq!(click("click", false), Ok(LiveOutcome::Done));
        assert!(trees_rx.try_iter().any(|tree| tree.contains("Clicked")));
        assert!(
            click("click", true)
                .unwrap_err()
                .contains("native popup menu")
        );
        assert!(
            click("file", false)
                .unwrap_err()
                .contains("native file dialog")
        );
        verify_background(hwnd);

        let (tx, rx) = mpsc::sync_channel(1);
        channel.install_screenshot(tx).unwrap();
        handle.wake();
        let png = rx.recv_timeout(limit).unwrap().unwrap();
        let image = ImageCache::new(Arc::new(|| {})).load(png);
        let [width, height] = image.wait().unwrap();
        assert!(
            width >= 240 && height >= 160,
            "retain the window size: {width}×{height}"
        );
        let (_, _, rgba) = image.pixels().to_rgba().unwrap();
        assert_eq!(
            &rgba[rgba.len() - 4..],
            &[255, 255, 255, 255],
            "capture the current view"
        );
        assert!(!handle.is_visible());
        verify_background(hwnd);
        assert_eq!(drawn.load(Ordering::Acquire), 0);
        println!(
            "PASS native hidden iconic window: inspect, click, decoded {width}×{height} live pixels, zero drawn frames, no activation"
        );
    });
    app.compositor(automation)
        .on_window(move |window| {
            let hwnd = window
                .with_raw_handle(|handle| {
                    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
                        panic!("expected Win32 window");
                    };
                    handle.hwnd.get()
                })
                .unwrap();
            let _ = created_tx.try_send(hwnd);
        })
        .on_frame_drawn(move |_| {
            redraws.fetch_add(1, Ordering::Release);
        })
        .try_run()
        .unwrap();
    worker.join().unwrap();

    struct OnExit<F: Fn()>(F);
    impl<F: Fn()> Drop for OnExit<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
unsafe extern "system" {
    fn IsIconic(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetForegroundWindow() -> isize;
    fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
    fn SetWindowLongW(hwnd: isize, index: i32, value: i32) -> i32;
    fn SendMessageW(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> isize;
}

#[cfg(target_os = "windows")]
fn verify_background(hwnd: isize) {
    // The fixture owns `hwnd` until the worker's quit guard runs.
    unsafe {
        assert_eq!(IsWindowVisible(hwnd), 0, "fixture must stay hidden");
        assert_ne!(
            GetForegroundWindow(),
            hwnd,
            "automation must not activate the fixture"
        );
    }
}

#[cfg(target_os = "windows")]
fn minimize_hidden(hwnd: isize) {
    const GWL_STYLE: i32 = -16;
    const WS_MINIMIZE: i32 = 0x2000_0000;
    const WM_SIZE: u32 = 0x0005;
    const SIZE_MINIMIZED: usize = 1;
    // Toggle the iconic style without a ShowWindow call; this retains the hidden state and
    // keeps the fixture off the user's display. Deliver the same zero geometry as a minimize.
    unsafe {
        SetWindowLongW(
            hwnd,
            GWL_STYLE,
            GetWindowLongW(hwnd, GWL_STYLE) | WS_MINIMIZE,
        );
        assert_ne!(IsIconic(hwnd), 0, "fixture must be iconic");
        SendMessageW(hwnd, WM_SIZE, SIZE_MINIMIZED, 0);
    }
}

#[cfg(not(target_os = "windows"))]
fn main() {}
