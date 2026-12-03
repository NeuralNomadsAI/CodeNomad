//! Bridge to the Kotlin `ApkInstaller`: Android's `PackageInstaller` replaces the running app with
//! an update APK the updater has already downloaded and verified. On success Android ends this
//! process; a failure comes back as a message.

use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    ptr,
    sync::Mutex,
};

use codenomad_client::{Receiver, Sender, bounded};
use codenomad_desktop_webview::android_jni::{
    LocalRef, jni_clear_exception, jni_method, jni_sys::*, new_jstring, read_jstring, with_jni_env,
};

struct Host {
    vm: *mut JavaVM,
    obj: jobject,
    install: jmethodID,
    cache: PathBuf,
}

// SAFETY: the `JavaVM*`, the global reference and the method ID are process-wide; they are used
// only through a thread-attached `JNIEnv*` while `HOST` is held.
unsafe impl Send for Host {}

static HOST: Mutex<Option<Host>> = Mutex::new(None);
/// Where the install under way reports a failure.
static FAILED: Mutex<Option<Sender<String>>> = Mutex::new(None);

/// Whether the activity's installer is attached, so an update can install in place.
pub fn ready() -> bool {
    keep_jni_symbols();
    HOST.lock().is_ok_and(|host| host.is_some())
}

/// The app's private cache folder, where an update is staged for the installer to read.
pub fn staging_root() -> Option<PathBuf> {
    let host = HOST.lock().ok()?;
    Some(host.as_ref()?.cache.join("codenomad-rune-updates"))
}

/// Hands `apk` to Android. The receiver yields the reason if the install fails.
pub fn install(apk: &Path) -> Result<Receiver<String>, String> {
    let path = apk.to_str().ok_or("Update path is not UTF-8")?;
    let (failed, reason) = bounded(1);
    let guard = HOST.lock().map_err(|_| "Android installer unavailable")?;
    let host = guard.as_ref().ok_or("Android installer unavailable")?;
    *FAILED.lock().map_err(|_| "Android installer unavailable")? = Some(failed);
    let call = |env: *mut JNIEnv| {
        // SAFETY: `env` is attached to this thread; `host.obj` is a live global reference and
        // `host.install` its `install(String)` method, both kept alive by `HOST`.
        unsafe {
            let arg = new_jstring(env, path)?;
            let call = (**env).CallVoidMethodA?;
            call(
                env,
                host.obj,
                host.install,
                [jvalue { l: arg.raw() }].as_ptr(),
            );
            (!jni_clear_exception(env)).then_some(())
        }
    };
    // SAFETY: `host.vm` is the live `JavaVM*` `nativeAttach` stored.
    let called = unsafe { with_jni_env(host.vm, call) }.flatten();
    called
        .map(|()| reason)
        .ok_or_else(|| "Android installer unavailable".into())
}

fn keep_jni_symbols() {
    // Exported entry points stay in `.dynsym` only while live code refers to them.
    let symbols: [*const c_void; 3] = [
        Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeAttach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeDetach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeOnFailed as *const c_void,
    ];
    std::hint::black_box(symbols);
}

/// Drops `host`'s global reference.
fn release(env: *mut JNIEnv, host: Host) {
    // SAFETY: `env` is valid on this thread and `host.obj` a global reference nobody else holds.
    unsafe {
        if let Some(delete) = (**env).DeleteGlobalRef {
            delete(env, host.obj);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeAttach(
    env: *mut JNIEnv,
    obj: jobject,
    cache: jstring,
) {
    // SAFETY: JNI calls this on the activity's thread with a valid `env`, `obj` and `cache`.
    let host = unsafe {
        (|| {
            let cache = read_jstring(env, cache)?;
            let mut vm: *mut JavaVM = ptr::null_mut();
            if (**env).GetJavaVM?(env, &mut vm) != JNI_OK || vm.is_null() {
                return None;
            }
            let class = LocalRef::new(env, (**env).GetObjectClass?(env, obj));
            let install = jni_method(env, class.raw(), c"install", c"(Ljava/lang/String;)V")?;
            let global = (**env).NewGlobalRef?(env, obj);
            (!global.is_null()).then(|| Host {
                vm,
                obj: global,
                install,
                cache: cache.into(),
            })
        })()
    };
    let Some(host) = host else { return };
    let previous = HOST.lock().ok().and_then(|mut slot| slot.replace(host));
    if let Some(previous) = previous {
        release(env, previous);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeDetach(
    env: *mut JNIEnv,
    _obj: jobject,
) {
    let host = HOST.lock().ok().and_then(|mut slot| slot.take());
    if let Some(host) = host {
        release(env, host);
    }
    if let Ok(mut failed) = FAILED.lock() {
        *failed = None;
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeOnFailed(
    env: *mut JNIEnv,
    _obj: jobject,
    message: jstring,
) {
    // SAFETY: JNI passes a valid `env` and `message` for this call.
    let reason = unsafe { read_jstring(env, message) }.unwrap_or_default();
    let failed = FAILED.lock().ok().and_then(|mut slot| slot.take());
    if let Some(failed) = failed {
        let _ = failed.try_send(reason);
    }
}
