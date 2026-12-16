//! Unix (Linux/macOS) profile-scoped second-launch coordinator.
//!
//! Mirrors the Windows named-pipe/mutex coordinator using a user-private (`0700`) directory,
//! an exclusive `flock` lock for owner election/takeover, a `0600` Unix domain socket,
//! kernel peer-UID attestation (`SO_PEERCRED` on Linux, `getpeereid` on macOS), and a
//! self-pipe + `poll(2)` loop for zero-CPU idle waiting and instant shutdown on `Drop`.
use super::{
    AttachProbe, AttachState, SecondLaunch,
    activation::{ACK_LIMIT, CAPABILITY, acknowledgement, parse_acknowledgement, usable_token},
    dispatch_focus, format_attach_line, parse_attach_response,
};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::{AsRawFd, FromRawFd, OwnedFd},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const IO_TIMEOUT: Duration = Duration::from_millis(500);
const RENEW_TIMEOUT: Duration = Duration::from_secs(4);
const CONNECT_DEADLINE: Duration = Duration::from_millis(1000);
const TAKEOVER_POLL_MS: i32 = 50;

fn current_euid() -> u32 {
    // SAFETY: `geteuid` is thread-safe and has no preconditions.
    unsafe { libc::geteuid() }
}

fn verify_private_dir(path: &Path, euid: u32) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    meta.is_dir()
        && !meta.file_type().is_symlink()
        && meta.uid() == euid
        && (meta.mode() & 0o077) == 0
}

fn ensure_private_dir(path: &Path, euid: u32) -> Option<PathBuf> {
    if path.as_os_str().len() > 64 {
        return None;
    }
    // Create atomically with 0o700 so concurrent threads/processes never observe `AlreadyExists`
    // on a transient 0o755 directory and fall back to a different `socket_dir` root.
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    verify_private_dir(path, euid).then(|| path.to_path_buf())
}

fn socket_dir() -> Option<PathBuf> {
    let euid = current_euid();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let base = PathBuf::from(runtime);
        if base.is_absolute() && verify_private_dir(&base, euid) {
            if let Some(dir) = ensure_private_dir(&base.join("cn-rune"), euid) {
                return Some(dir);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        let base = PathBuf::from(tmpdir);
        if base.is_absolute() && base.as_os_str().len() <= 54 {
            if let Some(dir) = ensure_private_dir(&base.join("cn-rune"), euid) {
                return Some(dir);
            }
        }
    }
    ensure_private_dir(&PathBuf::from(format!("/tmp/cn-rune-{euid}")), euid)
}

fn scope_digest_hex(scope_id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in scope_id.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("l{hash:016x}")
}

fn scope_paths(scope_id: &str) -> Option<(PathBuf, PathBuf)> {
    if scope_id.is_empty()
        || scope_id.len() > 64
        || !scope_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    let dir = socket_dir()?;
    let stem = scope_digest_hex(scope_id);
    let lock = dir.join(format!("{stem}.lock"));
    let sock = dir.join(format!("{stem}.sock"));
    (sock.as_os_str().len() < 100).then_some((lock, sock))
}

fn peer_matches_current_user(stream: &UnixStream) -> bool {
    let expected = current_euid();
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `fd` is a valid connected Unix domain socket and `cred`/`len` are properly sized.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        rc == 0 && len as usize == std::mem::size_of::<libc::ucred>() && cred.uid == expected
    }
    #[cfg(target_os = "macos")]
    {
        let mut euid: libc::uid_t = u32::MAX;
        let mut egid: libc::gid_t = u32::MAX;
        // SAFETY: `fd` is a valid connected Unix domain socket.
        let rc = unsafe { libc::getpeereid(fd, &mut euid, &mut egid) };
        rc == 0 && euid == expected
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (expected, fd);
        false
    }
}

fn create_stop_pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `fds` is a valid 2-element array; `pipe2` atomically sets CLOEXEC and NONBLOCK.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return None;
        }
        // SAFETY: `pipe2` succeeded so both descriptors are open and exclusively owned here.
        let (read_fd, write_fd) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        Some((read_fd, write_fd))
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `fds` is a valid 2-element array; descriptors are immediately wrapped in OwnedFd.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: `pipe` succeeded so both descriptors are open and exclusively owned here.
        let (read_fd, write_fd) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
            // SAFETY: Standard `fcntl` on valid owned pipe descriptors.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
                let status = libc::fcntl(fd, libc::F_GETFL);
                if status >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK);
                }
            }
        }
        Some((read_fd, write_fd))
    }
}

