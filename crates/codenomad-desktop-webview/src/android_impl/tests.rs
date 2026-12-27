use super::{
    SLOTS, Slot,
    callbacks::{
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeAttach as attach,
        Java_ai_neuralnomads_codenomad_rune_WebViewHost_nativeDetach as detach,
    },
};
use jni_sys::{
    JNI_OK, JNIEnv, JNIInvokeInterface_, JNINativeInterface_, JavaVM, jboolean, jclass, jint,
    jmethodID, jobject,
};
use std::{
    collections::VecDeque,
    ffi::c_char,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[test]
fn host_replacement_preserves_active_view_until_current_detach() {
    static DELETED: AtomicU64 = AtomicU64::new(0);

    unsafe extern "system" fn get_vm(env: *mut JNIEnv, out: *mut *mut JavaVM) -> jint {
        // SAFETY: reserved0 points to the fixture VM for the duration of both attaches.
        unsafe { *out = (**env).reserved0.cast() };
        JNI_OK
    }
    unsafe extern "system" fn class(_: *mut JNIEnv, obj: jobject) -> jclass {
        obj
    }
    unsafe extern "system" fn method(
        _: *mut JNIEnv,
        cls: jclass,
        _: *const c_char,
        _: *const c_char,
    ) -> jmethodID {
        cls.cast()
    }
    // Even handles are local, the next odd handle is the same object's global reference.
    unsafe extern "system" fn global(_: *mut JNIEnv, obj: jobject) -> jobject {
        obj.map_addr(|addr| addr + 1)
    }
    unsafe extern "system" fn same(_: *mut JNIEnv, a: jobject, b: jobject) -> jboolean {
        (a.addr() / 2 == b.addr() / 2).into()
    }
    unsafe extern "system" fn delete(_: *mut JNIEnv, obj: jobject) {
        DELETED.store(obj.addr() as u64, Ordering::Relaxed);
    }

    // SAFETY: jni-sys 0.3 tables contain only raw pointers and optional functions.
    let vm_table: JNIInvokeInterface_ = unsafe { std::mem::zeroed() };
    let mut vm: JavaVM = &vm_table;
    let mut table: JNINativeInterface_ = unsafe { std::mem::zeroed() };
    table.reserved0 = (&raw mut vm).cast();
    table.GetJavaVM = Some(get_vm);
    table.GetObjectClass = Some(class);
    table.GetMethodID = Some(method);
    table.NewGlobalRef = Some(global);
    table.IsSameObject = Some(same);
    table.DeleteGlobalRef = Some(delete);
    let mut env: JNIEnv = &table;
    let a = ptr::without_provenance_mut(2);
    let b = ptr::without_provenance_mut(4);
    attach(&mut env, a, 0.0);
    attach(&mut env, b, 0.0);
    let replaced = DELETED.swap(0, Ordering::Relaxed);
    SLOTS.lock().unwrap().insert(
        1,
        Slot {
            restricted: false,
            allowed_sidecar_scope: None,
            current_origin: None,
            events: VecDeque::new(),
            results: Vec::new(),
            title: None,
            wake: Arc::new(|| {}),
        },
    );

    detach(&mut env, a);
    let stale = DELETED.swap(0, Ordering::Relaxed);
    let preserved = !SLOTS.lock().unwrap().is_empty();
    detach(&mut env, b);
    let current = DELETED.swap(0, Ordering::Relaxed);
    assert_eq!((replaced, stale, current), (3, 0, 5));
    assert!(preserved);
    assert!(SLOTS.lock().unwrap().is_empty());
}
