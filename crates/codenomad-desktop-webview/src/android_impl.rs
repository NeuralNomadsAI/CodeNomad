//! Android `android.webkit.WebView` JNI bridge backing `ai.neuralnomads.codenomad.rune.WebViewHost`.
//!
//! `CodeNomadActivity` attaches the Kotlin `WebViewHost` after loading `libmain.so`, supplying the
//! `JavaVM*`, display density, and lifecycle callbacks. All Android UI operations are dispatched to
//! the Android UI thread by `WebViewHost`; each view is named by its monotonic `generation`.
mod callbacks;
mod jni;
mod page;
#[cfg(test)]
mod tests;
mod view;

pub use jni::{LocalRef, jni_clear_exception, jni_method, new_jstring, read_jstring, with_jni_env};
pub(crate) use view::PlatformWebView;

use crate::{Wake, WebViewEvent, sidecar_url_allowed, site_url_allowed};
use jni_sys::{JNIEnv, JavaVM, jmethodID, jobject};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static DISPLAY_DENSITY_BITS: AtomicU64 = AtomicU64::new(0);
static HOST: Mutex<Option<JniHost>> = Mutex::new(None);
/// The live views by generation.
static SLOTS: Mutex<BTreeMap<u64, Slot>> = Mutex::new(BTreeMap::new());

struct JniHost {
    vm: *mut JavaVM,
    obj: jobject,
    open: jmethodID,
    navigate: jmethodID,
    load_html: jmethodID,
    set_bounds: jmethodID,
    set_visible: jmethodID,
    go_back: jmethodID,
    go_forward: jmethodID,
    reload: jmethodID,
    close: jmethodID,
    evaluate: jmethodID,
    screenshot: jmethodID,
    history: jmethodID,
    traverse_history: jmethodID,
    set_popup_origin: jmethodID,
}

// SAFETY: `JavaVM*`, JNI global references, and cached `jmethodID`s are process-wide and safe to
// share across threads when used through a thread-attached `JNIEnv*` and synchronized by `HOST`.
unsafe impl Send for JniHost {}
unsafe impl Sync for JniHost {}

struct Slot {
    restricted: bool,
    allowed_sidecar_scope: Option<(String, String)>,
    current_origin: Option<String>,
    events: VecDeque<WebViewEvent>,
    /// Replies to requests, `None` for a failure, until `poll_events`.
    results: Vec<(u64, Option<String>)>,
    title: Option<String>,
    wake: Wake,
}

impl Slot {
    fn push_event(&mut self, event: WebViewEvent) {
        if self.events.len() >= 128 {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    fn url_allowed_for_view(&self, uri: &str) -> bool {
        if let Some((origin, prefix)) = &self.allowed_sidecar_scope {
            sidecar_url_allowed(uri, origin, prefix)
        } else {
            site_url_allowed(uri, self.current_origin.as_deref())
        }
    }
}

/// Acquires the current thread's `JNIEnv*`, promotes the host `GlobalRef` to an owned `LocalRef`
/// while holding `HOST`, releases `HOST`, and runs `f`. This prevents `nativeDetach` from calling
/// `DeleteGlobalRef` out from under an in-flight JNI call while avoiding holding `HOST` across
/// Java method execution.
fn with_host_call<R>(
    select: impl FnOnce(&JniHost) -> jmethodID,
    f: impl FnOnce(*mut JNIEnv, jobject, jmethodID) -> R,
) -> Option<R> {
    let vm = HOST.lock().ok()?.as_ref()?.vm;
    let call = |env: *mut JNIEnv| {
        let (local_host, method) = {
            let guard = HOST.lock().ok()?;
            let host = guard.as_ref()?;
            if host.obj.is_null() {
                return None;
            }
            // SAFETY: `env` is attached to the current thread and `host.obj` is a live `GlobalRef`
            // protected by `HOST` against concurrent `DeleteGlobalRef` in `nativeDetach`.
            let local = unsafe {
                let new_local = (**env).NewLocalRef?;
                let raw = new_local(env, host.obj);
                if raw.is_null() {
                    let _ = jni_clear_exception(env);
                    return None;
                }
                LocalRef::new(env, raw)
            };
            (local, select(host))
        };
        Some(f(env, local_host.raw(), method))
    };
    // SAFETY: `vm` is the live `JavaVM*` `nativeAttach` stored with the host.
    unsafe { with_jni_env(vm, call) }.flatten()
}

/// Returns the live Android display density reported by `WebViewHost`, if available.
pub fn android_density() -> Option<f64> {
    let bits = DISPLAY_DENSITY_BITS.load(Ordering::Acquire);
    (bits != 0).then(|| f64::from_bits(bits))
}