fn wait_stop_ms(stop_read: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd: stop_read,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` points to a single valid `pollfd` entry.
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0
}

struct LockGuard(File);
impl Drop for LockGuard {
    fn drop(&mut self) {
        // Release explicitly before close; concurrent forks can briefly duplicate descriptors.
        let _ = self.0.unlock();
    }
}

fn try_acquire_owner_lock(path: &Path) -> Option<LockGuard> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != current_euid() {
        return None;
    }
    file.try_lock().ok()?;
    Some(LockGuard(file))
}

fn serve_client(
    mut stream: UnixStream,
    focus_existing: &AtomicBool,
    attach_state: &Mutex<AttachState>,
    on_focus: &dyn Fn(Option<String>),
    on_renew: &dyn Fn() -> Option<AttachState>,
) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    if !peer_matches_current_user(&stream) {
        return;
    }
    let Ok(req) = read_line(&mut stream, 16) else {
        return;
    };
    if req == "RENEW\n" {
        let state = on_renew().unwrap_or(AttachState::Inactive);
        let reply = format_attach_line(&state);
        if stream.write_all(reply.as_bytes()).is_ok() {
            let mut eof = [0u8; 4];
            let _ = stream.read(&mut eof);
        }
        return;
    }
    let want_attach_only = if req == "ASK\n" {
        false
    } else if req == "ATTACH\n" {
        true
    } else {
        return;
    };
    if !want_attach_only && focus_existing.load(Ordering::Acquire) {
        let reply = format!("FOCUS {}{CAPABILITY}", std::process::id());
        if stream.write_all(reply.as_bytes()).is_err() {
            return;
        }
        let Ok(ack) = read_line(&mut stream, ACK_LIMIT) else {
            return;
        };
        let Some(token) = parse_acknowledgement(&ack) else {
            return;
        };
        if !dispatch_focus(focus_existing, || on_focus(token.map(str::to_owned))) {
            return;
        }
        let _ = stream.write_all(b"DONE\n");
        let mut eof = [0u8; 4];
        let _ = stream.read(&mut eof);
        return;
    }
    let state = attach_state
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or(AttachState::Inactive);
    let reply = format_attach_line(&state);
    if stream.write_all(reply.as_bytes()).is_ok() {
        let mut eof = [0u8; 4];
        let _ = stream.read(&mut eof);
    }
}

fn read_line(stream: &mut UnixStream, limit: u64) -> io::Result<String> {
    let mut text = String::new();
    BufReader::new(stream.take(limit)).read_line(&mut text)?;
    Ok(text)
}

fn connect_owner(scope_id: &str) -> Option<UnixStream> {
    let (_, sock_path) = scope_paths(scope_id)?;
    let deadline = Instant::now() + CONNECT_DEADLINE;
    loop {
        match UnixStream::connect(&sock_path) {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                if !peer_matches_current_user(&stream) {
                    return None;
                }
                return Some(stream);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

pub fn try_enter(scope_id: &str, allow_focus: bool) -> SecondLaunch {
    let wayland = cfg!(target_os = "linux")
        && !cfg!(test)
        && ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .into_iter()
            .any(|key| std::env::var(key).is_ok_and(|value| !value.is_empty()));
    let activation = if wayland {
        std::env::var("XDG_ACTIVATION_TOKEN").ok()
    } else if cfg!(target_os = "linux") && !cfg!(test) {
        ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|token| usable_token(token))
    } else {
        None
    }
    .filter(|token| usable_token(token));
    try_enter_with(scope_id, allow_focus, wayland, activation.as_deref())
}

fn try_enter_with(
    scope_id: &str,
    allow_focus: bool,
    require_token: bool,
    activation: Option<&str>,
) -> SecondLaunch {
    if !allow_focus || (require_token && activation.is_none()) {
        return match query_attach(scope_id) {
            AttachProbe::Ready(target) => SecondLaunch::Attach(target),
            AttachProbe::Wait | AttachProbe::None => SecondLaunch::Proceed,
        };
    }
    let Some(mut stream) = connect_owner(scope_id) else {
        return SecondLaunch::Proceed;
    };
    if stream.write_all(b"ASK\n").is_err() {
        return SecondLaunch::Proceed;
    }
    let Ok(text) = read_line(&mut stream, 512) else {
        return SecondLaunch::Proceed;
    };
    if text.starts_with("FOCUS ") {
        let ack = acknowledgement(&text, activation);
        if require_token && ack == "OK\n" {
            drop(stream);
            return try_enter_with(scope_id, false, false, None);
        }
        let mut done = [0u8; 5];
        if stream.write_all(ack.as_bytes()).is_ok()
            && stream.read_exact(&mut done).is_ok()
            && done == *b"DONE\n"
        {
            return SecondLaunch::FocusedExisting;
        }
        return SecondLaunch::Proceed;
    }
    match parse_attach_response(&text) {
        AttachProbe::Ready(target) => SecondLaunch::Attach(target),
        AttachProbe::Wait | AttachProbe::None => SecondLaunch::Proceed,
    }
}

pub fn query_attach(scope_id: &str) -> AttachProbe {
    query_command(scope_id, b"ATTACH\n", IO_TIMEOUT)
}

pub fn request_renew(scope_id: &str) -> AttachProbe {
    query_command(scope_id, b"RENEW\n", RENEW_TIMEOUT)
}

fn query_command(scope_id: &str, command: &[u8], read_timeout: Duration) -> AttachProbe {
    let Some(mut stream) = connect_owner(scope_id) else {
        return AttachProbe::None;
    };
    let _ = stream.set_read_timeout(Some(read_timeout));
    if stream.write_all(command).is_err() {
        return AttachProbe::None;
    }
    let mut buf = [0u8; 512];
    let Ok(n) = stream.read(&mut buf) else {
        return AttachProbe::None;
    };
    let Ok(text) = std::str::from_utf8(&buf[..n]) else {
        return AttachProbe::None;
    };
    parse_attach_response(text)
}

#[cfg(test)]
pub(super) fn socket_ready(scope_id: &str) -> bool {
    scope_paths(scope_id).is_some_and(|(_, sock)| sock.exists())
}

pub struct Coordinator {
    stop_flag: Arc<AtomicBool>,
    stop_write: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

impl Coordinator {
    pub fn start(
        scope_id: &str,
        focus_existing: Arc<AtomicBool>,
        attach_state: Arc<Mutex<AttachState>>,
        on_focus: impl Fn(Option<String>) + Send + 'static,
        on_renew: impl Fn() -> Option<AttachState> + Send + 'static,
    ) -> Option<Self> {
        let (lock_path, sock_path) = scope_paths(scope_id)?;
        let (stop_read, stop_write) = create_stop_pipe()?;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_flag);
        let thread = thread::Builder::new()
            .name("codenomad-launch-owner".into())
            .spawn(move || {
                let lock = loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(guard) = try_acquire_owner_lock(&lock_path) {
                        break guard;
                    }
                    if wait_stop_ms(stop_read.as_raw_fd(), TAKEOVER_POLL_MS) {
                        return;
                    }
                };
                let _ = fs::remove_file(&sock_path);
                let Ok(listener) = UnixListener::bind(&sock_path) else {
                    drop(lock);
                    return;
                };
                let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
                if listener.set_nonblocking(true).is_err() {
                    let _ = fs::remove_file(&sock_path);
                    drop(lock);
                    return;
                }
                while !worker_stop.load(Ordering::Acquire) {
                    let mut pfds = [
                        libc::pollfd {
                            fd: stop_read.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    // SAFETY: `pfds` points to 2 valid `pollfd` entries.
                    let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
                    if rc < 0 {
                        if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                        {
                            continue;
                        }
                        break;
                    }
                    if (pfds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                        break;
                    }
                    if (pfds[1].revents & libc::POLLIN) != 0 {
                        while let Ok((stream, _)) = listener.accept() {
                            let _ = stream.set_nonblocking(false);
                            serve_client(
                                stream,
                                &focus_existing,
                                &attach_state,
                                &on_focus,
                                &on_renew,
                            );
                        }
                    }
                }
                drop(listener);
                let _ = fs::remove_file(&sock_path);
                drop(lock);
            })
            .ok()?;
        Some(Self {
            stop_flag,
            stop_write,
            thread: Some(thread),
        })
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        let byte = [1u8; 1];
        // SAFETY: Writing 1 byte to the non-blocking self-pipe wakes `poll` immediately.
        unsafe {
            let _ = libc::write(self.stop_write.as_raw_fd(), byte.as_ptr().cast(), 1);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod unix_tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn focus_acknowledgement_delivers_the_tokens_to_the_owner() {
        let (mut client, server) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        let owner = thread::spawn(move || {
            let received = Mutex::new(None);
            serve_client(
                server,
                &AtomicBool::new(true),
                &Mutex::new(AttachState::Inactive),
                &|token| *received.lock().unwrap() = token,
                &|| None,
            );
            received.into_inner().unwrap()
        });
        client.write_all(b"ASK\n").unwrap();
        let offer = read_line(&mut client, 512).unwrap();
        assert!(offer.starts_with("FOCUS "));
        let ack = acknowledgement(&offer, Some("wayland-token"));
        client.write_all(ack.as_bytes()).unwrap();
        assert_eq!(read_line(&mut client, 16).unwrap(), "DONE\n");
        drop(client);
        assert_eq!(owner.join().unwrap().as_deref(), Some("wayland-token"));
    }

    #[test]
    fn ensure_private_dir_is_atomic_under_concurrent_creation() {
        struct RemoveOnDrop(PathBuf);
        impl Drop for RemoveOnDrop {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let euid = current_euid();
        let pid = std::process::id();
        for round in 0..16 {
            let target = PathBuf::from(format!("/tmp/cn-r-atomic-{pid}-{round}"));
            let _ = fs::remove_dir_all(&target);
            let _cleanup = RemoveOnDrop(target.clone());
            let barrier = Arc::new(Barrier::new(8));
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let barrier = Arc::clone(&barrier);
                    let target = target.clone();
                    thread::spawn(move || {
                        barrier.wait();
                        ensure_private_dir(&target, euid)
                    })
                })
                .collect();
            for handle in handles {
                assert_eq!(
                    handle.join().unwrap().as_deref(),
                    Some(target.as_path()),
                    "every racing caller must observe private 0700 dir without falling back"
                );
            }
            let mode = fs::symlink_metadata(&target).unwrap().mode() & 0o777;
            assert_eq!(mode, 0o700, "private dir must be created with 0700 mode");
        }
    }
}
