#[cfg(not(target_os = "android"))]
mod native;

use super::{
    CaptureError, CaptureHandle, RecordedAudio,
    pcm::{self, Mode, Pcm},
};
use codenomad_client::Wake;
use std::{
    io::{self, Read},
    os::fd::AsRawFd,
    os::unix::fs::PermissionsExt,
    process::{Child, Command, ExitStatus, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

const START_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_GRACE: Duration = Duration::from_millis(250);
const POLL_MS: i32 = 20;

#[cfg(not(target_os = "android"))]
const WORKER_FLAG: &str = "--rune-microphone-worker";
const NO_LIBRARIES: i32 = 5;
const START_TIMED_OUT: i32 = 6;

pub(super) fn available() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if let Ok(guard) = CACHE.lock()
        && let Some((at, available)) = *guard
        && at.elapsed() < Duration::from_secs(5)
    {
        return available;
    }
    // Test backend support here; opening an actual input belongs to the consented capture.
    let available = native_supported()
        || ["parec", "pw-record", "arecord"]
            .into_iter()
            .any(|name| find_binary(name).is_some());
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((Instant::now(), available));
    }
    available
}

fn native_supported() -> bool {
    #[cfg(not(target_os = "android"))]
    {
        native::supported()
    }
    #[cfg(target_os = "android")]
    {
        false
    }
}

pub(super) fn start(
    rate: u32,
    max_audio_bytes: usize,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    let rate = pcm::capture_rate(rate);
    pcm::spawn(wake, move |control, started| {
        let mut pcm = Pcm::new(rate, max_audio_bytes);
        if control() != Mode::Record || pcm.full() {
            return Err(CaptureError::Empty);
        }
        #[cfg(not(target_os = "android"))]
        {
            // pa_simple_read has no cancellation or timeout. The helper owns every native
            // handle, and its process is the last-resort cancellation boundary.
            let exe = std::env::current_exe().map_err(|_| CaptureError::Failed)?;
            let mut worker = |backend: &str| {
                let mut command = Command::new(&exe);
                command.args([
                    WORKER_FLAG,
                    &rate.to_string(),
                    &pcm::byte_limit(rate, max_audio_bytes).to_string(),
                    backend,
                ]);
                collect(&mut command, true, &mut pcm, control, started)
            };
            match worker("default")? {
                Some(START_TIMED_OUT) if control() == Mode::Record => {
                    if worker("alsa")?.is_some() {
                        return Err(CaptureError::Unavailable);
                    }
                    return pcm.finish();
                }
                Some(NO_LIBRARIES) => {}
                _ => return pcm.finish(),
            }
        }
        if control() != Mode::Record {
            return Err(CaptureError::Empty);
        }
        let mut fallback = command(rate, control).ok_or(CaptureError::Unavailable)?;
        collect(&mut fallback, false, &mut pcm, control, started)?;
        pcm.finish()
    })
}

fn find_binary(name: &str) -> Option<std::path::PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|p| p.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn command(rate: u32, control: &dyn Fn() -> Mode) -> Option<Command> {
    let rate = rate.to_string();
    for (name, args) in [
        (
            "parec",
            vec!["--format=s16le", "--rate", &rate, "--channels=1", "--raw"],
        ),
        (
            "pw-record",
            vec!["--format", "s16", "--rate", &rate, "--channels", "1", "-"],
        ),
        (
            "arecord",
            vec![
                "-q", "-f", "S16_LE", "-r", &rate, "-c", "1", "-t", "raw", "-",
            ],
        ),
    ] {
        let Some(path) = find_binary(name) else {
            continue;
        };
        let mut cmd = Command::new(&path);
        if name == "pw-record" {
            // Older PipeWire writes raw PCM to `-` and has no --raw. Newer builds
            // default to an AU container on stdout, and expose an explicit flag.
            match pw_raw_flag(&path, control) {
                Some(true) => {
                    cmd.arg("--raw");
                }
                Some(false) => {}
                None => continue,
            }
        }
        cmd.args(args);
        return Some(cmd);
    }
    None
}

fn pw_raw_flag(path: &std::path::Path, control: &dyn Fn() -> Mode) -> Option<bool> {
    let mut child = Recorder(
        Command::new(path)
            .arg("--help")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?,
    );
    let mut stdout = child.0.stdout.take()?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut help = Vec::new();
    let mut buf = [0; 4096];
    while help.len() < 16 * 1024 && Instant::now() < deadline && control() == Mode::Record {
        if readable(stdout.as_raw_fd(), POLL_MS).ok()? {
            let n = stdout.read(&mut buf).ok()?;
            if n == 0 {
                let help = std::str::from_utf8(&help).ok()?;
                return help.contains("--format").then(|| help.contains("--raw"));
            }
            help.extend_from_slice(&buf[..n]);
        }
    }
    None
}

