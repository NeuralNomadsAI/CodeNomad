use crate::CookieSeed;
use jni_sys::{
    JNI_EDETACHED, JNI_FALSE, JNI_OK, JNI_VERSION_1_6, JNIEnv, JavaVM, jclass, jmethodID, jobject,
    jobjectArray, jsize, jstring,
};
use std::{
    ffi::{CStr, CString, c_void},
    ptr,
};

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
    // UTF-16: the modified UTF-8 of `NewStringUTF` cannot carry an emoji.
    let units: Vec<u16> = text.encode_utf16().collect();
    let len = jsize::try_from(units.len()).ok()?;
    // SAFETY: `env` is valid and `NewString` copies the `len` units.
    unsafe {
        let make = (**env).NewString?;
        let obj = make(env, units.as_ptr(), len);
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
        let length = (**env).GetStringLength?;
        let get = (**env).GetStringChars?;
        let release = (**env).ReleaseStringChars?;
        let len = usize::try_from(length(env, raw)).ok()?;
        let chars = get(env, raw, ptr::null_mut());
        if chars.is_null() {
            let _ = jni_clear_exception(env);
            return None;
        }
        // Unpaired surrogates, which a page's text may hold, become U+FFFD.
        let owned = String::from_utf16_lossy(std::slice::from_raw_parts(chars, len));
        release(env, raw, chars);
        Some(owned)
    }
}

pub(super) unsafe fn build_cookie_array(
    env: *mut JNIEnv,
    cookies: &[CookieSeed],
) -> Option<LocalRef> {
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
