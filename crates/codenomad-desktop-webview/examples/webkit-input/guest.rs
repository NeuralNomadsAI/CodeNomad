use codenomad_desktop_webview::{
    Bounds, CreateConfig, EmbeddedWebView, PageOp, ParentWindow, PointerEvent, StorageIdentity,
    ViewKind, WebViewEvent, WheelEvent,
};
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
use super::linux::pump;
#[cfg(target_os = "macos")]
use super::macos::pump;

fn serve() -> String {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    std::thread::spawn(move || {
        let body = include_str!("page.html");
        for mut connection in server.incoming().flatten() {
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            if connection.read(&mut [0; 4096]).is_ok_and(|n| n > 0) {
                let _ = write!(
                    connection,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        }
    });
    url
}

fn until<T>(what: &str, mut observe: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        pump();
        if let Some(value) = observe() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "Timeout: {what}");
    }
}

fn op(view: &EmbeddedWebView, step: PageOp, token: Option<&str>) -> Value {
    let (send, receive) = mpsc::channel();
    view.page_op(step, token, move |result| send.send(result).unwrap())
        .unwrap();
    let raw = until("WebKit reply", || receive.try_recv().ok()).unwrap();
    let reply: Value = serde_json::from_str(&raw).unwrap();
    if let Some(token) = token {
        assert_eq!(reply["document"], token);
    }
    reply
}

pub(super) fn exercise(parent: ParentWindow, check_focus: impl Fn()) {
    let store = std::env::temp_dir().join(format!("cn-webkit-{}", std::process::id()));
    std::fs::create_dir(&store).unwrap();
    let config = CreateConfig {
        parent,
        kind: ViewKind::WebPreview,
        data_store_identifier: StorageIdentity::new("trial-webkit", store.to_string_lossy())
            .identifier("preview"),
        storage_directory: store.clone(),
        initial_url: serve(),
        initial_mobile: None,
        restricted: false,
        initial_cookies: Vec::new(),
        allowed_path_prefix: None,
    };
    let mut view = EmbeddedWebView::create(config, Arc::new(|| {})).unwrap();
    view.set_bounds(
        Bounds {
            x: 27,
            y: 33,
            width: 480,
            height: 320,
        },
        1.0,
    )
    .unwrap();
    view.set_visible(true);
    until("load", || {
        view.poll_events()
            .into_iter()
            .find(|e| matches!(e, WebViewEvent::NavigationCompleted { success: true, .. }))
    });
    let proof = op(&view, PageOp::Tree, None);
    let token = proof["document"].as_str().unwrap();
    for (index, visible) in [false, true].into_iter().enumerate() {
        view.set_visible(visible);
        assert!(view.set_preview_profile(None, 0.75));
        let step = |op_code| op(&view, op_code, Some(token));
        until("zoomed viewport", || {
            (step(PageOp::Viewport)["result"]["width"].as_f64()? > 600.).then_some(())
        });
        for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
            let moving = kind == "mouseMoved";
            step(PageOp::Pointer(PointerEvent {
                kind,
                x: 180.,
                y: 55.,
                button: (!moving).then_some("left"),
                buttons: (!moving).then_some(u32::from(kind == "mousePressed")),
                click_count: (!moving).then_some(1),
                modifiers: 0,
            }));
        }
        step(PageOp::Wheel(WheelEvent {
            x: 277.,
            y: 205.,
            delta_x: 0.,
            delta_y: 120.,
            modifiers: 0,
        }));
        until("trusted click and nested scroll", || {
            let title = view.title()?;
            let values: Value = serde_json::from_str(&title).ok()?;
            let clicks = index + 1;
            (values["clicks"] == clicks
                && values["wheels"] == clicks
                && values["hover"] == true
                && values["trusted"] == true
                && values["cancelled"] == visible
                && values["outer"] == 0
                && (values["inner"].as_f64()? - 120.).abs() < 3.)
                .then_some(())
        });
        check_focus();
        let shot = op(&view, PageOp::Screenshot, None);
        assert!(shot["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
        step(PageOp::ReleaseHandles);
        println!("visible={visible}: {}", view.title().unwrap());
    }
    view.close();
    std::fs::remove_dir_all(store).unwrap();
}