struct Recorder(Child);

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn collect(
    command: &mut Command,
    native: bool,
    pcm: &mut Pcm,
    control: &dyn Fn() -> Mode,
    started: &dyn Fn(),
) -> Result<Option<i32>, CaptureError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only libc syscalls and error construction run after fork. The parent
        // check closes the race where it exits before the death signal is installed.
        unsafe {
            let parent = libc::getpid();
            command.pre_exec(move || {
                if libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    libc::SIGKILL as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                ) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                Ok(())
            });
        }
    }
    let stdin = if native {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut child = Recorder(
        command
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| match err.kind() {
                io::ErrorKind::PermissionDenied => CaptureError::PermissionDenied,
                io::ErrorKind::NotFound => CaptureError::Unavailable,
                _ => CaptureError::Failed,
            })?,
    );
    let mut stdout = child.0.stdout.take().ok_or(CaptureError::Failed)?;
    let mut ready = !native;
    if ready {
        started();
    }
    let mut deadline = if native {
        Instant::now() + START_TIMEOUT
    } else {
        recording_deadline()
    };
    let mut stopping = false;
    let mut eof = false;
    let mut buf = [0; 4096];
    loop {
        let mode = control();
        if mode == Mode::Cancel {
            return Err(CaptureError::Empty);
        }
        if !stopping
            && (mode == Mode::Finish || pcm.full() || (ready && Instant::now() >= deadline))
        {
            if !native {
                break;
            }
            child.0.stdin.take();
            stopping = true;
            deadline = Instant::now() + STOP_GRACE;
        }
        if Instant::now() >= deadline {
            if !stopping && !ready {
                return Ok(Some(START_TIMED_OUT));
            }
            break;
        }
        if eof {
            if let Some(status) = child.0.try_wait().map_err(|_| CaptureError::Failed)? {
                return if stopping {
                    Ok(None)
                } else {
                    child_result(status, native, ready)
                };
            }
            std::thread::sleep(Duration::from_millis(POLL_MS as u64));
            continue;
        }
        if !readable(stdout.as_raw_fd(), POLL_MS).map_err(|_| CaptureError::Failed)? {
            continue;
        }
        match stdout.read(&mut buf) {
            Ok(0) => eof = true,
            Ok(n) if !ready => {
                let samples = pcm::worker_payload(&buf[..n])?;
                ready = true;
                if !stopping {
                    deadline = recording_deadline();
                    started();
                }
                pcm.push(samples);
            }
            Ok(n) => pcm.push(&buf[..n]),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(CaptureError::Failed),
        }
    }
    Ok(None)
}

fn child_result(
    status: ExitStatus,
    native: bool,
    ready: bool,
) -> Result<Option<i32>, CaptureError> {
    if native {
        return match (ready, status.code()) {
            (_, Some(0)) => Ok(None),
            (false, Some(NO_LIBRARIES)) => Ok(Some(NO_LIBRARIES)),
            (false, Some(2)) => Err(CaptureError::Unavailable),
            (_, Some(3)) => Err(CaptureError::PermissionDenied),
            _ => Err(CaptureError::Failed),
        };
    }
    if status.success() {
        Ok(None)
    } else {
        Err(CaptureError::Failed)
    }
}

fn recording_deadline() -> Instant {
    Instant::now() + Duration::from_secs(crate::platform::speech::wav::MAX_RECORDING_SECONDS as u64)
}

fn readable(fd: libc::c_int, timeout: libc::c_int) -> io::Result<bool> {
    let mut item = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `item` is a live writable array of one pollfd. A pipe also reports EOF as HUP.
    match unsafe { libc::poll(&mut item, 1, timeout) } {
        n if n >= 0 => Ok(n != 0),
        _ => {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(err)
            }
        }
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn dispatch_worker() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != WORKER_FLAG) {
        return;
    }
    let mut number = || args.next()?.to_str()?.parse::<usize>().ok();
    let status = match (number(), number(), args.next()) {
        (Some(rate), Some(limit), Some(backend))
            if [super::API_PCM_RATE as usize, super::HEX_PCM_RATE as usize].contains(&rate)
                && limit >= 2
                && limit == pcm::byte_limit(rate as u32, limit) =>
        {
            match backend.to_str() {
                Some("default") => native::record(rate as u32, limit, true),
                Some("alsa") => native::record(rate as u32, limit, false),
                _ => 4,
            }
        }
        _ => 4,
    };
    std::process::exit(status);
}
