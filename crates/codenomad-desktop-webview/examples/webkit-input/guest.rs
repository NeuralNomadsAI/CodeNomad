use codenomad_desktop_webview::{
    Bounds, CreateConfig, EmbeddedWebView, PageArg, PageOp, ParentWindow, PointerEvent,
    StorageIdentity, ViewKind, WebViewEvent, WheelEvent,
};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex, mpsc},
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
    let url = serve();
    let config = CreateConfig {
        parent,
        kind: ViewKind::WebPreview,
        data_store_identifier: StorageIdentity::new("trial-webkit", "webkit-input")
            .identifier("preview"),
        storage_directory: store.path().to_owned(),
        initial_url: url.clone(),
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
    #[cfg(target_os = "linux")]
    {
        assert!(!view.has_script_dialog());
        view.set_hidden_rendering(true).unwrap();
        view.navigate(&format!("{url}confirm")).unwrap();
        until("confirmation in the hidden view", || {
            view.has_script_dialog().then_some(())
        });
        check_focus();
        view.place_script_dialog(Some(Bounds {
            x: 27,
            y: 33,
            width: 400,
            height: 240,
        }));
        pump();
        view.place_script_dialog(None);
        assert!(view.has_script_dialog());
        check_focus();
    }
    view.close();
    popup.close();
    exercise_relayed(parent, check_focus);
}

const RELAY_PREFIX: &str = "/previews/tok";
const RELAY_FORM_HTML: &str = r#"<!doctype html><meta charset="utf-8"><style>
  body { margin: 0 }
  textarea, a, button { position: absolute; width: 120px; height: 28px; display: block; left: 10px }
  textarea { top: 8px; height: 32px }
  #tab-link { top: 48px }
  #tab-open { top: 84px }
  #tab-inline { top: 120px }
  #post-login { top: 156px }
  #inline-named { top: 192px }
  #opener-link { top: 228px }
  #popup-login { top: 264px }
</style>
<textarea aria-label="Note">old</textarea>
<a id="tab-link" href="/previews/tok/tab-link" target="_blank">Tab link</a>
<button id="tab-open" onclick="window.open('/previews/tok/tab-open', '_blank')">Tab open</button>
<button id="tab-inline" onclick="open('/previews/tok/tab-inline', '_blank', '')">Tab inline</button>
<form method="post" target="_blank" rel="opener" action="/previews/tok/post-login">
  <input type="hidden" name="proof" value="p1"><button id="post-login">Post login</button>
</form>
<button id="inline-named" onclick="open('/previews/tok/inline-named', undefined, '')">Inline named</button>
<a id="opener-link" href="/previews/tok/opener-link" target="_blank" rel="opener">Opener link</a>
<button id="popup-login" onclick="window.open('/previews/tok/popup-login', 'auth', 'popup,width=400,height=320')">Popup login</button>
<script>
  addEventListener("message", event => {
    if (event.origin === location.origin) document.title = event.data
  })
</script>"#;

fn serve_relayed() -> (String, Arc<Mutex<Vec<String>>>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", server.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&requests);
    std::thread::spawn(move || {
        for mut connection in server.incoming().flatten() {
            let _ = connection.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&connection);
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut parts = request_line.split_whitespace();
            let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
                continue;
            };
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    content_length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body_bytes = vec![0u8; content_length];
            if content_length > 0 {
                let _ = reader.read_exact(&mut body_bytes);
            }
            let body = String::from_utf8_lossy(&body_bytes);
            if path != "/favicon.ico" {
                let entry = format!("{method} {path} {body}").trim().to_owned();
                log.lock().unwrap().push(entry);
            }
            let reply = if matches!(
                path,
                "/previews/tok/post-login"
                    | "/previews/tok/inline-named"
                    | "/previews/tok/opener-link"
                    | "/previews/tok/popup-login"
            ) {
                r#"<!doctype html><script>opener.postMessage(location.pathname, location.origin); requestAnimationFrame(() => window.close())</script>"#
            } else {
                RELAY_FORM_HTML
            };
            let _ = write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (origin, requests)
}

fn exercise_relayed(parent: ParentWindow, check_focus: impl Fn()) {
    let (origin, requests) = serve_relayed();
    let store = tempfile::tempdir().unwrap();
    let relay_prefix = format!("{origin}{RELAY_PREFIX}");
    let config = CreateConfig {
        parent,
        kind: ViewKind::WebPreview,
        data_store_identifier: StorageIdentity::new("trial-webkit", "webkit-relayed")
            .identifier("preview"),
        storage_directory: store.path().to_owned(),
        initial_url: format!("{relay_prefix}/form"),
        initial_mobile: None,
        restricted: true,
        initial_cookies: Vec::new(),
        allowed_path_prefix: None,
    };
    let mut view = EmbeddedWebView::create(config, Arc::new(|| {})).unwrap();
    view.set_popup_site_origin(Some(&relay_prefix), Some("http://project.test:3000"));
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
    let wait_loaded = |view: &mut EmbeddedWebView, what: &str| {
        until(what, || {
            view.poll_events()
                .into_iter()
                .find(|e| matches!(e, WebViewEvent::NavigationCompleted { success: true, .. }))
        });
    };
    wait_loaded(&mut view, "relayed form");
    for (step, y) in [("tab-link", 62.), ("tab-open", 98.), ("tab-inline", 134.)] {
        eprintln!("relayed {step}: stays in opener");
        let proof = op(&view, PageOp::Tree, None);
        let token = proof["document"].as_str().unwrap().to_owned();
        click(&view, &token, 60., y);
        wait_loaded(&mut view, step);
        assert!(
            view.take_popups().is_empty(),
            "{step} should stay in opener"
        );
    }
    let proof = op(&view, PageOp::Tree, None);
    let token = proof["document"].as_str().unwrap().to_owned();
    let keep = "Keep me 42";
    edit(&view, &proof["result"], &token, true, keep, keep);
    for (step, y, hide) in [
        ("post-login", 170., false),
        ("inline-named", 206., false),
        ("opener-link", 242., false),
        ("popup-login", 278., true),
    ] {
        eprintln!("relayed {step}: opens child popup (hide={hide})");
        if hide {
            view.set_visible(false);
            view.set_hidden_rendering(true).unwrap();
        }
        click(&view, &token, 60., y);
        let expected = format!("{RELAY_PREFIX}/{step}");
        until(step, || (view.title()? == expected).then_some(()));
        if hide {
            check_focus();
            view.set_hidden_rendering(false).unwrap();
            view.set_visible(true);
        }
        for (child, _) in view.take_popups() {
            let mut child = child;
            child.close();
        }
        let shown = op(&view, PageOp::Tree, Some(&token));
        assert!(
            shown["result"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|node| node["name"] == "Note" && node["value"] == keep),
            "{step} replaced caller form"
        );
    }
    let recorded = requests.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec![
            "GET /previews/tok/form",
            "GET /previews/tok/tab-link",
            "GET /previews/tok/tab-open",
            "GET /previews/tok/tab-inline",
            "POST /previews/tok/post-login proof=p1",
            "GET /previews/tok/inline-named",
            "GET /previews/tok/opener-link",
            "GET /previews/tok/popup-login",
        ]
    );
    view.close();
}
