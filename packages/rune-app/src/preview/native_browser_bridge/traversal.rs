use super::{
    Duration, Instant, NavKind, Navigation, PageOp, PlatformHost, Receiver, Value, Wake,
    WebViewError, bounded,
};
use rune::Tx;

impl Navigation {
    pub(super) fn step(&mut self, host: &PlatformHost, wake: &Wake) -> Step {
        let doc = host.document();
        let full_load = doc.navigation == self.first_navigation;
        if let Some(check) = &mut self.traversal {
            return check.poll(host, wake, self.kind, full_load);
        }
        if full_load
            || (doc.revision > self.initial_revision
                && self.expected_url.as_deref() == Some(doc.url.as_str()))
        {
            Step::Arrived
        } else {
            Step::Wait
        }
    }

    pub(super) fn schedule(&self, tx: &mut Tx) {
        let expires = self.request.expires;
        let wake = self
            .traversal
            .as_ref()
            .map_or(expires, |check| check.wake_at(expires));
        tx.wake_after(wake.saturating_duration_since(Instant::now()));
    }

    pub(super) fn issue(&self, host: &PlatformHost) -> bool {
        if !self.request.live() {
            return false;
        }
        #[cfg(test)]
        if host.history_for_test.is_some() {
            return true;
        }
        host.webview()
            .is_some_and(|view| view.traverse_history(self.kind == NavKind::Forward).is_ok())
    }
}

pub(super) enum Step {
    Wait,
    Issue,
    Arrived,
    Failed,
    Invalid,
}

/// One read at a time, owned by this request. A late callback can only reach
/// its own receiver, never the next traversal of the same view.
pub(super) struct Traversal {
    expected: Option<(i64, i64)>,
    webkit: Option<Value>,
    read: Option<Receiver<Result<String, WebViewError>>>,
    observed: u64,
    retry: Instant,
}

impl Traversal {
    pub(super) fn new() -> Self {
        Self {
            expected: None,
            webkit: None,
            read: None,
            observed: 0,
            retry: Instant::now(),
        }
    }

    pub(super) fn preparing(&self) -> bool {
        self.expected.is_none()
    }

    pub(super) fn wait_for_load(&mut self, expires: Instant) {
        // Completion changes the history generation and wakes a fresh read.
        self.read = None;
        self.retry = expires;
    }

    fn wake_at(&self, expires: Instant) -> Instant {
        if self.read.is_some() {
            expires
        } else {
            expires.min(self.retry.max(Instant::now() + Duration::from_millis(16)))
        }
    }

    fn position(&mut self, host: &PlatformHost, wake: &Wake) -> Option<Value> {
        let changes = host.document().history.changes;
        if self.read.is_none() {
            #[cfg(test)]
            if let Some(position) = &host.history_for_test {
                return Some(position.clone());
            }
            if self.observed == changes && Instant::now() < self.retry {
                return None;
            }
            let (sender, read) = bounded(1);
            let wake = wake.clone();
            let Some(view) = host.webview() else {
                return Some(Value::Null);
            };
            let op = PageOp::History {
                capture: self.preparing(),
            };
            let started = view.page_op(op, None, move |result| {
                let _ = sender.try_send(result);
                wake();
            });
            self.observed = changes;
            if started.is_err() {
                self.retry = Instant::now() + Duration::from_millis(100);
                return Some(Value::Null);
            }
            self.read = Some(read);
        }
        let result = match self.read.as_ref()?.try_recv() {
            Err(codenomad_client::TryRecvError::Empty) => return None,
            result => result,
        };
        self.read = None;
        if self.observed != changes {
            self.retry = Instant::now();
            return None;
        }
        self.retry = Instant::now() + Duration::from_millis(100);
        Some(
            result
                .ok()
                .and_then(Result::ok)
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default(),
        )
    }

