use std::mem::{size_of, size_of_val, zeroed};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GENERIC_ALL, HANDLE, INVALID_HANDLE_VALUE},
    Security::{
        ACL, ACL_REVISION, AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
        InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION, ReleaseMutex,
        },
    },
};

const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

pub(super) struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel handles (pipes, events, mutexes, processes, tokens) are process-wide
// references safely closed once on drop; mutex ownership stays strictly on the worker thread.
unsafe impl Send for OwnedHandle {}
// SAFETY: Event signalling and waiting APIs are thread-safe on Win32 handles.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub(super) fn new(handle: HANDLE) -> Option<Self> {
        // Lazy closure avoids constructing and dropping Self(INVALID_HANDLE_VALUE),
        // which would call CloseHandle on an invalid handle and overwrite GetLastError.
        (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then(|| Self(handle))
    }

    pub(super) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: Handle was validated in `new` and is closed exactly once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(super) struct MutexGuard<'a>(pub(super) &'a OwnedHandle);

impl Drop for MutexGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Held by the calling thread after WaitForMultipleObjects returned
        // WAIT_OBJECT_0 + 1 or WAIT_ABANDONED_0 + 1.
        unsafe {
            ReleaseMutex(self.0.raw());
        }
    }
}

/// Runs `f` with an explicit `SECURITY_ATTRIBUTES` granting `GENERIC_ALL` only to the
/// current user's SID. All backing buffers stay pinned on this stack frame until `f` returns.
pub(super) fn with_user_security<R>(f: impl FnOnce(&SECURITY_ATTRIBUTES) -> R) -> Option<R> {
    let sid = current_user_sid()?;
    if sid.is_empty() {
        return None;
    }
    let mut acl = [0u64; 32];
    // SAFETY: Zero-initialized SECURITY_DESCRIPTOR populated below and never moved.
    let mut sd: SECURITY_DESCRIPTOR = unsafe { zeroed() };
    let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
    let acl_len = size_of_val(&acl) as u32;
    let sd_ptr = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
    // SAFETY: `acl`, `sd` and `sid` stay alive and unmoved across `f(&sa)`.
    unsafe {
        if InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) == 0
            || InitializeAcl(acl_ptr, acl_len, ACL_REVISION) == 0
            || AddAccessAllowedAce(
                acl_ptr,
                ACL_REVISION,
                GENERIC_ALL,
                sid.as_ptr().cast_mut().cast(),
            ) == 0
            || SetSecurityDescriptorDacl(sd_ptr, 1, acl_ptr, 0) == 0
        {
            return None;
        }
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd_ptr,
        bInheritHandle: 0,
    };
    Some(f(&sa))
}

pub(super) fn create_event(manual_reset: bool) -> Option<OwnedHandle> {
    // SAFETY: Unnamed Win32 event with default security; closed via OwnedHandle.
    let handle = unsafe {
        CreateEventW(
            std::ptr::null(),
            i32::from(manual_reset),
            0,
            std::ptr::null(),
        )
    };
    OwnedHandle::new(handle)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn token_sid_bytes(token: HANDLE) -> Option<Vec<u8>> {
    let mut buf = [0u64; 64];
    let mut len = 0u32;
    // SAFETY: Queries TokenUser into an 8-byte aligned stack buffer and copies only
    // the SID's reported byte length before returning.
    unsafe {
        if GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        ) == 0
        {
            return None;
        }
        let sid = (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid;
        if sid.is_null() {
            return None;
        }
        let sid_len = GetLengthSid(sid) as usize;
        if sid_len == 0 || sid_len > size_of_val(&buf) {
            return None;
        }
        Some(std::slice::from_raw_parts(sid as *const u8, sid_len).to_vec())
    }
}

fn current_user_sid() -> Option<Vec<u8>> {
    let mut token = std::ptr::null_mut();
    // SAFETY: Opens current process token for query and wraps it in OwnedHandle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = OwnedHandle::new(token)?;
    token_sid_bytes(token.raw())
}

fn process_user_sid(pid: u32) -> Option<Vec<u8>> {
    // SAFETY: Opens peer process with minimal query rights; closed via OwnedHandle.
    let proc_handle =
        OwnedHandle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    let mut token = std::ptr::null_mut();
    // SAFETY: Opens peer token for SID query; closed via OwnedHandle.
    if unsafe { OpenProcessToken(proc_handle.raw(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = OwnedHandle::new(token)?;
    token_sid_bytes(token.raw())
}

fn session_id_of(pid: u32) -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: Writes the process's Terminal Services session ID into `session`.
    let ok = unsafe { ProcessIdToSessionId(pid, &mut session) != 0 };
    ok.then_some(session)
}

pub(super) fn peer_matches_current_user(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: Reads the current process ID.
    let my_pid = unsafe { GetCurrentProcessId() };
    let Some(my_session) = session_id_of(my_pid) else {
        return false;
    };
    if session_id_of(pid) != Some(my_session) {
        return false;
    }
    let Some(my_sid) = current_user_sid() else {
        return false;
    };
    process_user_sid(pid).is_some_and(|peer_sid| !my_sid.is_empty() && peer_sid == my_sid)
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(96)
        .collect()
}

pub(super) fn object_names(scope_id: &str) -> Option<(Vec<u16>, Vec<u16>)> {
    // SAFETY: Reads the current process ID.
    let session = session_id_of(unsafe { GetCurrentProcessId() })?;
    let sid_hex: String = current_user_sid()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let tag = format!("{session}-{sid_hex}-{}", sanitize(scope_id));
    let mutex = format!(r"Local\codenomad-rune-owner-{tag}");
    let pipe = format!(r"\\.\pipe\codenomad-rune-launch-{tag}");
    Some((
        wide(&mutex.chars().take(240).collect::<String>()),
        wide(&pipe.chars().take(240).collect::<String>()),
    ))
}
