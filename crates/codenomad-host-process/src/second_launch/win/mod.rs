mod io;
mod security;

use super::{
    AttachProbe, AttachState, SecondLaunch, dispatch_focus, format_attach_line,
    parse_attach_response,
};
use io::{connect_client, create_pipe, read_overlapped, write_overlapped};
use security::{
    MutexGuard, OwnedHandle, create_event, object_names, peer_matches_current_user,
    with_user_security,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, WAIT_ABANDONED_0,
        WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::{
            DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
            WaitNamedPipeW,
        },
        Threading::{
            CreateMutexW, GetCurrentProcessId, INFINITE, SetEvent, WaitForMultipleObjects,
        },
    },
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

const CONNECT_DEADLINE: Duration = Duration::from_millis(1000);
const IO_TIMEOUT: Duration = Duration::from_millis(500);
const RENEW_TIMEOUT: Duration = Duration::from_secs(4);

fn serve_client(
    pipe: HANDLE,
    stop_event: HANDLE,
    focus_existing: &AtomicBool,
    attach_state: &Mutex<AttachState>,
    on_focus: &dyn Fn(),
    on_renew: &dyn Fn() -> Option<AttachState>,
) {
    let mut client_pid = 0u32;
    // SAFETY: Queries the kernel-attested PID of the connected local pipe client.
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut client_pid) } == 0
        || !peer_matches_current_user(client_pid)
    {
        return;
    }
    let mut req = [0u8; 16];
    let Some(n) = read_overlapped(pipe, &mut req, Some(stop_event), IO_TIMEOUT) else {
        return;
    };
    if req[..n].starts_with(b"RENEW\n") {
        let state = on_renew().unwrap_or(AttachState::Inactive);
        let reply = format_attach_line(&state);
        if write_overlapped(pipe, reply.as_bytes(), Some(stop_event), IO_TIMEOUT) {
            let mut eof = [0u8; 4];
            let _ = read_overlapped(pipe, &mut eof, Some(stop_event), IO_TIMEOUT);
        }
        return;
    }
    let want_attach_only = if req[..n].starts_with(b"ASK\n") {
        false
    } else if req[..n].starts_with(b"ATTACH\n") {
        true
    } else {
        return;
    };
    if want_attach_only || !focus_existing.load(Ordering::Acquire) {
        let state = attach_state
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or(AttachState::Inactive);
        let reply = format_attach_line(&state);
        if write_overlapped(pipe, reply.as_bytes(), Some(stop_event), IO_TIMEOUT) {
            // Bounded wait for client close so reply is read before DisconnectNamedPipe.
            let mut eof = [0u8; 4];
            let _ = read_overlapped(pipe, &mut eof, Some(stop_event), IO_TIMEOUT);
        }
        return;
    }
    // SAFETY: Returns the current process ID.
    let pid = unsafe { GetCurrentProcessId() };
    let reply = format!("FOCUS {pid}\n");
    if !write_overlapped(pipe, reply.as_bytes(), Some(stop_event), IO_TIMEOUT) {
        return;
    }
    // Focus only after the client confirms AllowSetForegroundWindow via OK\n,
    // then send DONE\n so the client never exits if this owner closed mid-handshake.
    let mut ack = [0u8; 8];
    let Some(ack_len) = read_overlapped(pipe, &mut ack, Some(stop_event), IO_TIMEOUT) else {
        return;
    };
    if !ack[..ack_len].starts_with(b"OK\n") || !dispatch_focus(focus_existing, on_focus) {
        return;
    }
    if write_overlapped(pipe, b"DONE\n", Some(stop_event), IO_TIMEOUT) {
        let mut eof = [0u8; 4];
        let _ = read_overlapped(pipe, &mut eof, Some(stop_event), IO_TIMEOUT);
    }
}

enum ConnectError {
    Busy,
    Unavailable,
}

