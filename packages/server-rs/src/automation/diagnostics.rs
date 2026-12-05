//! The server's own recent panics and internal errors, with file and line, for the runtime
//! diagnostics of `codenomad.inspect` (renderer console and host logs come from the host side).
use std::{
    collections::VecDeque,
    panic::{self, Location, PanicHookInfo},
    sync::{Mutex, Once},
};

use serde_json::{Value, json};

const KEPT: usize = 32;
const TEXT: usize = 2048;
static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct TestCapture(std::sync::Arc<Mutex<Vec<String>>>);

#[cfg(test)]
impl TestCapture {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn snapshot(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn scope_sync<R>(&self, f: impl FnOnce() -> R) -> R {
        TEST_CAPTURE.sync_scope(self.clone(), f)
    }

    pub(crate) async fn scope<F: std::future::Future>(&self, f: F) -> F::Output {
        TEST_CAPTURE.scope(self.clone(), f).await
    }
}

tokio::task_local! {
    static SUPPRESSED: ();
    #[cfg(test)]
    static TEST_CAPTURE: TestCapture;
}

fn record(text: String) {
    crate::host::log_file::error("app", &text);
    let text = match text.char_indices().nth(TEXT - 3) {
        Some((at, _)) if text.chars().count() > TEXT => format!("{}...", &text[..at]),
        _ => text,
    };
    #[cfg(test)]
    let _ = TEST_CAPTURE.try_with(|sink| sink.0.lock().unwrap_or_else(|e| e.into_inner()).push(text.clone()));
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    if recent.len() == KEPT {
        recent.pop_front();
    }
    recent.push_back(text);
}

#[cfg(test)]
pub(crate) fn test_capture_current() -> Option<TestCapture> {
    TEST_CAPTURE.try_with(Clone::clone).ok()
}

#[cfg(test)]
pub(crate) fn with_test_capture_sync<R>(capture: Option<TestCapture>, f: impl FnOnce() -> R) -> R {
    match capture {
        Some(capture) => capture.scope_sync(f),
        None => f(),
    }
}

#[cfg(test)]
pub(crate) async fn with_test_capture<F: std::future::Future>(capture: Option<TestCapture>, f: F) -> F::Output {
    match capture {
        Some(capture) => capture.scope(f).await,
        None => f.await,
    }
}

pub fn is_suppressed() -> bool {
    SUPPRESSED.try_with(|_| ()).is_ok() || crate::worktrees::linked::AUTOMATION_OWNERSHIP_PROBE.try_with(|_| ()).is_ok()
}

pub fn suppress_sync<R>(f: impl FnOnce() -> R) -> R {
    SUPPRESSED.sync_scope((), f)
}

pub async fn suppress<F: std::future::Future>(f: F) -> F::Output {
    SUPPRESSED.scope((), f).await
}

/// Keeps the default hook (stderr), adds the panic with its location and, with
/// `RUST_BACKTRACE=1` and line tables, this crate's frames.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            record(panic_text(info));
            previous(info);
        }));
    });
}

fn panic_text(info: &PanicHookInfo) -> String {
    let payload = info.payload();
    let message = payload.downcast_ref::<&str>().copied().or(payload.downcast_ref::<String>().map(String::as_str));
    let at = info.location().map_or_else(|| "unknown location".into(), |l| format!("{}:{}", l.file(), l.line()));
    let mut text = format!("Rust server panic at {at}: {}", message.unwrap_or("non-text payload"));
    let trace = std::backtrace::Backtrace::capture().to_string();
    let mut frames = Vec::new();
    let mut lines = trace.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some((_, symbol)) = line.split_once(": ").filter(|(_, s)| s.starts_with("codenomad_rs::")) else {
            continue;
        };
        if symbol.starts_with("codenomad_rs::automation::diagnostics") {
            continue;
        }
        let place = lines.clone().next().and_then(|l| l.strip_prefix("at ")).unwrap_or("?");
        frames.push(format!("{symbol} ({place})"));
    }
    if !frames.is_empty() {
        text.push_str(&format!("; backtrace: {}", frames.into_iter().take(8).collect::<Vec<_>>().join(" < ")));
    }
    text
}

