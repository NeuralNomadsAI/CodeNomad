use super::{
    HOST, JniHost, SLOTS, Slot, callbacks::keep_jni_symbols, jni::build_cookie_array,
    jni_clear_exception, new_jstring, with_host_call,
};
use crate::{
    Bounds, CreateConfig, ParentWindow, SnapshotCallback, ViewKind, Wake, WebViewError,
    WebViewEvent, android_reply, extract_origin, webkit_history,
};
use jni_sys::{JNI_FALSE, JNI_TRUE, jint, jlong, jmethodID, jvalue};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

pub(crate) struct PlatformWebView {
    pub(super) generation: u64,
    pub(super) kind: ViewKind,
    last_bounds: Option<Bounds>,
    visible: bool,
    rendering: Cell<bool>,
    /// The relay prefix and logical origin Kotlin holds; empty without a site.
    popup_origin: (String, String),
    pub(super) closed: bool,
    pub(super) requests: Cell<u64>,
    pub(super) pending: RefCell<HashMap<u64, SnapshotCallback>>,
    pub(super) history: Rc<RefCell<webkit_history::History<android_reply::Entry>>>,
    pub(super) step_failed: RefCell<Rc<Cell<bool>>>,
}

impl PlatformWebView {
    pub(crate) fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        keep_jni_symbols();
        let ParentWindow::Android = config.parent else {
            return Err(WebViewError::InvalidWindowHandle);
        };
        if HOST
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|_| ()))
            .is_none()
        {
            return Err(WebViewError::RuntimeInitFailed);
        }

        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        let initial_origin = extract_origin(&config.initial_url);
        let allowed_sidecar_scope = config.allowed_path_prefix.as_ref().and_then(|prefix| {
            initial_origin
                .clone()
                .map(|origin| (origin, prefix.clone()))
        });

        {
            let Ok(mut slots) = SLOTS.lock() else {
                return Err(WebViewError::RuntimeInitFailed);
            };
            let slot = Slot {
                restricted: config.restricted,
                allowed_sidecar_scope: allowed_sidecar_scope.clone(),
                current_origin: initial_origin,
                events: VecDeque::new(),
                results: Vec::new(),
                title: None,
                wake,
            };
            slots.insert(generation, slot);
        }

        let view = Self {
            generation,
            kind: config.kind,
            last_bounds: None,
            visible: false,
            rendering: Cell::new(config.kind != ViewKind::WebPreview),
            popup_origin: Default::default(),
            closed: false,
            requests: Cell::new(0),
            pending: RefCell::default(),
            history: Rc::default(),
            step_failed: RefCell::default(),
        };
        // The offline reader attaches its own WebView on the first load_html.
        if view.kind == ViewKind::OfflineHtml {
            return Ok(view);
        }

        let (allowed_origin, allowed_prefix) = match allowed_sidecar_scope {
            Some((o, p)) => (o, p),
            None => (String::new(), String::new()),
        };
        // The agent's history witness, for previews only.
        let history_script = if config.kind == ViewKind::WebPreview {
            webkit_history::SCRIPT
        } else {
            ""
        };

        let dispatched = with_host_call(
            |h| h.open,
            |env, host_obj, method| unsafe {
                let Some(url_str) = new_jstring(env, &config.initial_url) else {
                    return false;
                };
                let Some(origin_str) = new_jstring(env, &allowed_origin) else {
                    return false;
                };
                let Some(prefix_str) = new_jstring(env, &allowed_prefix) else {
                    return false;
                };
                let Some(cookies_arr) = build_cookie_array(env, &config.initial_cookies) else {
                    return false;
                };
                let Some(script_str) = new_jstring(env, history_script) else {
                    return false;
                };
                let Some(call_void) = (**env).CallVoidMethodA else {
                    return false;
                };
                let args = [
                    jvalue {
                        j: generation as jlong,
                    },
                    jvalue { l: url_str.raw() },
                    jvalue {
                        z: if config.restricted {
                            JNI_TRUE
                        } else {
                            JNI_FALSE
                        },
                    },
                    jvalue {
                        z: if config.kind == ViewKind::SideCar {
                            JNI_TRUE
                        } else {
                            JNI_FALSE
                        },
                    },
                    jvalue {
                        l: origin_str.raw(),
                    },
                    jvalue {
                        l: prefix_str.raw(),
                    },
                    jvalue {
                        l: cookies_arr.raw(),
                    },
                    jvalue {
                        l: script_str.raw(),
                    },
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
        .unwrap_or(false);

        if !dispatched {
            remove_slot(generation);
            return Err(WebViewError::RuntimeInitFailed);
        }

        Ok(view)
    }

    pub(crate) fn set_bounds(&mut self, bounds: Bounds, _scale: f64) -> Result<(), WebViewError> {
        if self.closed || self.last_bounds == Some(bounds) {
            return Ok(());
        }
        let ok = with_host_call(
            |h| h.set_bounds,
            |env, host_obj, method| unsafe {
                let Some(call_void) = (**env).CallVoidMethodA else {
                    return false;
                };
                let args = [
                    jvalue {
                        j: self.generation as jlong,
                    },
                    jvalue {
                        i: bounds.x as jint,
                    },
                    jvalue {
                        i: bounds.y as jint,
                    },
                    jvalue {
                        i: bounds.width as jint,
                    },
                    jvalue {
                        i: bounds.height as jint,
                    },
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
        .unwrap_or(false);
        if ok {
            self.last_bounds = Some(bounds);
        }
        Ok(())
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.set_presentation(visible, visible || self.kind != ViewKind::WebPreview);
    }

    pub(crate) fn set_presentation(&mut self, visible: bool, rendering: bool) {
        if self.closed || (self.visible == visible && self.rendering.get() == rendering) {
            return;
        }
        if self.update_visibility(visible, rendering).is_ok() {
            self.visible = visible;
        }
    }

    pub(crate) fn set_hidden_rendering(&self, active: bool) -> Result<(), WebViewError> {
        if self.closed
            || self.visible
            || self.kind != ViewKind::WebPreview
            || self.rendering.get() == active
        {
            return Ok(());
        }
        self.update_visibility(false, active)
    }

    fn update_visibility(&self, visible: bool, rendering: bool) -> Result<(), WebViewError> {
        let ok = with_host_call(
            |h| h.set_visible,
            |env, host_obj, method| unsafe {
                let Some(call_void) = (**env).CallVoidMethodA else {
                    return false;
                };
                let args = [
                    jvalue {
                        j: self.generation as jlong,
                    },
                    jvalue {
                        z: if visible { JNI_TRUE } else { JNI_FALSE },
                    },
                    jvalue {
                        z: if rendering { JNI_TRUE } else { JNI_FALSE },
                    },
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
        .unwrap_or(false);
        if !ok {
            return Err(WebViewError::RuntimeInitFailed);
        }
        self.rendering.set(rendering);
        Ok(())
    }

    pub(crate) fn set_popup_site_origin(
        &mut self,
        relay_prefix: Option<&str>,
        logical_origin: Option<&str>,
    ) {
        let prefix = relay_prefix.unwrap_or_default();
        let origin = logical_origin.unwrap_or_default();
        if self.closed || (self.popup_origin.0 == prefix && self.popup_origin.1 == origin) {
            return;
        }
        let ok = with_host_call(
            |h| h.set_popup_origin,
            |env, host_obj, method| unsafe {
                let (Some(prefix), Some(origin), Some(call_void)) = (
                    new_jstring(env, prefix),
                    new_jstring(env, origin),
                    (**env).CallVoidMethodA,
                ) else {
                    return false;
                };
                let args = [
                    jvalue {
                        j: self.generation as jlong,
                    },
                    jvalue { l: prefix.raw() },
                    jvalue { l: origin.raw() },
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
        .unwrap_or(false);
        if ok {
            self.popup_origin = (prefix.to_owned(), origin.to_owned());
        }
    }

    pub(crate) fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        if self.closed {
            return Ok(());
        }
        {
            let Ok(mut slots) = SLOTS.lock() else {
                return Err(WebViewError::NavigationFailed);
            };
            let Some(slot) = slots.get_mut(&self.generation) else {
                return Ok(());
            };
            if !slot.url_allowed_for_view(url) {
                return Err(WebViewError::InvalidUrl);
            }
            slot.current_origin = extract_origin(url);
        }
        self.call_string(|h| h.navigate, url)
    }

    pub(crate) fn load_html(&mut self, html: &str) -> Result<(), WebViewError> {
        if self.closed || self.kind != ViewKind::OfflineHtml {
            return Err(WebViewError::InvalidUrl);
        }
        self.call_string(|h| h.load_html, html)
    }

    fn call_string(
        &self,
        select: impl FnOnce(&JniHost) -> jmethodID,
        text: &str,
    ) -> Result<(), WebViewError> {
        let ok = with_host_call(select, |env, host_obj, method| unsafe {
            let Some(value) = new_jstring(env, text) else {
                return false;
            };
            let Some(call_void) = (**env).CallVoidMethodA else {
                return false;
            };
            let args = [
                jvalue {
                    j: self.generation as jlong,
                },
                jvalue { l: value.raw() },
            ];
            call_void(env, host_obj, method, args.as_ptr());
            !jni_clear_exception(env)
        })
        .unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err(WebViewError::NavigationFailed)
        }
    }

    fn call_generation_only(&self, select: impl FnOnce(&JniHost) -> jmethodID) {
        if self.closed {
            return;
        }
        let _ = with_host_call(select, |env, host_obj, method| unsafe {
            if let Some(call_void) = (**env).CallVoidMethodA {
                let args = [jvalue {
                    j: self.generation as jlong,
                }];
                call_void(env, host_obj, method, args.as_ptr());
                let _ = jni_clear_exception(env);
            }
        });
    }

    pub(crate) fn go_back(&mut self) {
        self.call_generation_only(|h| h.go_back);
    }

    pub(crate) fn go_forward(&mut self) {
        self.call_generation_only(|h| h.go_forward);
    }

    pub(crate) fn reload(&mut self) {
        self.call_generation_only(|h| h.reload);
    }

    pub(crate) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        let (events, replies) = {
            let Ok(mut slots) = SLOTS.lock() else {
                return Vec::new();
            };
            let Some(slot) = slots.get_mut(&self.generation) else {
                return Vec::new();
            };
            (
                slot.events.drain(..).collect(),
                std::mem::take(&mut slot.results),
            )
        };
        self.deliver(replies);
        events
    }

    pub(crate) fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        remove_slot(self.generation);
        let _ = with_host_call(
            |h| h.close,
            |env, host_obj, method| unsafe {
                if let Some(call_void) = (**env).CallVoidMethodA {
                    let args = [jvalue {
                        j: self.generation as jlong,
                    }];
                    call_void(env, host_obj, method, args.as_ptr());
                    let _ = jni_clear_exception(env);
                }
            },
        );
        self.fail_pending();
    }
}

fn remove_slot(generation: u64) {
    let slot = SLOTS
        .lock()
        .ok()
        .and_then(|mut slots| slots.remove(&generation));
    // Its wake drops outside the lock.
    drop(slot);
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}
