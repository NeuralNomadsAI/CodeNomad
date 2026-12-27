use super::{
    DISPLAY_DENSITY_BITS, HOST, JniHost, LocalRef, SLOTS, jni_clear_exception, jni_method,
    read_jstring,
};
use crate::{
    WebViewError, WebViewEvent, extract_origin, is_allowed_navigation_url, is_private_preview_url,
};
use jni_sys::{
    JNI_FALSE, JNI_OK, JNI_TRUE, JNIEnv, JavaVM, jboolean, jclass, jfloat, jint, jlong, jobject,
    jstring,
};
use std::{ffi::c_void, ptr, sync::atomic::Ordering};

const EVENT_READY: jint = 1;
const EVENT_INIT_FAILED: jint = 2;
const EVENT_NAVIGATION_STARTING: jint = 3;
const EVENT_SOURCE_CHANGED: jint = 4;
const EVENT_NAVIGATION_COMPLETED: jint = 5;
const EVENT_HISTORY_CHANGED: jint = 6;
const EVENT_NEW_WINDOW_REQUESTED: jint = 7;
const EVENT_TITLE_CHANGED: jint = 8;
const EVENT_NAVIGATION_BLOCKED: jint = 9;
const EVENT_OFFLINE_HTML_LOST: jint = 10;

pub(super) fn keep_jni_symbols() {
    // Reference all exported JNI entrypoints from live Rust code so LTO / `--gc-sections`
    // retains them in `libandroid.so`'s `.dynsym` table.
    let syms: [*const c_void; 5] = [
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeAttach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeUpdateDensity as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeDetach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeOnEvent as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeOnResult as *const c_void,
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
            c"(JLjava/lang/String;ZZLjava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)V",
        ) else {
            return;
        };
        let Some(navigate) = jni_method(env, cls_ref, c"navigate", c"(JLjava/lang/String;)V")
        else {
            return;
        };
        let Some(load_html) = jni_method(env, cls_ref, c"loadHtml", c"(JLjava/lang/String;)V")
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
        let Some(evaluate) = jni_method(env, cls_ref, c"evaluate", c"(JJLjava/lang/String;)V")
        else {
            return;
        };
        let Some(screenshot) = jni_method(env, cls_ref, c"screenshot", c"(JJ)V") else {
            return;
        };
        let Some(history) = jni_method(env, cls_ref, c"history", c"(JJ)V") else {
            return;
        };
        let Some(traverse_history) = jni_method(env, cls_ref, c"traverseHistory", c"(JI)Z") else {
            return;
        };
        let Some(set_popup_origin) = jni_method(
            env,
            cls_ref,
            c"setPopupOrigin",
            c"(JLjava/lang/String;Ljava/lang/String;)V",
        ) else {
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
            load_html,
            set_bounds,
            set_visible,
            go_back,
            go_forward,
            reload,
            close,
            evaluate,
            screenshot,
            history,
            traverse_history,
            set_popup_origin,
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
    let (previous, _views) = {
        let Ok(mut host) = HOST.lock() else { return };
        // SAFETY: HOST keeps the global reference live for the identity check.
        let Some(previous) = host.take_if(|h| unsafe { same(env, h.obj, host_obj) == JNI_TRUE })
        else {
            return;
        };
        // Keep attach blocked until the old views are removed; drop their wakes outside both locks.
        let views = SLOTS
            .lock()
            .ok()
            .map(|mut slots| std::mem::take(&mut *slots));
        (previous, views)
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
        let Ok(mut slots) = SLOTS.lock() else {
            return;
        };
        let Some(slot) = slots.get_mut(&gen_id) else {
            return;
        };
        let event = match kind {
            EVENT_READY => Some(WebViewEvent::Ready),
            EVENT_INIT_FAILED => Some(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed)),
            EVENT_NAVIGATION_BLOCKED => Some(WebViewEvent::NavigationBlocked),
            EVENT_OFFLINE_HTML_LOST => Some(WebViewEvent::OfflineHtmlLost),
            EVENT_NAVIGATION_STARTING => {
                if slot.url_allowed_for_view(&url) {
                    if let Some(origin) = extract_origin(&url) {
                        slot.current_origin = Some(origin);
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
                if !slot.restricted
                    && is_allowed_navigation_url(&url)
                    && !is_private_preview_url(&url)
                {
                    Some(WebViewEvent::NewWindowRequested(url))
                } else {
                    None
                }
            }
            // The text is the title, read on demand.
            EVENT_TITLE_CHANGED => {
                slot.title = (!url.is_empty()).then_some(url);
                None
            }
            _ => None,
        };
        if let Some(event) = event {
            slot.push_event(event);
            Some(slot.wake.clone())
        } else {
            None
        }
    };

    if let Some(wake) = wake {
        wake();
    }
}

/// The reply to one `evaluate`, `screenshot` or `history` request; `null` reports a failure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeOnResult(
    env: *mut JNIEnv,
    _host_obj: jobject,
    generation: jlong,
    request: jlong,
    value_raw: jstring,
) {
    if generation <= 0 || request <= 0 {
        return;
    }
    // SAFETY: `env` and `value_raw` come directly from ART JNI invocation.
    let value = unsafe { read_jstring(env, value_raw) };
    let wake = {
        let Ok(mut slots) = SLOTS.lock() else {
            return;
        };
        let Some(slot) = slots.get_mut(&(generation as u64)) else {
            return;
        };
        slot.results.push((request as u64, value));
        slot.wake.clone()
    };
    wake();
}
