use super::{
    IO_TIMEOUT,
    security::{OwnedHandle, create_event, with_user_security},
};
use std::{cell::UnsafeCell, mem::zeroed, time::Duration};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_PIPE_CONNECTED, GetLastError,
        HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile,
        WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        Threading::{INFINITE, WaitForMultipleObjects, WaitForSingleObject},
    },
};

const PIPE_RETRY_LIMIT: usize = 50;
const PIPE_RETRY_DELAY_MS: u32 = 10;

/// Waits for an in-flight overlapped operation using the exact raw `*mut OVERLAPPED` pointer
/// passed to Win32, without forming any Rust reference until `GetOverlappedResult` completes.
///
/// # Safety
/// `overlapped` must point to a valid, pinned `UnsafeCell<OVERLAPPED>` that stays alive until
/// this function returns, and `pipe` / `io_event` / `stop_event` must remain valid handles.
unsafe fn wait_overlapped(
    pipe: HANDLE,
    overlapped: *mut OVERLAPPED,
    io_event: HANDLE,
    stop_event: Option<HANDLE>,
    timeout_ms: u32,
) -> Option<u32> {
    let waited = if let Some(stop) = stop_event {
        let handles = [stop, io_event];
        // SAFETY: Caller guarantees both handles remain valid across the wait.
        unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) }
    } else {
        // SAFETY: Caller guarantees `io_event` remains valid across the wait.
        unsafe { WaitForSingleObject(io_event, timeout_ms) }
    };
    let completed = if stop_event.is_some() {
        waited == WAIT_OBJECT_0 + 1
    } else {
        waited == WAIT_OBJECT_0
    };
    let mut transferred = 0u32;
    if completed {
        // SAFETY: Event signalled completion; `overlapped` is valid for this call.
        let ok = unsafe { GetOverlappedResult(pipe, overlapped, &mut transferred, 0) != 0 };
        return ok.then_some(transferred);
    }
    // Cancel pending I/O and block until the kernel releases `overlapped` and its I/O buffer.
    // SAFETY: `pipe` and `overlapped` stay live until GetOverlappedResult returns.
    unsafe {
        CancelIoEx(pipe, overlapped);
        let _ = GetOverlappedResult(pipe, overlapped, &mut transferred, 1);
    }
    None
}

pub(super) fn read_overlapped(
    pipe: HANDLE,
    buf: &mut [u8],
    stop_event: Option<HANDLE>,
    timeout: Duration,
) -> Option<usize> {
    let io_event = create_event(true)?;
    // SAFETY: Zeroed OVERLAPPED is valid; UnsafeCell preserves raw pointer provenance.
    let overlapped = UnsafeCell::new(unsafe { zeroed::<OVERLAPPED>() });
    let ov_ptr = overlapped.get();
    // SAFETY: No I/O has started yet; set hEvent via raw pointer.
    unsafe {
        (*ov_ptr).hEvent = io_event.raw();
    }
    let mut read = 0u32;
    let buf_ptr = buf.as_mut_ptr();
    let buf_len = buf.len() as u32;
    // SAFETY: `buf_ptr` and `ov_ptr` stay valid and unaliased until I/O finishes or drains.
    let ok = unsafe { ReadFile(pipe, buf_ptr, buf_len, &mut read, ov_ptr) };
    if ok != 0 {
        return Some(read as usize);
    }
    // SAFETY: Reads last Win32 error immediately after ReadFile failed.
    let err = unsafe { GetLastError() };
    if err == ERROR_MORE_DATA {
        return Some(read as usize);
    }
    if err != ERROR_IO_PENDING {
        return None;
    }
    let timeout_ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: `overlapped` and `buf` outlive `wait_overlapped`, which drains any cancel.
    unsafe { wait_overlapped(pipe, ov_ptr, io_event.raw(), stop_event, timeout_ms) }
        .map(|n| n as usize)
}

