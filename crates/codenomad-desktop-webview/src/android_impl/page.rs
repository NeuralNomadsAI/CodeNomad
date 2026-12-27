//! Android `WebView` page automation. `WebViewHost` answers each request through `nativeOnResult`
//! and `poll_events` runs its callback on the application's thread. `Android` has no isolated
//! world: the reader and the history witness share the page's own.
use super::{
    JniHost, LocalRef, PlatformWebView, SLOTS, jni_clear_exception, new_jstring, with_host_call,
};
use crate::{PageOp, SnapshotCallback, ViewKind, WebViewError, android_reply, webkit_history};
use jni_sys::{JNI_FALSE, jlong, jmethodID, jvalue};
use std::{cell::RefCell, ptr, rc::Rc};

impl PlatformWebView {
    fn require_preview(&self) -> Result<(), WebViewError> {
        if self.closed || self.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        Ok(())
    }

    /// Sends one request, with the method's script if it takes one.
    fn request(
        &self,
        select: impl FnOnce(&JniHost) -> jmethodID,
        script: Option<&str>,
        callback: SnapshotCallback,
    ) -> Result<u64, WebViewError> {
        let request = self.requests.get() + 1;
        self.requests.set(request);
        self.pending.borrow_mut().insert(request, callback);
        let sent = with_host_call(select, |env, host_obj, method| unsafe {
            let script = match script.map(|text| new_jstring(env, text)) {
                Some(None) => return false,
                script => script.flatten(),
            };
            let Some(call_void) = (**env).CallVoidMethodA else {
                return false;
            };
            // A `(JJ)V` method reads the first two arguments only.
            let args = [
                jvalue {
                    j: self.generation as jlong,
                },
                jvalue {
                    j: request as jlong,
                },
                jvalue {
                    l: script.as_ref().map_or(ptr::null_mut(), LocalRef::raw),
                },
            ];
            call_void(env, host_obj, method, args.as_ptr());
            !jni_clear_exception(env)
        })
        .unwrap_or(false);
        if sent {
            Ok(request)
        } else {
            self.pending.borrow_mut().remove(&request);
            Err(WebViewError::RuntimeInitFailed)
        }
    }

    fn evaluate(&self, script: &str, callback: SnapshotCallback) -> Result<(), WebViewError> {
        let decode: SnapshotCallback = Box::new(move |reply: Result<String, WebViewError>| {
            callback(reply.and_then(|raw| android_reply::script_string(&raw)));
        });
        self.request(|h| h.evaluate, Some(script), decode).map(drop)
    }

    pub(crate) fn snapshot(&self, callback: SnapshotCallback) -> Result<(), WebViewError> {
        self.require_preview()?;
        self.evaluate(crate::SNAPSHOT_PROGRAM, callback)
    }

    pub(crate) fn page_op(
        &self,
        op: PageOp,
        expected_document: Option<&str>,
        callback: SnapshotCallback,
    ) -> Result<(), WebViewError> {
        self.require_preview()?;
        match op {
            PageOp::Screenshot => self.request(|h| h.screenshot, None, callback).map(drop),
            PageOp::History { capture } => self.read_history(capture, callback),
            op => self.evaluate(
                &crate::page::webkit_script(&op, expected_document)?,
                callback,
            ),
        }
    }

    fn read_history(&self, capture: bool, callback: SnapshotCallback) -> Result<(), WebViewError> {
        let list = Rc::new(RefCell::new(None));
        let received = Rc::clone(&list);
        let receive: SnapshotCallback = Box::new(move |reply: Result<String, WebViewError>| {
            *received.borrow_mut() = reply.ok();
        });
        self.request(|h| h.history, None, receive)?;
        let history = Rc::clone(&self.history);
        // Replies arrive in request order: the native list, then the document witness.
        self.evaluate(
            webkit_history::SCRIPT,
            Box::new(move |witness| {
                let Some(entries) = list
                    .take()
                    .and_then(|raw| android_reply::history_entries(&raw))
                else {
                    return callback(Err(WebViewError::RuntimeInitFailed));
                };
                let position = history.borrow_mut().snapshot(
                    capture,
                    entries,
                    android_reply::same_position,
                    |entry| Some(entry.1.clone()),
                );
                let (_, finish) = webkit_history::with_witness(position, callback);
                finish(witness);
            }),
        )
    }

    pub(crate) fn traverse_history(&self, forward: bool) -> Result<(), WebViewError> {
        self.require_preview()?;
        // Rune calls on the UI thread, where `history` replies before returning.
        let request = self.request(|h| h.history, None, Box::new(|_| {}))?;
        self.pending.borrow_mut().remove(&request);
        let entries = SLOTS
            .lock()
            .ok()
            .and_then(|mut slots| {
                let results = &mut slots.get_mut(&self.generation)?.results;
                let index = results.iter().position(|(id, _)| *id == request)?;
                results.remove(index).1
            })
            .and_then(|raw| android_reply::history_entries(&raw))
            .ok_or(WebViewError::NavigationFailed)?;
        self.history
            .borrow()
            .destination(
                forward,
                |offset| entries[(offset + 1) as usize].clone(),
                PartialEq::eq,
            )
            .ok_or(WebViewError::NavigationFailed)?;
        let issued = with_host_call(
            |h| h.traverse_history,
            |env, host_obj, method| unsafe {
                let Some(call_boolean) = (**env).CallBooleanMethodA else {
                    return false;
                };
                let args = [
                    jvalue {
                        j: self.generation as jlong,
                    },
                    jvalue {
                        i: if forward { 1 } else { -1 },
                    },
                ];
                let issued = call_boolean(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env) && issued != JNI_FALSE
            },
        )
        .unwrap_or(false);
        if issued {
            Ok(())
        } else {
            Err(WebViewError::NavigationFailed)
        }
    }

    /// Runs the callbacks of `replies` on this thread.
    pub(super) fn deliver(&self, replies: Vec<(u64, Option<String>)>) {
        for (request, value) in replies {
            let callback = self.pending.borrow_mut().remove(&request);
            if let Some(callback) = callback {
                callback(value.ok_or(WebViewError::RuntimeInitFailed));
            }
        }
    }

    pub(super) fn fail_pending(&self) {
        for (_, callback) in self.pending.take() {
            callback(Err(WebViewError::RuntimeInitFailed));
        }
    }

    pub(crate) fn title(&self) -> Option<String> {
        SLOTS.lock().ok()?.get(&self.generation)?.title.clone()
    }

    pub(crate) fn read_diagnostics(&self, _after: u64) -> Result<String, WebViewError> {
        Err(WebViewError::UnsupportedPlatform)
    }

    pub(crate) fn restart_diagnostics(&self) {}
}
