use super::*;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::w;

struct Parent(HWND);

impl Parent {
    fn new() -> Self {
        Self::create(None)
    }

    fn create(parent: Option<HWND>) -> Self {
        // SAFETY: unshown windows with a system-provided window class on this thread.
        Self(unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                if parent.is_some() { WS_CHILD } else { WS_POPUP },
                0,
                0,
                800,
                600,
                parent,
                None,
                None,
                None,
            )
            .unwrap()
        })
    }

    fn handle(&self) -> ParentWindow {
        ParentWindow::Win32(self.0.0 as isize)
    }
}

#[test]
fn a_press_in_the_host_reclaims_keyboard_focus_but_hover_does_not() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
    let host = Parent::new();
    let child = Parent::create(Some(host.0));
    focus::watch(host.0);
    // SAFETY: both handles are live on this thread, and these messages take scalar arguments.
    unsafe {
        for press in [WM_LBUTTONDOWN, WM_LBUTTONDBLCLK, WM_POINTERDOWN] {
            let _ = SetFocus(Some(child.0));
            let _ = SendMessageW(host.0, WM_MOUSEMOVE, None, None);
            assert_eq!(GetFocus(), child.0);
            let _ = SendMessageW(host.0, press, None, None);
            assert_eq!(GetFocus(), host.0);
        }
    }
}

impl Drop for Parent {
    fn drop(&mut self) {
        // SAFETY: this test owns both windows and releases the guest first.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

fn pump_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline, "WebView2 timed out");
        let mut msg = MSG::default();
        // SAFETY: pump the current test thread's COM and child window messages.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn evaluate(host: &PlatformWebView, expression: &str) -> Value {
    let view = host.inner.borrow().webview.clone().unwrap();
    let result = Rc::new(RefCell::new(None));
    let slot = result.clone();
    assert!(cdp::send(
        &view,
        "Runtime.evaluate",
        json!({
            "expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": true
        }),
        move |value| *slot.borrow_mut() = value
    ));
    pump_until(|| result.borrow().is_some());
    let response = result.take().unwrap();
    assert!(response.get("exceptionDetails").is_none(), "{response}");
    response["result"]["value"].clone()
}

fn live_page(main: &Parent, name: &str) -> (PlatformWebView, std::path::PathBuf) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/");
    // Reproduce WebView2 abandoning a speculative connection before the real request.
    drop(TcpStream::connect_timeout(&addr, Duration::from_secs(1)).unwrap());
    listener.set_nonblocking(true).unwrap();
    let mut connections = Vec::new();
    let dir = std::env::temp_dir().join(format!("cn-{name}-{}", std::process::id()));
    let mut guest = PlatformWebView::create(
        CreateConfig {
            parent: main.handle(),
            kind: ViewKind::WebPreview,
            storage_directory: dir.clone(),
            data_store_identifier: [0; 16],
            initial_url: url,
            initial_mobile: None,
            restricted: false,
            initial_cookies: vec![],
            allowed_path_prefix: None,
        },
        Arc::new(|| {}),
    )
    .unwrap();
    let bounds = Bounds {
        x: 0,
        y: 0,
        width: 640,
        height: 480,
    };
    guest.set_bounds(bounds, 1.0).unwrap();
    guest.set_visible(true);
    pump_until(|| {
        // Share the navigation deadline; an idle socket must not stall other requests.
        if let Ok((socket, _)) = listener.accept() {
            socket.set_nonblocking(true).unwrap();
            connections.push(socket);
        }
        connections.retain_mut(|socket| match socket.read(&mut [0; 4096]) {
            Err(e) => e.kind() == std::io::ErrorKind::WouldBlock,
            Ok(0) => false,
            Ok(_) => {
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n\
                    <!doctype html><body style='height:5000px'><input id='field'><input id='check' type='checkbox'><input id='upload' type='file'>").unwrap();
                false
            }
        });
        guest
            .poll_events()
            .iter()
            .any(|e| matches!(e, WebViewEvent::NavigationCompleted { success: true, .. }))
    });
    (guest, dir)
}

