//! Bridge to the Kotlin `ApkInstaller`: Android's `PackageInstaller` replaces the running app with
//! an update APK the updater has already downloaded and verified. On success Android ends this
//! process; a failure comes back as a message for the attempt that made it.

use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::android_impl::{
    LocalRef, jni_clear_exception, jni_method, new_jstring, read_jstring, with_jni_env,
};
use jni_sys::{JNI_OK, JNIEnv, JavaVM, jlong, jmethodID, jobject, jstring, jvalue};

/// Called once with the reason when an install attempt fails.
pub type OnFailed = Box<dyn FnOnce(String) + Send>;

/// The process-wide `ApkInstaller` object, attached once.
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
static ATTEMPTS: AtomicU64 = AtomicU64::new(1);
/// The attempt under way and where it reports a failure.
static FAILED: Mutex<Option<(u64, OnFailed)>> = Mutex::new(None);

/// Whether the app's installer is attached, so an update can install in place.
pub fn ready() -> bool {
    keep_jni_symbols();
    HOST.lock().is_ok_and(|host| host.is_some())
}

/// The app's private cache folder, where an update is staged for the installer to read. Its name
/// matches `ApkInstaller.STAGING`, which clears it when the process starts.
pub fn staging_root() -> Option<PathBuf> {
    let host = HOST.lock().ok()?;
    Some(host.as_ref()?.cache.join("codenomad-rune-updates"))
}

/// Hands `apk`, whose verified SHA-256 is `sha256`, to Android. `failed` receives the reason if
/// the install fails; the installer checks the bytes it commits against `sha256`.
pub fn install(apk: &Path, sha256: &str, failed: OnFailed) -> Result<(), String> {
    let path = apk.to_str().ok_or("Update path is not UTF-8")?;
    let unavailable = || "Android installer unavailable".to_string();
    let attempt = ATTEMPTS.fetch_add(1, Ordering::Relaxed);
    let guard = HOST.lock().map_err(|_| unavailable())?;
    let host = guard.as_ref().ok_or_else(unavailable)?;
    *FAILED.lock().map_err(|_| unavailable())? = Some((attempt, failed));
    let call = |env: *mut JNIEnv| {
        // SAFETY: `env` is attached to this thread; `host.obj` is a live global reference and
        // `host.install` its `install(String, String, long)` method, kept alive by `HOST`.
        unsafe {
            let path = new_jstring(env, path)?;
            let sha256 = new_jstring(env, sha256)?;
            let call = (**env).CallVoidMethodA?;
            let args = [
                jvalue { l: path.raw() },
                jvalue { l: sha256.raw() },
                jvalue {
                    j: attempt as jlong,
                },
            ];
            call(env, host.obj, host.install, args.as_ptr());
            (!jni_clear_exception(env)).then_some(())
        }
    };
    // SAFETY: `host.vm` is the live `JavaVM*` `nativeAttach` stored.
    let called = unsafe { with_jni_env(host.vm, call) }.flatten();
    called.ok_or_else(unavailable)
}

fn keep_jni_symbols() {
    // Exported entry points stay in `.dynsym` only while live code refers to them.
    let symbols: [*const c_void; 2] = [
        Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeAttach as *const c_void,
        Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeOnFailed as *const c_void,
    ];
    std::hint::black_box(symbols);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeAttach(
    env: *mut JNIEnv,
    obj: jobject,
    cache: jstring,
) {
    let Ok(mut slot) = HOST.lock() else { return };
    if slot.is_some() {
        return;
    }
    // SAFETY: JNI calls this on the main thread with a valid `env`, `obj` and `cache`.
    *slot = unsafe {
        (|| {
            let cache = read_jstring(env, cache)?;
            let mut vm: *mut JavaVM = ptr::null_mut();
            if (**env).GetJavaVM?(env, &mut vm) != JNI_OK || vm.is_null() {
                return None;
            }
            let class = LocalRef::new(env, (**env).GetObjectClass?(env, obj));
            let install = jni_method(
                env,
                class.raw(),
                c"install",
                c"(Ljava/lang/String;Ljava/lang/String;J)V",
            )?;
            let global = (**env).NewGlobalRef?(env, obj);
            (!global.is_null()).then(|| Host {
                vm,
                obj: global,
                install,
                cache: cache.into(),
            })
        })()
    };
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_ApkInstaller_nativeOnFailed(
    env: *mut JNIEnv,
    _obj: jobject,
    attempt: jlong,
    message: jstring,
) {
    // SAFETY: JNI passes a valid `env` and `message` for this call.
    let reason = unsafe { read_jstring(env, message) }.unwrap_or_default();
    let failed = FAILED
        .lock()
        .ok()
        .and_then(|mut slot| slot.take_if(|(current, _)| *current == attempt as u64));
    if let Some((_, failed)) = failed {
        failed(reason);
    }
}