    fn poll(&mut self, host: &PlatformHost, wake: &Wake, kind: NavKind, full_load: bool) -> Step {
        let Some(position) = self.position(host, wake) else {
            return Step::Wait;
        };
        if position["pending"] == true {
            return Step::Wait;
        }
        let (toward, reverse) = if kind == NavKind::Back {
            ("back", "forward")
        } else {
            ("forward", "back")
        };
        let current = position["current"].as_i64();
        let observed = position["url"]
            .as_str()
            .is_some_and(|url| host.document().observes(url));
        if let Some((from, to)) = self.expected {
            if position["dispatchFailed"] == true && current == Some(from) && !full_load {
                return Step::Failed;
            }
            if current != Some(to) || position[reverse].as_i64() != Some(from) {
                // A popstate witnessed at a different neighbour cannot prove
                // a later provisional move to the requested one.
                if current.is_some_and(|id| id != from && id != to)
                    && let Some(before) = &mut self.webkit
                    && webkit_arrived(before, &position["webkit"])
                {
                    before.clone_from(&position["webkit"]);
                }
                return if full_load { Step::Invalid } else { Step::Wait };
            }
            if !full_load
                && let Some(before) = &self.webkit
                && !webkit_arrived(before, &position["webkit"])
            {
                return Step::Wait;
            }
            // A popstate handler can rewrite B to C before SourceChanged(C) arrives.
            return if observed { Step::Arrived } else { Step::Wait };
        }
        let Some((from, to)) = current.zip(position[toward].as_i64()) else {
            return Step::Invalid;
        };
        if from == to || !observed {
            return Step::Invalid;
        }
        self.expected = Some((from, to));
        self.webkit = position.get("webkit").cloned();
        Step::Issue
    }
}

// WebKit moves its native cursor before dispatching the cancellable navigate event.
// In the original document, only the renderer can attest the committed entry.
fn webkit_arrived(before: &Value, after: &Value) -> bool {
    let Some(document) = before["document"].as_str() else {
        return false;
    };
    if after["document"] != document {
        return false;
    }
    matches!((before["pops"].as_u64(), after["pops"].as_u64()), (Some(start), Some(end)) if end > start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::WebViewEvent;
    use std::sync::Arc;

    #[test]
    fn webkit_requires_a_new_trusted_popstate_in_the_same_document() {
        let before = serde_json::json!({"document":"one","pops":2});
        let next = serde_json::json!({"document":"one","pops":3});
        let other = serde_json::json!({"document":"two","pops":3});
        assert!(!webkit_arrived(&before, &before));
        assert!(!webkit_arrived(&before, &other));
        assert!(!webkit_arrived(&Value::Null, &next));
        assert!(webkit_arrived(&before, &next));
    }

    #[test]
    fn webkit_provisional_cursor_waits_for_the_committed_entry_or_a_document_load() {
        let mut host = PlatformHost::preview_for_test("direct", "preview");
        let wake: Wake = Arc::new(|| {});
        let url = "https://same.test/step";
        host.document_mut().url = url.into();
        let mut check = Traversal::new();
        let mut read = |current, document: &str, pops, full_load| {
            host.history_for_test = Some(serde_json::json!({
                "back": 6, "current": current, "forward": 7, "url": url,
                "webkit": {"document": document, "pops": pops}
            }));
            check.poll(&host, &wake, NavKind::Back, full_load)
        };
        assert!(matches!(read(7, "doc", 0, false), Step::Issue));
        assert!(matches!(read(6, "doc", 0, false), Step::Wait));
        assert!(matches!(read(7, "doc", 0, false), Step::Wait));
        assert!(matches!(read(8, "doc", 1, false), Step::Wait));
        assert!(matches!(read(6, "doc", 1, false), Step::Wait));
        assert!(matches!(read(6, "other", 1, false), Step::Wait));
        assert!(matches!(read(6, "doc", 2, false), Step::Arrived));
        assert!(matches!(read(6, "other", 0, true), Step::Arrived));
    }

    #[test]
    fn late_history_cannot_confirm_after_a_second_move() {
        let mut host = PlatformHost::preview_for_test("direct", "preview");
        let wake: Wake = Arc::new(|| {});
        let (sender, read) = bounded(1);
        let mut traversal = Traversal::new();
        traversal.expected = Some((7, 6));
        traversal.read = Some(read);
        host.document_mut().url = "https://same.test/step".into();
        let arrived = r#"{"current":6,"forward":7,"url":"https://same.test/step"}"#.to_owned();
        sender.try_send(Ok(arrived)).unwrap();
        host.document_mut().observe(&WebViewEvent::HistoryChanged {
            can_go_back: true,
            can_go_forward: true,
        });
        assert!(matches!(
            traversal.poll(&host, &wake, NavKind::Back, false),
            Step::Wait
        ));
    }
}
