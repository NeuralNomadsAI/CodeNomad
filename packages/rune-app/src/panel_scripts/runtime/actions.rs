use std::sync::{Arc, Mutex};

use codenomad_panel_script::Completer;
use rune::Tx;

use crate::{State, backend::Backend};

/// What a running panel asked that only the window can do.
pub(in crate::panel_scripts) enum LinkTarget {
    Url(String),
    File { path: String, line: Option<u32> },
    Preview(String),
    Sidecar(Box<(codenomad_client::sidecars::SideCar, Backend)>),
}

pub(in crate::panel_scripts) enum Request {
    Prefill(Option<String>, String, Completer),
    Show(String),
    OpenWorkItem(String, Completer),
    CopyText(String, Completer),
    OpenLink(LinkTarget, Completer),
    ConfirmWorktree(super::super::confirmation::Pending),
}

pub(super) const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;
pub(super) const LINK_OPEN_COOLDOWN_MS: u64 = 1_000;

/// Monotonic milliseconds for link rate-limiting (immune to wall-clock steps backwards).
pub(super) fn monotonic_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let perf = js_sys::Reflect::get(&js_sys::global(), &"performance".into()).ok();
        let ms = perf
            .and_then(|p| {
                let now_fn = js_sys::Reflect::get(&p, &"now".into()).ok()?;
                let func: js_sys::Function = now_fn.dyn_into().ok()?;
                func.call0(&p).ok()?.as_f64()
            })
            .unwrap_or_else(js_sys::Date::now);
        if ms.is_finite() && ms >= 0.0 {
            ms as u64
        } else {
            0
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        EPOCH
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis() as u64
    }
}

pub(super) fn valid_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return None;
    }
    Some(parsed.to_string())
}

pub(super) fn valid_workspace_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.contains(['\0', '\r', '\n'])
        || trimmed.starts_with(['/', '\\'])
    {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let mut segments = Vec::new();
    for part in trimmed.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        segments.push(part);
    }
    if segments.is_empty() {
        return None;
    }
    Some(segments.join("/"))
}

pub(in crate::panel_scripts) fn open_panel_link(
    s: &mut State,
    target: LinkTarget,
    done: Completer,
    tx: &mut Tx,
) {
    match target {
        LinkTarget::Url(url) => open_work_item::<State>(&url, done, tx),
        LinkTarget::File { path, line } => {
            let scope = crate::git::file_link_scope(s)
                .map(|(backend, host)| (backend.clone(), host.to_owned()));
            let line_target =
                line.map(
                    |line| rune_theme_codenomad::markdown::bare_paths::FileLineTarget {
                        start_line: line as usize,
                        start_col: None,
                        end_line: None,
                    },
                );
            let opened = scope.is_some_and(|(backend, host)| {
                crate::files::open_session_path_at(s, &backend, host, path, line_target)
            });
            done.complete(if opened { "opened" } else { "unavailable" });
        }
        LinkTarget::Preview(url) => {
            let Some(sid) = crate::preview::active_session_id(s) else {
                done.complete("unavailable");
                return;
            };
            if codenomad_client::previews::normalize_url(&url).is_err() {
                done.complete("invalid");
                return;
            }
            let tab_key = crate::preview::active_tab_key(s);
            crate::preview::open_session_preview(s, &sid, &tab_key, Some(&url), None, tx);
            done.complete(if crate::preview::is_open_for_session(s, &sid, &tab_key) {
                "opened"
            } else {
                "unavailable"
            });
        }
        LinkTarget::Sidecar(target) => {
            let (sidecar, backend) = *target;
            let opened = crate::launcher::device_tabs::open_sidecar_link(s, sidecar, backend, tx);
            done.complete(if opened { "opened" } else { "unavailable" });
        }
    }
}

pub(in crate::panel_scripts) fn copy_text<S: 'static>(text: String, done: Completer, tx: &mut Tx) {
    crate::chat::tools::children::note_clipboard_write();
    let slot = Arc::new(Mutex::new(Some(done)));
    tx.copy_then(text, move |_: &mut S, result, _| {
        if let Some(done) = slot.lock().unwrap().take() {
            done.complete(if result.is_ok() {
                "copied"
            } else {
                "unavailable"
            });
        }
    });
}

pub(in crate::panel_scripts) fn open_work_item<S: 'static>(
    url: &str,
    done: Completer,
    tx: &mut Tx,
) {
    let slot = Arc::new(Mutex::new(Some(done)));
    let callback_slot = slot.clone();
    let launched = tx.open_url_then(url, move |_: &mut S, result, _| {
        if let Some(done) = callback_slot.lock().unwrap().take() {
            done.complete(if result.is_ok() {
                "opened"
            } else {
                "unavailable"
            });
        }
    });
    if launched.is_err()
        && let Some(done) = slot.lock().unwrap().take()
    {
        done.complete("unavailable");
    }
}

pub(super) fn local_clock_ms(ms: i64) -> Option<(i32, i32, i32, i32, i32)> {
    #[cfg(target_arch = "wasm32")]
    {
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
        if date.get_time().is_nan() {
            return None;
        }
        Some((
            date.get_full_year() as i32,
            date.get_month() as i32 + 1,
            date.get_date() as i32,
            date.get_hours() as i32,
            date.get_minutes() as i32,
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        codenomad_host_process::local_clock(ms.div_euclid(1000))
    }
}

pub(super) fn cancel_requests(requests: Vec<Request>) {
    for request in requests {
        match request {
            Request::Prefill(.., done) => done.complete("cancelled"),
            Request::Show(_) => {}
            Request::OpenWorkItem(_, done)
            | Request::CopyText(_, done)
            | Request::OpenLink(_, done) => done.complete("unavailable"),
            Request::ConfirmWorktree(pending) => pending.refuse("changed"),
        }
    }
}