/// A 5xx refusal other than "not implemented", at its call site.
pub fn error(status: u16, message: &str, at: &Location) {
    // Swallowed probes and developer discovery translate internal failures into non-5xx
    // outcomes; the internal error is never the response. Panics still go through the hook.
    if status >= 500 && status != 501 && !is_suppressed() {
        record(format!("Rust server error {status} at {}:{}: {message}", at.file(), at.line()));
    }
}

pub fn record_response_error(err: &crate::Error, at: &Location) {
    let message = err.1.0.get("error").and_then(Value::as_str).unwrap_or("Internal server error");
    error(err.0.as_u16(), message, at);
}

/// `inspect` results: the host's last 32 logs, then this server's diagnostics.
pub fn extend(inspection: &mut Value, host_logs: &Value) {
    let Some(list) = inspection.get_mut("diagnostics").and_then(Value::as_array_mut) else { return };
    let logs = host_logs.as_array().map_or(&[][..], Vec::as_slice);
    list.extend(logs[logs.len().saturating_sub(KEPT)..].iter().cloned());
    let recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    list.extend(recent.iter().map(|text| json!({ "level": "error", "text": text })));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panics_and_internal_errors_reach_inspection_diagnostics_with_their_line() {
        install();
        let line = line!() + 1;
        let _ = panic::catch_unwind(|| panic!("diagnostics fixture panic"));
        let _ = crate::error(axum::http::StatusCode::BAD_GATEWAY, "diagnostics fixture error");
        let _ = crate::error(axum::http::StatusCode::NOT_IMPLEMENTED, "diagnostics fixture skipped");
        crate::worktrees::linked::AUTOMATION_OWNERSHIP_PROBE.sync_scope((), || {
            let _ = crate::error(axum::http::StatusCode::SERVICE_UNAVAILABLE, "diagnostics fixture pending");
        });
        let mut inspection = json!({ "diagnostics": [{ "level": "log", "text": "renderer" }] });
        let host: Vec<Value> = (0..40).map(|i| json!({ "level": "error", "text": format!("host {i}") })).collect();
        extend(&mut inspection, &json!(host));
        let texts: Vec<String> =
            inspection["diagnostics"].as_array().unwrap().iter().map(|d| d["text"].as_str().unwrap().into()).collect();
        assert_eq!(texts[0], "renderer");
        assert_eq!(texts[1], "host 8");
        let file = file!();
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with(&format!("Rust server panic at {file}:{line}: diagnostics fixture panic")))
        );
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Rust server error 502 at src") && t.ends_with(": diagnostics fixture error"))
        );
        assert!(!texts.iter().any(|t| t.contains("fixture skipped")));
        assert!(!texts.iter().any(|t| t.contains("fixture pending")));
        let marker = "diagnostics-truncate-marker:";
        record(format!("{marker}{}", "x".repeat(5000)));
        let truncated = RECENT
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.starts_with(marker))
            .cloned()
            .expect("truncated diagnostic marker must be recorded in RECENT");
        assert_eq!(truncated.chars().count(), TEXT);
        assert!(truncated.ends_with("..."));
    }

    #[tokio::test]
    async fn suppress_scopes_silence_5xx_and_wrappers_track_caller() {
        let capture = TestCapture::new();
        let (upstream_line, pre_dispatch_line) = capture
            .scope(async {
                suppress_sync(|| {
                    let _ = crate::error(axum::http::StatusCode::BAD_GATEWAY, "diagnostics fixture suppressed sync");
                });
                suppress(async {
                    let _ = crate::error(axum::http::StatusCode::BAD_GATEWAY, "diagnostics fixture suppressed async");
                })
                .await;
                let upstream_line = line!() + 1;
                let _ = crate::opencode::upstream_error();
                let pre_dispatch_line = line!() + 1;
                let _ = crate::opencode::pre_dispatch_unavailable();
                (upstream_line, pre_dispatch_line)
            })
            .await;
        let added = capture.snapshot();
        let file = file!();
        assert_eq!(
            added,
            vec![
                format!("Rust server error 502 at {file}:{upstream_line}: Workspace instance proxy failed"),
                format!("Rust server error 502 at {file}:{pre_dispatch_line}: opencode_unavailable_before_send"),
            ],
            "only unsuppressed 5xx wrapper calls should be captured at their real call sites"
        );
    }
}
