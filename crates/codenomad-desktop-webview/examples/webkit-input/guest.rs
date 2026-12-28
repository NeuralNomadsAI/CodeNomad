use codenomad_desktop_webview::{
    Bounds, CreateConfig, EmbeddedWebView, PageArg, PageOp, ParentWindow, PointerEvent,
    StorageIdentity, ViewKind, WebViewEvent, WheelEvent,
};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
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
            if BufReader::new(&connection)
                .lines()
                .map_while(Result::ok)
                .any(|line| line.is_empty())
            {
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

fn edit(
    view: &EmbeddedWebView,
    tree: &Value,
    token: &str,
    clear: bool,
    text: &str,
    expected: &str,
) {
    let node = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Note")
        .unwrap()["node"]
        .as_u64()
        .unwrap();
    let step = |code| op(view, code, Some(token))["result"].clone();
    let handle = step(PageOp::Resolve { node })["handle"]
        .as_str()
        .unwrap()
        .to_owned();
    let call = |function, args| {
        step(PageOp::Call {
            function,
            handle: Some(handle.clone()),
            args,
        })
    };
    assert_eq!(
        call("prepare", vec![PageArg::Bool(clear)])["value"],
        "insert"
    );
    let result = if text.is_empty() {
        call("delete-selection", vec![])
    } else {
        step(PageOp::InsertText {
            handle: handle.clone(),
            text: text.into(),
        })
    };
    assert!(result["exception"].is_null(), "{result}");
    assert_eq!(call("read-value", vec![])["value"], expected);
}

fn click(view: &EmbeddedWebView, token: &str, x: f64, y: f64) {
    for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
        let moving = kind == "mouseMoved";
        let pointer = PointerEvent {
            kind,
            x,
            y,
            button: (!moving).then_some("left"),
            buttons: (!moving).then_some(u32::from(kind == "mousePressed")),
            click_count: (!moving).then_some(1),
            modifiers: 0,
        };
        op(view, PageOp::Pointer(pointer), Some(token));
    }
}

pub(super) fn exercise(parent: ParentWindow, check_focus: impl Fn()) {
    let store = tempfile::tempdir().unwrap();
    let config = CreateConfig {
        parent,
        kind: ViewKind::WebPreview,
        data_store_identifier: StorageIdentity::new("trial-webkit", "webkit-input")
            .identifier("preview"),
        storage_directory: store.path().to_owned(),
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
    edit(&view, &proof["result"], token, true, "été", "été");
    check_focus();
    // Like the application, fit the visible page before parking it for hidden input.
    assert!(view.set_preview_profile(None, 0.75));
    until("zoomed viewport", || {
        let viewport = op(&view, PageOp::Viewport, Some(token));
        (viewport["result"]["width"].as_f64()? > 600.).then_some(())
    });
    view.set_visible(false);
    edit(&view, &proof["result"], token, false, " 42", "été 42");
    edit(&view, &proof["result"], token, true, "", "");
    check_focus();
    for (index, visible) in [false, false, true, true].into_iter().enumerate() {
        eprintln!("visible={visible}: hover, click and wheel at 75% zoom");
        view.set_visible(visible);
        if !visible {
            view.set_hidden_rendering(true).unwrap();
        }
        let step = |op_code| op(&view, op_code, Some(token));
        click(&view, token, if index % 2 == 0 { 180. } else { 316. }, 55.);
        step(PageOp::Wheel(WheelEvent {
            x: 267.,
            y: 144.,
            delta_x: 0.,
            delta_y: 120.,
            modifiers: 0,
        }));
        // The wheel listener runs before the compositor applies a default scroll.
        // Require the final positions to hold while WebKit keeps processing frames.
        let mut last = String::new();
        let mut since = Instant::now();
        until("trusted click and stable nested scroll", || {
            let title = view.title()?;
            if title != last {
                eprintln!("visible={visible}: {title}");
                last = title.clone();
                since = Instant::now();
            }
            let values: Value = serde_json::from_str(&title).ok()?;
            let clicks = index + 1;
            (values["clicks"] == clicks
                && (visible || values["painted"] == clicks)
                && values["wheels"] == clicks
                && values["hover"] == true
                && values["trusted"] == true
                && values["focused"] == true
                && values["cancelled"] == (index % 2 == 1)
                && values["outer"] == 0
                && (values["inner"].as_f64()? - 120. * (index / 2 + 1) as f64).abs() < 3.
                && since.elapsed() >= Duration::from_millis(200))
            .then_some(())
        });
        check_focus();
        let shot = op(&view, PageOp::Screenshot, None);
        assert!(shot["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
        step(PageOp::ReleaseHandles);
        view.set_hidden_rendering(false).unwrap();
        assert_eq!(view.title().as_deref(), Some(last.as_str()));
    }
    // Let the site sign in and paint its answer before either window is shown.
    view.set_visible(false);
    view.set_hidden_rendering(true).unwrap();
    click(&view, token, 55., 130.);
    // Return before the host drains the engine's queue.
    until("child started", || {
        (view.title()?.as_str() == "Signing in").then_some(())
    });
    view.set_hidden_rendering(false).unwrap();
    view.set_visible(true);
    let (mut popup, activate) = until("site sign-in window", || view.take_popups().pop());
    assert!(!activate, "A late delivery must not take the keyboard");
    view.set_visible(false);
    popup.set_hidden_rendering(true).unwrap();
    until("child's first frame", || {
        (popup.title()?.as_str() == "Account").then_some(())
    });
    let page = op(&popup, PageOp::Tree, None);
    let child = page["document"].as_str().unwrap();
    let reply = "Account 42";
    edit(&popup, &page["result"], child, true, reply, reply);
    click(&popup, child, 55., 130.);
    until("reply to hidden opener", || {
        (view.title()?.as_str() == reply).then_some(())
    });
    until("child opened another window", || {
        (popup.title()?.as_str() == "Nested").then_some(())
    });
    popup.set_hidden_rendering(false).unwrap();
    check_focus();
    assert!(popup.show_popup(activate));
    let (mut nested, activate) = until("nested window", || popup.take_popups().pop());
    assert!(!activate);
    assert!(nested.show_popup(activate));
    check_focus();
    nested.close();
    let shown = op(&popup, PageOp::Tree, Some(child));
    assert!(
        shown["result"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["name"] == "Note" && node["value"] == reply)
    );
    check_focus();
    click(&popup, child, 55., 130.);
    let (mut nested, activate) = until("visible opener", || popup.take_popups().pop());
    assert!(activate);
    nested.set_hidden_rendering(true).unwrap();
    until("child closed on its first frame", || {
        nested.popup_closed().then_some(())
    });
    assert!(!nested.show_popup(activate));
    assert!(!nested.focus_popup());
    check_focus();
    nested.close();
    view.close();
    popup.close();
}