pub(super) fn write_overlapped(
    pipe: HANDLE,
    data: &[u8],
    stop_event: Option<HANDLE>,
    timeout: Duration,
) -> bool {
    let Some(io_event) = create_event(true) else {
        return false;
    };
    // SAFETY: Zeroed OVERLAPPED is valid; UnsafeCell preserves raw pointer provenance.
    let overlapped = UnsafeCell::new(unsafe { zeroed::<OVERLAPPED>() });
    let ov_ptr = overlapped.get();
    // SAFETY: No I/O has started yet; set hEvent via raw pointer.
    unsafe {
        (*ov_ptr).hEvent = io_event.raw();
    }
    let mut written = 0u32;
    // SAFETY: `data` and `ov_ptr` stay valid until I/O finishes or drains.
    let ok = unsafe { WriteFile(pipe, data.as_ptr(), data.len() as u32, &mut written, ov_ptr) };
    if ok != 0 {
        return written as usize == data.len();
    }
    // SAFETY: Reads last Win32 error immediately after WriteFile failed.
    let err = unsafe { GetLastError() };
    if err != ERROR_IO_PENDING {
        return false;
    }
    let timeout_ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: `overlapped` and `data` outlive `wait_overlapped`, which drains any cancel.
    unsafe { wait_overlapped(pipe, ov_ptr, io_event.raw(), stop_event, timeout_ms) }
        .is_some_and(|n| n as usize == data.len())
}

pub(super) fn connect_client(pipe: HANDLE, stop_event: HANDLE) -> Option<bool> {
    let io_event = create_event(true)?;
    // SAFETY: Zeroed OVERLAPPED is valid; UnsafeCell preserves raw pointer provenance.
    let overlapped = UnsafeCell::new(unsafe { zeroed::<OVERLAPPED>() });
    let ov_ptr = overlapped.get();
    // SAFETY: No I/O has started yet; set hEvent via raw pointer.
    unsafe {
        (*ov_ptr).hEvent = io_event.raw();
    }
    // SAFETY: `pipe` and `ov_ptr` stay valid until completion or cancellation drain.
    let ok = unsafe { ConnectNamedPipe(pipe, ov_ptr) };
    if ok != 0 {
        return Some(true);
    }
    // SAFETY: Reads last Win32 error immediately after ConnectNamedPipe failed.
    let err = unsafe { GetLastError() };
    if err == ERROR_PIPE_CONNECTED {
        return Some(true);
    }
    if err != ERROR_IO_PENDING {
        return Some(false);
    }
    let handles = [stop_event, io_event.raw()];
    // SAFETY: Both handles remain valid across the wait.
    let waited = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
    let mut transferred = 0u32;
    if waited == WAIT_OBJECT_0 + 1 {
        // SAFETY: `io_event` signalled completion; check result via the same raw `ov_ptr`.
        let connected = unsafe { GetOverlappedResult(pipe, ov_ptr, &mut transferred, 0) != 0 };
        return Some(connected);
    }
    // Cancel and drain on BOTH stop_event (WAIT_OBJECT_0) and WAIT_FAILED before
    // `overlapped` and `io_event` leave scope.
    // SAFETY: `pipe` and `ov_ptr` stay valid until GetOverlappedResult returns.
    unsafe {
        CancelIoEx(pipe, ov_ptr);
        let _ = GetOverlappedResult(pipe, ov_ptr, &mut transferred, 1);
    }
    if waited == WAIT_OBJECT_0 {
        None
    } else {
        Some(false)
    }
}

pub(super) fn create_pipe(pipe_name: &[u16], stop_event: HANDLE) -> Option<OwnedHandle> {
    with_user_security(|sa| {
        for _ in 0..PIPE_RETRY_LIMIT {
            // SAFETY: `pipe_name` is NUL-terminated and `sa` stays valid on caller's stack.
            let raw = unsafe {
                CreateNamedPipeW(
                    pipe_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    512,
                    512,
                    IO_TIMEOUT.as_millis() as u32,
                    sa,
                )
            };
            if let Some(handle) = OwnedHandle::new(raw) {
                return Some(handle);
            }
            // SAFETY: Reads last Win32 error; OwnedHandle::new did not clobber it.
            let err = unsafe { GetLastError() };
            if err != ERROR_ACCESS_DENIED {
                return None;
            }
            // Wait briefly for a departing owner's pipe handle to finish closing.
            // SAFETY: `stop_event` stays valid across the wait.
            if unsafe { WaitForSingleObject(stop_event, PIPE_RETRY_DELAY_MS) } != WAIT_TIMEOUT {
                return None;
            }
        }
        None
    })
    .flatten()
}
