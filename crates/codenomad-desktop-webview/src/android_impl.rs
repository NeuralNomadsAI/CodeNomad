//! Android `android.webkit.WebView` JNI bridge backing `ai.neuralnomads.codenomad.rune.WebViewHost`.
//!
//! `CodeNomadActivity` attaches the Kotlin `WebViewHost` after loading `libmain.so`, supplying the
//! `JavaVM*`, display density, and lifecycle callbacks. All Android UI operations are dispatched to
//! the Android UI thread by `WebViewHost` and fenced by a monotonic `generation` token.
use crate::{
    Bounds, CookieSeed, CreateConfig, ParentWindow, Wake, WebViewError, WebViewEvent,
    extract_origin, is_allowed_navigation_url, is_private_preview_url, sidecar_url_allowed,
    site_url_allowed,
};
use jni_sys::{
    JNI_EDETACHED, JNI_FALSE, JNI_OK, JNI_TRUE, JNI_VERSION_1_6, JNIEnv, JavaVM, jboolean, jclass,
    jfloat, jint, jlong, jmethodID, jobject, jobjectArray, jsize, jstring, jvalue,
};
use std::{
    collections::VecDeque,
    ffi::{CStr, CString, c_void},
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const EVENT_READY: jint = 1;
const EVENT_INIT_FAILED: jint = 2;
const EVENT_NAVIGATION_STARTING: jint = 3;
const EVENT_SOURCE_CHANGED: jint = 4;
const EVENT_NAVIGATION_COMPLETED: jint = 5;
const EVENT_HISTORY_CHANGED: jint = 6;
const EVENT_NEW_WINDOW_REQUESTED: jint = 7;

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
static DISPLAY_DENSITY_BITS: AtomicU64 = AtomicU64::new(0);
static HOST: Mutex<Option<JniHost>> = Mutex::new(None);
static ACTIVE: Mutex<Option<ActiveView>> = Mutex::new(None);

struct JniHost {
    vm: *mut JavaVM,
    obj: jobject,
    open: jmethodID,
    navigate: jmethodID,
    set_bounds: jmethodID,
    set_visible: jmethodID,
    go_back: jmethodID,
    go_forward: jmethodID,
    reload: jmethodID,
    close: jmethodID,
}

// SAFETY: `JavaVM*`, JNI global references, and cached `jmethodID`s are process-wide and safe to
// share across threads when used through a thread-attached `JNIEnv*` and synchronized by `HOST`.
unsafe impl Send for JniHost {}
unsafe impl Sync for JniHost {}

struct ActiveView {
    generation: u64,
    restricted: bool,
    allowed_sidecar_scope: Option<(String, String)>,
    current_origin: Option<String>,
    events: VecDeque<WebViewEvent>,
    wake: Wake,
}

impl ActiveView {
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

struct DetachGuard(*mut JavaVM);

impl Drop for DetachGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the live process `JavaVM*` that attached the current thread.
        unsafe {
            if let Some(detach) = (**self.0).DetachCurrentThread {
                let _ = detach(self.0);
            }
        }
    }
}

pub struct LocalRef {
    env: *mut JNIEnv,
    obj: jobject,
}

impl LocalRef {
    /// Owns local reference `obj`, deleted on drop.
    ///
    /// # Safety
    ///
    /// `env` is the current thread's `JNIEnv*` and outlives the value; `obj` is null or a
    /// local reference nothing else deletes.
    pub unsafe fn new(env: *mut JNIEnv, obj: jobject) -> Self {
        Self { env, obj }
    }

    pub fn raw(&self) -> jobject {
        self.obj
    }
}

impl Drop for LocalRef {
    fn drop(&mut self) {
        if !self.env.is_null() && !self.obj.is_null() {
            // SAFETY: `self.env` is the current thread's `JNIEnv*` and `self.obj` is a local ref.
            unsafe {
                if let Some(del) = (**self.env).DeleteLocalRef {
                    del(self.env, self.obj);
                }
            }
        }
    }
}