#[test]
#[ignore = "requires a Windows desktop and the WebView2 runtime"]
fn popup_replies_to_the_live_form_and_a_new_tab_navigates_in_place() {
    let main = Parent::new();
    let (mut guest, dir) = live_page(&main, "popup");
    let reply = evaluate(
        &guest,
        r#"new Promise(resolve => {
            field.value = 'draft';
            const url = URL.createObjectURL(new Blob([
                `<script>opener.postMessage('selected', location.origin); window.close()</script>`
            ], {type: 'text/html'}));
            const child = window.open(url, 'select', 'width=600,height=800');
            window.onmessage = event => {
                if (event.source !== child || event.origin !== location.origin) return;
                URL.revokeObjectURL(url);
                const timer = setInterval(() => {
                    if (!child.closed) return;
                    clearInterval(timer);
                    resolve([event.data, field.value, location.pathname]);
                }, 20);
            };
        })"#,
    );
    assert_eq!(reply, json!(["selected", "draft", "/"]));
    evaluate(&guest, "window.open('#next', '_blank'); true");
    pump_until(|| evaluate(&guest, "location.hash") == "#next");
    guest.close();
    let _ = fs::remove_dir_all(dir);
}

#[test]
#[ignore = "requires a Windows desktop and the WebView2 runtime"]
fn live_page_survives_round_trip_between_native_parents() {
    let (main, floating) = (Parent::new(), Parent::new());
    let (mut guest, dir) = live_page(&main, "reparent");
    let token = evaluate(
        &guest,
        r#"(() => {
        field.value = 'draft'; check.checked = true;
        const dt = new DataTransfer();
        dt.items.add(new File(['payload'], 'notes.txt')); upload.files = dt.files;
        history.pushState({step: 2}, '', '/two'); scrollTo(0, 420);
        return window.liveToken = crypto.randomUUID();
    })()"#,
    );
    assert!(token.is_string());
    let controller = guest.inner.borrow().controller.clone().unwrap();
    assert!(guest.reparent(ParentWindow::Win32(0)).is_err());
    let mut actual = HWND::default();
    // SAFETY: the live STA controller writes to a stack-owned HWND.
    unsafe { controller.ParentWindow(&mut actual).unwrap() };
    assert_eq!(actual, main.0);
    for (parent, scale) in [(&floating, 1.5), (&main, 1.0)] {
        let mut previous = RECT::default();
        // SAFETY: the live STA controller writes to a stack-owned rectangle.
        unsafe { controller.Bounds(&mut previous).unwrap() };
        guest.set_visible(false);
        guest.reparent(parent.handle()).unwrap();
        guest.set_hidden_rendering(true).unwrap();
        let mut hidden = RECT::default();
        // SAFETY: the controller is still on its owning thread.
        unsafe { controller.Bounds(&mut hidden).unwrap() };
        assert!(hidden.right <= 0);
        assert_eq!(hidden.right - hidden.left, previous.right - previous.left);
        assert_eq!(hidden.bottom - hidden.top, previous.bottom - previous.top);
        guest.set_hidden_rendering(false).unwrap();
        let bounds = Bounds::from_logical([10.0, 20.0, 400.0, 300.0], scale).unwrap();
        guest.set_bounds(bounds, scale).unwrap();
        guest.set_visible(true);
        let mut rect = RECT::default();
        // SAFETY: query the same live controller on its creating STA.
        unsafe {
            controller.ParentWindow(&mut actual).unwrap();
            controller.Bounds(&mut rect).unwrap();
        }
        assert_eq!(actual, parent.0);
        assert_eq!((rect.left, rect.top), (bounds.x, bounds.y));
        assert_eq!(rect.right - rect.left, bounds.width as i32);
        assert_eq!(rect.bottom - rect.top, bounds.height as i32);
        assert_eq!(
            evaluate(
                &guest,
                r#"(async () => [window.liveToken, field.value, check.checked,
            upload.files[0].name, await upload.files[0].text(), scrollY, location.pathname, history.state.step])()"#
            ),
            json!([token, "draft", true, "notes.txt", "payload", 420, "/two", 2])
        );
        assert!(
            !guest
                .poll_events()
                .iter()
                .any(|e| matches!(e, WebViewEvent::NavigationStarting(_)))
        );
    }
    drop(controller);
    guest.close();
    let _ = fs::remove_dir_all(dir);
}
