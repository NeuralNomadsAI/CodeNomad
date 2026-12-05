use super::{NO_LIBRARIES, pcm::WORKER_READY, readable};
use libc::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::{
    ffi::CStr,
    io::{self, Write},
    mem,
    ptr::{self, NonNull},
    time::Duration,
};

const UNAVAILABLE: i32 = 2;
const DENIED: i32 = 3;
const FAILED: i32 = 4;
const CHUNK_FRAMES: usize = 320;

struct Library(NonNull<c_void>);

impl Library {
    fn open(soname: &CStr) -> Option<Self> {
        // SAFETY: soname is NUL-terminated; a successful open returns an owned handle.
        NonNull::new(unsafe { libc::dlopen(soname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) })
            .map(Self)
    }

    /// The caller must specify the exported symbol's actual C function signature.
    unsafe fn symbol<T: Copy>(&self, name: &CStr) -> Option<T> {
        assert_eq!(mem::size_of::<T>(), mem::size_of::<*mut c_void>());
        // SAFETY: the library is open, name is NUL-terminated and the caller supplies the ABI.
        let ptr = unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) };
        (!ptr.is_null()).then(|| unsafe { mem::transmute_copy(&ptr) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this is the owned handle returned by dlopen; every stream has already closed.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct PaBufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

// pulse/{simple,sample,def}.h
type PaSimpleNew = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_uint,
    *const c_char,
    *const c_char,
    *const PaSampleSpec,
    *const c_void,
    *const PaBufferAttr,
    *mut c_int,
) -> *mut c_void;

struct PulseApi {
    new: PaSimpleNew,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int,
    free: unsafe extern "C" fn(*mut c_void),
    _library: Library,
}

impl PulseApi {
    fn load() -> Option<Self> {
        let lib = Library::open(c"libpulse-simple.so.0")?;
        // SAFETY: these names have the PulseAudio Simple API signatures declared above.
        unsafe {
            Some(Self {
                new: lib.symbol(c"pa_simple_new")?,
                read: lib.symbol(c"pa_simple_read")?,
                free: lib.symbol(c"pa_simple_free")?,
                _library: lib,
            })
        }
    }

    fn open(&self, rate: u32) -> Result<Pulse<'_>, i32> {
        const PA_STREAM_RECORD: c_uint = 2;
        const PA_SAMPLE_S16LE: c_int = 3;
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate,
            channels: 1,
        };
        let attr = PaBufferAttr {
            maxlength: u32::MAX,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: rate * 2 / 50, // 20 ms
        };
        let mut error = 0;
        // SAFETY: the inputs are valid through the call; null selects server, input and
        // channel-map defaults. The returned stream borrows the loaded API.
        let handle = unsafe {
            (self.new)(
                ptr::null(),
                c"CodeNomad Rune".as_ptr(),
                PA_STREAM_RECORD,
                ptr::null(),
                c"Microphone".as_ptr(),
                &spec,
                ptr::null(),
                &attr,
                &mut error,
            )
        };
        NonNull::new(handle)
            .map(|handle| Pulse { api: self, handle })
            .ok_or(match error {
                1 | 9 => DENIED,                    // PA_ERR_ACCESS, PA_ERR_AUTHKEY
                5 | 6 | 8 | 13 | 26 => UNAVAILABLE, // No source/server, timeout, invalid server or busy.
                _ => FAILED,
            })
    }
}

struct Pulse<'a> {
    api: &'a PulseApi,
    handle: NonNull<c_void>,
}

impl Pulse<'_> {
    fn read(&mut self, dst: &mut [u8]) -> Result<usize, i32> {
        let mut error = 0;
        // SAFETY: this stream is open and used by this thread only. dst is writable for
        // its full byte length; pa_simple_read fills exactly that length on success.
        let result = unsafe {
            (self.api.read)(
                self.handle.as_ptr(),
                dst.as_mut_ptr().cast(),
                dst.len(),
                &mut error,
            )
        };
        if result == 0 {
            Ok(dst.len())
        } else if error == 1 {
            Err(DENIED)
        } else {
            Err(FAILED)
        }
    }
}

impl Drop for Pulse<'_> {
    fn drop(&mut self) {
        // SAFETY: the stream is still open, no read is in flight, and the library is loaded.
        unsafe { (self.api.free)(self.handle.as_ptr()) };
    }
}

// alsa/pcm.h: snd_pcm_{s,u}frames_t are {signed,unsigned} long, not int.
struct AlsaApi {
    open: unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_uint, c_int) -> c_int,
    set_params:
        unsafe extern "C" fn(*mut c_void, c_int, c_uint, c_uint, c_uint, c_int, c_uint) -> c_int,
    read: unsafe extern "C" fn(*mut c_void, *mut c_void, c_ulong) -> c_long,
    prepare: unsafe extern "C" fn(*mut c_void) -> c_int,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
    _library: Library,
}

impl AlsaApi {
    fn load() -> Option<Self> {
        let lib = Library::open(c"libasound.so.2")?;
        // SAFETY: these names have the ALSA PCM signatures declared above.
        unsafe {
            Some(Self {
                open: lib.symbol(c"snd_pcm_open")?,
                set_params: lib.symbol(c"snd_pcm_set_params")?,
                read: lib.symbol(c"snd_pcm_readi")?,
                prepare: lib.symbol(c"snd_pcm_prepare")?,
                close: lib.symbol(c"snd_pcm_close")?,
                _library: lib,
            })
        }
    }