/// Runs `f` with this thread's `JNIEnv*`, attaching the thread for the call if needed.
///
/// # Safety
///
/// `vm` is null or the process's live `JavaVM*`.
pub unsafe fn with_jni_env<R>(vm: *mut JavaVM, f: impl FnOnce(*mut JNIEnv) -> R) -> Option<R> {
    if vm.is_null() {
        return None;
    }
    let mut env_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: `vm` is valid for the lifetime of the ART process; `GetEnv` writes `env_ptr`.
    let rc = unsafe {
        let get_env = (**vm).GetEnv?;
        get_env(vm, &mut env_ptr, JNI_VERSION_1_6)
    };
    let _detach = if rc == JNI_EDETACHED {
        // SAFETY: attaches the current Rust thread to ART and detaches on drop.
        let attach_rc = unsafe {
            let attach = (**vm).AttachCurrentThread?;
            attach(vm, &mut env_ptr, ptr::null_mut())
        };
        if attach_rc != JNI_OK || env_ptr.is_null() {
            return None;
        }
        Some(DetachGuard(vm))
    } else if rc == JNI_OK && !env_ptr.is_null() {
        None
    } else {
        return None;
    };
    Some(f(env_ptr.cast::<JNIEnv>()))
}

/// Clears a pending Java exception, returning whether there was one.
///
/// # Safety
///
/// `env` is the current thread's `JNIEnv*`.
pub unsafe fn jni_clear_exception(env: *mut JNIEnv) -> bool {
    // SAFETY: caller guarantees `env` is a valid `JNIEnv*` for the current thread.
    unsafe {
        if let Some(check) = (**env).ExceptionCheck
            && check(env) != JNI_FALSE
        {
            if let Some(clear) = (**env).ExceptionClear {
                clear(env);
            }
            return true;
        }
        false
    }
}

/// The ID of method `name` with signature `sig` on `cls`.
///
/// # Safety
///
/// `env` is the current thread's `JNIEnv*` and `cls` a live class reference.
pub unsafe fn jni_method(
    env: *mut JNIEnv,
    cls: jclass,
    name: &CStr,
    sig: &CStr,
) -> Option<jmethodID> {
    // SAFETY: caller guarantees `env` and `cls` are valid JNI pointers.
    unsafe {
        let get_mid = (**env).GetMethodID?;
        let mid = get_mid(env, cls, name.as_ptr(), sig.as_ptr());
        if jni_clear_exception(env) || mid.is_null() {
            None
        } else {
            Some(mid)
        }
    }
}

/// A Java string holding `text`.
///
/// # Safety
///
/// `env` is the current thread's `JNIEnv*`; the returned reference is dropped before the current
/// JNI local frame ends and before the thread detaches.
pub unsafe fn new_jstring(env: *mut JNIEnv, text: &str) -> Option<LocalRef> {
    // Strip interior NULs defensively before converting to CString for `NewStringUTF`.
    let clean: String = text.chars().filter(|&c| c != '\0').collect();
    let cstr = CString::new(clean).ok()?;
    // SAFETY: `env` is valid and `cstr` is a NUL-terminated UTF-8 string.
    unsafe {
        let make = (**env).NewStringUTF?;
        let obj = make(env, cstr.as_ptr());
        if jni_clear_exception(env) || obj.is_null() {
            None
        } else {
            Some(LocalRef::new(env, obj))
        }
    }
}

/// The text of Java string `raw`.
///
/// # Safety
///
/// `env` is the current thread's `JNIEnv*` and `raw` null or a live `jstring`.
pub unsafe fn read_jstring(env: *mut JNIEnv, raw: jstring) -> Option<String> {
    if env.is_null() || raw.is_null() {
        return None;
    }
    // SAFETY: `env` is valid and `raw` is a non-null `jstring` parameter from JNI.
    unsafe {
        let get_utf = (**env).GetStringUTFChars?;
        let release_utf = (**env).ReleaseStringUTFChars?;
        let chars = get_utf(env, raw, ptr::null_mut());
        if chars.is_null() {
            let _ = jni_clear_exception(env);
            return None;
        }
        let owned = CStr::from_ptr(chars).to_string_lossy().into_owned();
        release_utf(env, raw, chars);
        Some(owned)
    }
}