fn connect_owner_pipe(scope_id: &str) -> Result<(OwnedHandle, u32), ConnectError> {
    let (_, pipe_name) = object_names(scope_id).ok_or(ConnectError::Unavailable)?;
    let deadline = Instant::now() + CONNECT_DEADLINE;
    let pipe = loop {
        // SAFETY: `pipe_name` is NUL-terminated; SQOS_IDENTIFICATION prevents impersonation.
        let raw = unsafe {
            CreateFileW(
                pipe_name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                std::ptr::null_mut(),
            )
        };
        if let Some(handle) = OwnedHandle::new(raw) {
            break handle;
        }
        // SAFETY: Reads last Win32 error; OwnedHandle::new did not clobber it.
        let err = unsafe { GetLastError() };
        if err != ERROR_PIPE_BUSY {
            return Err(ConnectError::Unavailable);
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(ConnectError::Busy)?;
        let wait_ms = remaining.as_millis().clamp(1, 200) as u32;
        // SAFETY: `pipe_name` is NUL-terminated.
        unsafe {
            WaitNamedPipeW(pipe_name.as_ptr(), wait_ms);
        }
    };
    let mut server_pid = 0u32;
    // SAFETY: Queries the kernel-attested PID of the pipe server before sending anything.
    if unsafe { GetNamedPipeServerProcessId(pipe.raw(), &mut server_pid) } == 0
        || !peer_matches_current_user(server_pid)
    {
        return Err(ConnectError::Unavailable);
    }
    Ok((pipe, server_pid))
}

pub fn query_attach(scope_id: &str) -> AttachProbe {
    query_command(scope_id, b"ATTACH\n", IO_TIMEOUT)
}

pub fn request_renew(scope_id: &str) -> AttachProbe {
    query_command(scope_id, b"RENEW\n", RENEW_TIMEOUT)
}

fn query_command(scope_id: &str, command: &[u8], read_timeout: Duration) -> AttachProbe {
    let (pipe, _) = match connect_owner_pipe(scope_id) {
        Ok(owner) => owner,
        Err(ConnectError::Busy) if command == b"RENEW\n" => return AttachProbe::Wait,
        Err(_) => return AttachProbe::None,
    };
    if !write_overlapped(pipe.raw(), command, None, IO_TIMEOUT) {
        return AttachProbe::None;
    }
    let mut buf = [0u8; 512];
    let Some(n) = read_overlapped(pipe.raw(), &mut buf, None, read_timeout) else {
        return AttachProbe::None;
    };
    let Ok(text) = std::str::from_utf8(&buf[..n]) else {
        return AttachProbe::None;
    };
    parse_attach_response(text)
}

pub fn try_enter(scope_id: &str, allow_focus: bool) -> SecondLaunch {
    if !allow_focus {
        return match query_attach(scope_id) {
            AttachProbe::Ready(target) => SecondLaunch::Attach(target),
            AttachProbe::Wait | AttachProbe::None => SecondLaunch::Proceed,
        };
    }
    let Ok((pipe, server_pid)) = connect_owner_pipe(scope_id) else {
        return SecondLaunch::Proceed;
    };
    if !write_overlapped(pipe.raw(), b"ASK\n", None, IO_TIMEOUT) {
        return SecondLaunch::Proceed;
    }
    let mut buf = [0u8; 512];
    let Some(n) = read_overlapped(pipe.raw(), &mut buf, None, IO_TIMEOUT) else {
        return SecondLaunch::Proceed;
    };
    let Ok(text) = std::str::from_utf8(&buf[..n]) else {
        return SecondLaunch::Proceed;
    };
    if let Some(rest) = text.strip_prefix("FOCUS ") {
        let Some(pid_text) = rest.lines().next() else {
            return SecondLaunch::Proceed;
        };
        let Ok(announced_pid) = pid_text.trim().parse::<u32>() else {
            return SecondLaunch::Proceed;
        };
        if announced_pid != server_pid {
            return SecondLaunch::Proceed;
        }
        // SAFETY: Grants foreground rights strictly to the kernel-verified pipe server PID.
        unsafe {
            let _ = AllowSetForegroundWindow(server_pid);
        }
        if !write_overlapped(pipe.raw(), b"OK\n", None, IO_TIMEOUT) {
            return SecondLaunch::Proceed;
        }
        let mut done = [0u8; 16];
        let Some(done_len) = read_overlapped(pipe.raw(), &mut done, None, IO_TIMEOUT) else {
            return SecondLaunch::Proceed;
        };
        return if done[..done_len].starts_with(b"DONE\n") {
            SecondLaunch::FocusedExisting
        } else {
            SecondLaunch::Proceed
        };
    }
    match parse_attach_response(text) {
        AttachProbe::Ready(target) => SecondLaunch::Attach(target),
        AttachProbe::Wait | AttachProbe::None => SecondLaunch::Proceed,
    }
}

#[cfg(test)]
pub(super) fn pipe_ready(scope_id: &str) -> bool {
    let Some((_, pipe_name)) = object_names(scope_id) else {
        return false;
    };
    // SAFETY: `pipe_name` is NUL-terminated; WaitNamedPipeW with 0 checks pipe existence.
    if unsafe { WaitNamedPipeW(pipe_name.as_ptr(), 0) } != 0 {
        return true;
    }
    // SAFETY: Reads the last Win32 error from WaitNamedPipeW.
    unsafe { GetLastError() != windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND }
}

pub struct Coordinator {
    stop: Arc<OwnedHandle>,
    thread: Option<JoinHandle<()>>,
}

impl Coordinator {
    pub fn start(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        attach_state: Arc<Mutex<AttachState>>,
        on_focus: impl Fn() + Send + 'static,
        on_renew: impl Fn() -> Option<AttachState> + Send + 'static,
    ) -> Option<Self> {
        let stop = Arc::new(create_event(true)?);
        let worker_stop = Arc::clone(&stop);
        let (mutex_name, pipe_name) = object_names(scope_id)?;
        let thread = thread::Builder::new()
            .name("codenomad-launch-owner".into())
            .spawn(move || {
                let Some(mutex) = with_user_security(|sa| {
                    // SAFETY: `mutex_name` is NUL-terminated and `sa` stays valid for the call.
                    OwnedHandle::new(unsafe { CreateMutexW(sa, 0, mutex_name.as_ptr()) })
                })
                .flatten() else {
                    return;
                };
                let handles = [worker_stop.raw(), mutex.raw()];
                // SAFETY: Both handles stay valid across the wait.
                let waited = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if waited != WAIT_OBJECT_0 + 1 && waited != WAIT_ABANDONED_0 + 1 {
                    return;
                }
                let _owned_mutex = MutexGuard(&mutex);
                let Some(pipe) = create_pipe(&pipe_name, worker_stop.raw()) else {
                    return;
                };
                loop {
                    match connect_client(pipe.raw(), worker_stop.raw()) {
                        None => break,
                        Some(false) => {
                            // SAFETY: Reset pipe instance after a failed connect.
                            unsafe {
                                DisconnectNamedPipe(pipe.raw());
                            }
                            continue;
                        }
                        Some(true) => {
                            serve_client(
                                pipe.raw(),
                                worker_stop.raw(),
                                &focus_existing,
                                &attach_state,
                                &on_focus,
                                &on_renew,
                            );
                            // SAFETY: Disconnect completed client before accepting the next one.
                            unsafe {
                                DisconnectNamedPipe(pipe.raw());
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        // SAFETY: Signalling the manual-reset stop event wakes the worker thread.
        unsafe {
            SetEvent(self.stop.raw());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