    fn open(&self, rate: u32) -> Result<Alsa<'_>, i32> {
        const SND_PCM_STREAM_CAPTURE: c_uint = 1;
        const SND_PCM_NONBLOCK: c_int = 1;
        const SND_PCM_FORMAT_S16_LE: c_int = 2;
        const SND_PCM_ACCESS_RW_INTERLEAVED: c_uint = 3;
        let mut raw = ptr::null_mut();
        // SAFETY: raw points to writable handle storage and the device name is NUL-terminated.
        let result = unsafe {
            (self.open)(
                &mut raw,
                c"default".as_ptr(),
                SND_PCM_STREAM_CAPTURE,
                SND_PCM_NONBLOCK,
            )
        };
        if result != 0 {
            return Err(alsa_open_error(result));
        }
        let handle = NonNull::new(raw).ok_or(FAILED)?;
        let stream = Alsa { api: self, handle };
        // SAFETY: the handle is valid, exclusively owned, and unconfigured.
        let result = unsafe {
            (self.set_params)(
                handle.as_ptr(),
                SND_PCM_FORMAT_S16_LE,
                SND_PCM_ACCESS_RW_INTERLEAVED,
                1,
                rate,
                1,
                80_000,
            )
        };
        if result == 0 {
            Ok(stream)
        } else {
            Err(alsa_open_error(result))
        }
    }
}

fn alsa_open_error(result: c_int) -> i32 {
    match result.checked_neg() {
        Some(libc::EACCES | libc::EPERM) => DENIED,
        Some(libc::ENOENT | libc::ENODEV | libc::ENXIO | libc::ENOSYS | libc::EBUSY) => UNAVAILABLE,
        _ => FAILED,
    }
}

struct Alsa<'a> {
    api: &'a AlsaApi,
    handle: NonNull<c_void>,
}

impl Alsa<'_> {
    fn read(&mut self, dst: &mut [u8]) -> Result<usize, i32> {
        let frames = dst.len() / 2;
        let handle = self.handle.as_ptr();
        // SAFETY: this stream reads mono S16LE into at most `frames * 2` writable bytes.
        let read = unsafe { (self.api.read)(handle, dst.as_mut_ptr().cast(), frames as c_ulong) };
        if read >= 0 {
            return (read as usize <= frames)
                .then(|| read as usize * 2)
                .ok_or(FAILED);
        }
        match read {
            n if n == -c_long::from(libc::EAGAIN) || n == -c_long::from(libc::EINTR) => Ok(0),
            // SAFETY: xrun recovery prepares the open stream, on the same thread as reads.
            n if n == -c_long::from(libc::EPIPE) && unsafe { (self.api.prepare)(handle) } == 0 => {
                Ok(0)
            }
            n if n == -c_long::from(libc::EACCES) || n == -c_long::from(libc::EPERM) => Err(DENIED),
            _ => Err(FAILED),
        }
    }
}

impl Drop for Alsa<'_> {
    fn drop(&mut self) {
        // SAFETY: the stream is still open, no read is in flight, and the library is loaded.
        unsafe { (self.api.close)(self.handle.as_ptr()) };
    }
}

pub(super) fn supported() -> bool {
    PulseApi::load().is_some() || AlsaApi::load().is_some()
}

pub(super) fn record(rate: u32, limit: usize, try_pulse: bool) -> i32 {
    if readable(libc::STDIN_FILENO, 0).unwrap_or(true) {
        return 0;
    }
    let mut pulse_error = None;
    if try_pulse && let Some(api) = PulseApi::load() {
        match api.open(rate) {
            Ok(mut pulse) => return write_pcm(rate, limit, |dst| pulse.read(dst)),
            Err(DENIED) => return DENIED,
            Err(error) => pulse_error = Some(error),
        }
    }
    if readable(libc::STDIN_FILENO, 0).unwrap_or(true) {
        return 0;
    }
    if let Some(api) = AlsaApi::load() {
        match api.open(rate) {
            Ok(mut alsa) => return write_pcm(rate, limit, |dst| alsa.read(dst)),
            Err(UNAVAILABLE) if pulse_error == Some(FAILED) => return FAILED,
            Err(error) => return error,
        }
    }
    pulse_error.unwrap_or(NO_LIBRARIES)
}

fn write_pcm(
    rate: u32,
    mut remaining: usize,
    mut read: impl FnMut(&mut [u8]) -> Result<usize, i32>,
) -> i32 {
    let mut out = io::stdout().lock();
    let mut write = |bytes: &[u8]| out.write_all(bytes).and_then(|()| out.flush()).is_ok();
    if !write(&[WORKER_READY]) {
        return FAILED;
    }
    // ALSA plugins may use typed 16-bit stores; give the byte buffer that alignment.
    let mut samples = [0i16; CHUNK_FRAMES];
    // SAFETY: i16 is initialized, has no padding or invalid bit patterns, and the
    // byte slice stays within its exclusive allocation for the duration of this loop.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(samples.as_mut_ptr().cast::<u8>(), CHUNK_FRAMES * 2)
    };
    while remaining != 0 && !readable(libc::STDIN_FILENO, 0).unwrap_or(true) {
        let chunk = remaining.min(rate as usize * 2 / 50);
        match read(&mut bytes[..chunk]) {
            Ok(0) => std::thread::sleep(Duration::from_millis(10)),
            Ok(n) if write(&bytes[..n]) => remaining -= n,
            Ok(_) => return FAILED,
            Err(error) => return error,
        }
    }
    0
}