unsafe fn build_cookie_array(env: *mut JNIEnv, cookies: &[CookieSeed]) -> Option<LocalRef> {
    let string_cls_name = CString::new("java/lang/String").ok()?;
    // SAFETY: `env` is valid on the current thread.
    unsafe {
        let find_class = (**env).FindClass?;
        let new_array = (**env).NewObjectArray?;
        let set_elem = (**env).SetObjectArrayElement?;
        let str_cls_raw = find_class(env, string_cls_name.as_ptr());
        if jni_clear_exception(env) || str_cls_raw.is_null() {
            return None;
        }
        let str_cls = LocalRef::new(env, str_cls_raw);
        let total = cookies.len().saturating_mul(6);
        let arr_raw = new_array(
            env,
            total as jsize,
            str_cls.raw() as jclass,
            ptr::null_mut(),
        );
        if jni_clear_exception(env) || arr_raw.is_null() {
            return None;
        }
        let arr = LocalRef::new(env, arr_raw);
        for (idx, seed) in cookies.iter().enumerate() {
            let base = (idx * 6) as jsize;
            let fields = [
                seed.name.as_str(),
                seed.value.as_str(),
                seed.domain.as_str(),
                seed.path.as_str(),
                if seed.secure { "1" } else { "0" },
                if seed.http_only { "1" } else { "0" },
            ];
            for (offset, field) in fields.iter().enumerate() {
                let item = new_jstring(env, field)?;
                set_elem(
                    env,
                    arr.raw() as jobjectArray,
                    base + offset as jsize,
                    item.raw(),
                );
                if jni_clear_exception(env) {
                    return None;
                }
            }
        }
        Some(arr)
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

fn keep_jni_symbols() {
    // Reference all exported JNI entrypoints from live Rust code so LTO / `--gc-sections`
    // retains them in `libandroid.so`'s `.dynsym` table.
    let syms: [*const c_void; 4] = [
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeAttach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeUpdateDensity as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeDetach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeOnEvent as *const c_void,
    ];
    std::hint::black_box(syms);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeAttach(
    env: *mut JNIEnv,
    host_obj: jobject,
    density: jfloat,
) {
    if env.is_null() || host_obj.is_null() {
        return;
    }
    let scale = f64::from(density);
    if scale.is_finite() && scale > 0.0 {
        DISPLAY_DENSITY_BITS.store(scale.to_bits(), Ordering::Release);
    }

    // SAFETY: `env` and `host_obj` are valid JNI parameters supplied by ART.
    let new_host = unsafe {
        let mut vm: *mut JavaVM = ptr::null_mut();
        let Some(get_vm) = (**env).GetJavaVM else {
            return;
        };
        if get_vm(env, &mut vm) != JNI_OK || vm.is_null() {
            return;
        }
        let Some(get_class) = (**env).GetObjectClass else {
            return;
        };
        let cls_raw = get_class(env, host_obj);
        if jni_clear_exception(env) || cls_raw.is_null() {
            return;
        }
        let cls = LocalRef::new(env, cls_raw);
        let cls_ref = cls.raw() as jclass;

        let Some(open) = jni_method(
            env,
            cls_ref,
            c"open",
            c"(JLjava/lang/String;ZLjava/lang/String;Ljava/lang/String;[Ljava/lang/String;)V",
        ) else {
            return;
        };
        let Some(navigate) = jni_method(env, cls_ref, c"navigate", c"(JLjava/lang/String;)V")
        else {
            return;
        };
        let Some(set_bounds) = jni_method(env, cls_ref, c"setBounds", c"(JIIII)V") else {
            return;
        };
        let Some(set_visible) = jni_method(env, cls_ref, c"setVisible", c"(JZ)V") else {
            return;
        };
        let Some(go_back) = jni_method(env, cls_ref, c"goBack", c"(J)V") else {
            return;
        };
        let Some(go_forward) = jni_method(env, cls_ref, c"goForward", c"(J)V") else {
            return;
        };
        let Some(reload) = jni_method(env, cls_ref, c"reload", c"(J)V") else {
            return;
        };
        let Some(close) = jni_method(env, cls_ref, c"close", c"(J)V") else {
            return;
        };

        let Some(new_global) = (**env).NewGlobalRef else {
            return;
        };
        let global_obj = new_global(env, host_obj);
        if jni_clear_exception(env) || global_obj.is_null() {
            return;
        }
        JniHost {
            vm,
            obj: global_obj,
            open,
            navigate,
            set_bounds,
            set_visible,
            go_back,
            go_forward,
            reload,
            close,
        }
    };

    let previous = HOST
        .lock()
        .ok()
        .and_then(|mut guard| guard.replace(new_host));
    if let Some(prev) = previous {
        // SAFETY: `env` is valid and `prev.obj` was created with `NewGlobalRef`.
        unsafe {
            if let Some(del_global) = (**env).DeleteGlobalRef {
                del_global(env, prev.obj);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeUpdateDensity(
    _env: *mut JNIEnv,
    _host_obj: jobject,
    density: jfloat,
) {
    let scale = f64::from(density);
    if scale.is_finite() && scale > 0.0 {
        DISPLAY_DENSITY_BITS.store(scale.to_bits(), Ordering::Release);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeDetach(
    env: *mut JNIEnv,
    host_obj: jobject,
) {
    if env.is_null() || host_obj.is_null() {
        return;
    }
    // SAFETY: ART supplies the current thread's JNI environment and local receiver.
    let jni = unsafe { &**env };
    let (Some(same), Some(delete)) = (jni.IsSameObject, jni.DeleteGlobalRef) else {
        return;
    };
    let (previous, _view) = {
        let Ok(mut host) = HOST.lock() else { return };
        // SAFETY: HOST keeps the global reference live for the identity check.
        let Some(previous) = host.take_if(|h| unsafe { same(env, h.obj, host_obj) == JNI_TRUE })
        else {
            return;
        };
        // Keep attach blocked until the old view is removed; drop its wake outside both locks.
        let view = ACTIVE.lock().ok().and_then(|mut active| active.take());
        (previous, view)
    };
    // SAFETY: we exclusively own the global reference taken from HOST.
    unsafe { delete(env, previous.obj) };
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeOnEvent(
    env: *mut JNIEnv,
    _host_obj: jobject,
    generation: jlong,
    kind: jint,
    url_raw: jstring,
    flag1: jboolean,
    flag2: jboolean,
    flag3: jboolean,
) {
    if generation <= 0 {
        return;
    }
    let gen_id = generation as u64;
    // SAFETY: `env` and `url_raw` come directly from ART JNI invocation.
    let url = unsafe { read_jstring(env, url_raw) }.unwrap_or_default();
    let b1 = flag1 != JNI_FALSE;
    let b2 = flag2 != JNI_FALSE;
    let b3 = flag3 != JNI_FALSE;

    let wake = {
        let Ok(mut guard) = ACTIVE.lock() else {
            return;
        };
        let Some(active) = guard.as_mut() else {
            return;
        };
        if active.generation != gen_id {
            return;
        }
        let event = match kind {
            EVENT_READY => Some(WebViewEvent::Ready),
            EVENT_INIT_FAILED => Some(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed)),
            EVENT_NAVIGATION_STARTING => {
                if active.url_allowed_for_view(&url) {
                    if let Some(origin) = extract_origin(&url) {
                        active.current_origin = Some(origin);
                    }
                    Some(WebViewEvent::NavigationStarting(url))
                } else {
                    None
                }
            }
            EVENT_SOURCE_CHANGED => (!url.is_empty()).then_some(WebViewEvent::SourceChanged(url)),
            EVENT_NAVIGATION_COMPLETED => Some(WebViewEvent::NavigationCompleted {
                success: b1,
                can_go_back: b2,
                can_go_forward: b3,
            }),
            EVENT_HISTORY_CHANGED => Some(WebViewEvent::HistoryChanged {
                can_go_back: b1,
                can_go_forward: b2,
            }),
            EVENT_NEW_WINDOW_REQUESTED => {
                if !active.restricted
                    && is_allowed_navigation_url(&url)
                    && !is_private_preview_url(&url)
                {
                    Some(WebViewEvent::NewWindowRequested(url))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(event) = event {
            active.push_event(event);
            Some(active.wake.clone())
        } else {
            None
        }
    };

    if let Some(wake) = wake {
        wake();
    }
}

pub(crate) struct PlatformWebView {
    generation: u64,
    last_bounds: Option<Bounds>,
    last_visible: Option<bool>,
    closed: bool,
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
            let Ok(mut guard) = ACTIVE.lock() else {
                return Err(WebViewError::RuntimeInitFailed);
            };
            *guard = Some(ActiveView {
                generation,
                restricted: config.restricted,
                allowed_sidecar_scope: allowed_sidecar_scope.clone(),
                current_origin: initial_origin,
                events: VecDeque::new(),
                wake,
            });
        }

        let (allowed_origin, allowed_prefix) = match allowed_sidecar_scope {
            Some((o, p)) => (o, p),
            None => (String::new(), String::new()),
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
                        l: origin_str.raw(),
                    },
                    jvalue {
                        l: prefix_str.raw(),
                    },
                    jvalue {
                        l: cookies_arr.raw(),
                    },
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
        .unwrap_or(false);

        if !dispatched {
            if let Ok(mut guard) = ACTIVE.lock()
                && guard.as_ref().is_some_and(|a| a.generation == generation)
            {
                *guard = None;
            }
            return Err(WebViewError::RuntimeInitFailed);
        }

        Ok(Self {
            generation,
            last_bounds: None,
            last_visible: Some(false),
            closed: false,
        })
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
        if self.closed || self.last_visible == Some(visible) {
            return;
        }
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
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
        .unwrap_or(false);
        if ok {
            self.last_visible = Some(visible);
        }
    }

    pub(crate) fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        if self.closed {
            return Ok(());
        }
        {
            let Ok(mut guard) = ACTIVE.lock() else {
                return Err(WebViewError::NavigationFailed);
            };
            let Some(active) = guard.as_mut() else {
                return Ok(());
            };
            if active.generation != self.generation {
                return Ok(());
            }
            if !active.url_allowed_for_view(url) {
                return Err(WebViewError::InvalidUrl);
            }
            active.current_origin = extract_origin(url);
        }
        let ok = with_host_call(
            |h| h.navigate,
            |env, host_obj, method| unsafe {
                let Some(url_str) = new_jstring(env, url) else {
                    return false;
                };
                let Some(call_void) = (**env).CallVoidMethodA else {
                    return false;
                };
                let args = [
                    jvalue {
                        j: self.generation as jlong,
                    },
                    jvalue { l: url_str.raw() },
                ];
                call_void(env, host_obj, method, args.as_ptr());
                !jni_clear_exception(env)
            },
        )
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
        let Ok(mut guard) = ACTIVE.lock() else {
            return Vec::new();
        };
        let Some(active) = guard.as_mut() else {
            return Vec::new();
        };
        if active.generation != self.generation {
            return Vec::new();
        }
        active.events.drain(..).collect()
    }

    pub(crate) fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        if let Ok(mut guard) = ACTIVE.lock()
            && guard
                .as_ref()
                .is_some_and(|a| a.generation == self.generation)
        {
            *guard = None;
        }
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
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
#[path = "android_impl/tests.rs"]
mod tests;
