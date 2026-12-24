//! macOS and iOS microphone and speaker streams through AudioToolbox queues.
//!
//! Each queue belongs to the thread that created it: its callbacks only run while that thread
//! waits in `read` or `wait`.
mod permission;
mod session;

pub(super) use permission::ensure_permission;

use super::{CaptureError, live_audio::OutputStreamCmd};
use session::Session;
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{self, NonNull},
    time::{Duration, Instant},
};

type AudioQueueRef = *mut c_void;

#[repr(C)]
struct StreamFormat {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioQueueBuffer {
    capacity: u32,
    data: *mut c_void,
    byte_count: u32,
    user_data: *mut c_void,
    packet_description_capacity: u32,
    packet_descriptions: *mut c_void,
    packet_description_count: u32,
}

type OutputCallback = unsafe extern "C" fn(*mut c_void, AudioQueueRef, *mut AudioQueueBuffer);

type InputCallback = unsafe extern "C" fn(
    *mut c_void,
    AudioQueueRef,
    *mut AudioQueueBuffer,
    *const c_void,
    u32,
    *const c_void,
);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewInput(
        format: *const StreamFormat,
        callback: InputCallback,
        state: *mut c_void,
        run_loop: *mut c_void,
        mode: *const c_void,
        flags: u32,
        queue: *mut AudioQueueRef,
    ) -> i32;
    fn AudioQueueNewOutput(
        format: *const StreamFormat,
        callback: OutputCallback,
        state: *mut c_void,
        run_loop: *mut c_void,
        mode: *const c_void,
        flags: u32,
        queue: *mut AudioQueueRef,
    ) -> i32;
    fn AudioQueueFreeBuffer(queue: AudioQueueRef, buffer: *mut AudioQueueBuffer) -> i32;
    fn AudioQueueReset(queue: AudioQueueRef) -> i32;
    fn AudioQueueAllocateBuffer(
        queue: AudioQueueRef,
        size: u32,
        buffer: *mut *mut AudioQueueBuffer,
    ) -> i32;
    fn AudioQueueEnqueueBuffer(
        queue: AudioQueueRef,
        buffer: *mut AudioQueueBuffer,
        packets: u32,
        descriptions: *const c_void,
    ) -> i32;
    fn AudioQueueStart(queue: AudioQueueRef, start_time: *const c_void) -> i32;
    fn AudioQueueStop(queue: AudioQueueRef, immediate: u8) -> i32;
    fn AudioQueueDispose(queue: AudioQueueRef, immediate: u8) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: u8) -> i32;
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[cfg(target_os = "macos")]
#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object_id: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

#[cfg(target_os = "ios")]
pub(super) fn available() -> bool {
    true
}

/// Whether the Mac has a microphone.
#[cfg(target_os = "macos")]
pub(super) fn available() -> bool {
    let address = PropertyAddress {
        selector: u32::from_be_bytes(*b"dIn "), // kAudioHardwarePropertyDefaultInputDevice
        scope: u32::from_be_bytes(*b"glob"),
        element: 0,
    };
    let mut device = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: object 1 is the system object; the property returns one AudioDeviceID (u32).
    let status = unsafe {
        AudioObjectGetPropertyData(
            1,
            &address,
            0,
            ptr::null(),
            &mut size,
            (&raw mut device).cast(),
        )
    };
    status == 0 && size == size_of::<u32>() as u32 && device != 0
}

fn pcm16_mono(rate: u32) -> StreamFormat {
    StreamFormat {
        sample_rate: f64::from(rate),
        format_id: u32::from_be_bytes(*b"lpcm"),
        format_flags: (1 << 2) | (1 << 3), // SignedInteger | Packed; little-endian.
        bytes_per_packet: 2,
        frames_per_packet: 1,
        bytes_per_frame: 2,
        channels_per_frame: 1,
        bits_per_channel: 16,
        reserved: 0,
    }
}

/// Runs the callbacks due on this thread, for `span` at most.
fn run_callbacks(span: Duration) -> Result<(), CaptureError> {
    // SAFETY: the calling thread owns this run loop and holds no reference to a queue's state.
    match unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, span.as_secs_f64(), 1) } {
        1 | 2 => Err(CaptureError::Failed), // Finished or stopped: no queue is attached.
        _ => Ok(()),
    }
}

fn check(status: i32) -> Result<(), CaptureError> {
    match status {
        0 => Ok(()),
        -66676 => Err(CaptureError::PermissionDenied), // kAudioQueueErr_Permissions
        -66680 | -66671 => Err(CaptureError::Unavailable), // InvalidDevice / QueueInvalidated
        _ => Err(CaptureError::Failed),
    }
}

/// A live queue and the state its callbacks receive.
struct Queue<T> {
    raw: AudioQueueRef,
    state: NonNull<T>,
}

impl<T> Queue<T> {
    fn new(
        state: T,
        create: impl FnOnce(*mut c_void, *mut AudioQueueRef) -> i32,
    ) -> Result<Self, CaptureError> {
        let mut queue = Self {
            raw: ptr::null_mut(),
            state: Box::leak(Box::new(state)).into(),
        };
        check(create(queue.state.as_ptr().cast(), &mut queue.raw))?;
        if queue.raw.is_null() {
            return Err(CaptureError::Failed);
        }
        Ok(queue)
    }

    fn state(&mut self) -> &mut T {
        // SAFETY: the allocation lives as long as `self`, and callbacks only run inside
        // AudioToolbox and run loop calls, which no caller makes while holding this reference.
        unsafe { self.state.as_mut() }
    }

    /// Synchronous: no callback runs after it.
    fn dispose(&mut self) -> Result<(), CaptureError> {
        let raw = std::mem::replace(&mut self.raw, ptr::null_mut());
        if raw.is_null() {
            return Ok(());
        }
        // SAFETY: the queue is live and its state outlives both calls.
        let (stop, dispose) = unsafe { (AudioQueueStop(raw, 1), AudioQueueDispose(raw, 1)) };
        check(stop).and(check(dispose))
    }
}

impl<T> Drop for Queue<T> {
    fn drop(&mut self) {
        let _ = self.dispose();
        // SAFETY: disposal ended the callbacks, and only this owner reclaims the state.
        drop(unsafe { Box::from_raw(self.state.as_ptr()) });
    }
}

struct Heard {
    pcm: Vec<u8>,
    error: Option<CaptureError>,
    last_buffer: Instant,
    closing: bool,
}

/// The default microphone, as mono signed 16-bit PCM. The session outlives its queue.
pub(super) struct Input(Queue<Heard>, #[allow(dead_code)] Session);

impl Input {
    pub(super) fn new(rate: u32) -> Result<Self, CaptureError> {
        let session = Session::begin(true)?;
        let heard = Heard {
            pcm: Vec::new(),
            error: None,
            last_buffer: Instant::now(),
            closing: false,
        };
        let format = pcm16_mono(rate);
        let queue = Queue::new(heard, |state, raw| {
            // SAFETY: the format is consumed during creation; `Queue` owns the state.
            unsafe {
                AudioQueueNewInput(
                    &format,
                    input_buffer,
                    state,
                    CFRunLoopGetCurrent(),
                    kCFRunLoopDefaultMode,
                    0,
                    raw,
                )
            }
        })?;
        // Three 20 ms buffers keep the callback responsive without starving the device.
        for _ in 0..3 {
            let mut buffer = ptr::null_mut();
            // SAFETY: the live audio queue owns each allocated buffer.
            check(unsafe { AudioQueueAllocateBuffer(queue.raw, rate / 50 * 2, &mut buffer) })?;
            if buffer.is_null() {
                return Err(CaptureError::Failed);
            }
            // SAFETY: buffer belongs to this queue, and PCM has no packet descriptions.
            check(unsafe { AudioQueueEnqueueBuffer(queue.raw, buffer, 0, ptr::null()) })?;
        }
        Ok(Self(queue, session))
    }

    pub(super) fn start(&mut self) -> Result<(), CaptureError> {
        // SAFETY: the queue is live with enqueued buffers; null means start immediately.
        check(unsafe { AudioQueueStart(self.0.raw, ptr::null()) })?;
        self.0.state().last_buffer = Instant::now();
        Ok(())
    }

    /// What the microphone recorded since the last read, waiting for `span` at most.
    pub(super) fn read(&mut self, span: Duration) -> Result<Vec<u8>, CaptureError> {
        run_callbacks(span)?;
        let heard = self.0.state();
        if let Some(error) = heard.error {
            return Err(error);
        }
        if heard.last_buffer.elapsed() >= Duration::from_secs(3) || Session::interrupted() {
            return Err(CaptureError::Failed);
        }
        Ok(std::mem::take(&mut heard.pcm))
    }

    /// Stops the microphone and returns what it recorded since the last read.
    pub(super) fn finish(mut self) -> Result<Vec<u8>, CaptureError> {
        self.close()?;
        let heard = self.0.state();
        match heard.error {
            Some(error) => Err(error),
            None => Ok(std::mem::take(&mut heard.pcm)),
        }
    }

    fn close(&mut self) -> Result<(), CaptureError> {
        // Stopping can run pending callbacks, which must not enqueue their buffer again.
        self.0.state().closing = true;
        self.0.dispose()
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

unsafe extern "C" fn input_buffer(
    state: *mut c_void,
    queue: AudioQueueRef,
    buffer: *mut AudioQueueBuffer,
    _timestamp: *const c_void,
    _packet_count: u32,
    _packet_descriptions: *const c_void,
) {
    let state = state.cast::<Heard>();
    // SAFETY: AudioQueue supplies its live buffer and the context passed to NewInput.
    // The callback executes on the owning worker's run loop. Release Rust borrows
    // before handing the buffer back to AudioToolbox.
    unsafe {
        let requeue = {
            let state = &mut *state;
            let buffer = &*buffer;
            if buffer.byte_count > buffer.capacity
                || buffer.data.is_null()
                || !buffer.byte_count.is_multiple_of(2)
            {
                state.error = Some(CaptureError::Failed);
                return;
            }
            if buffer.byte_count != 0 {
                let bytes = std::slice::from_raw_parts(
                    buffer.data.cast::<u8>(),
                    buffer.byte_count as usize,
                );
                state.pcm.extend_from_slice(bytes);
                state.last_buffer = Instant::now();
            }
            !state.closing && state.error.is_none()
        };
        if requeue && let Err(error) = check(AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null()))
        {
            (*state).error = Some(error);
        }
    }
}

#[derive(Default)]
struct Spoken {
    /// Changes when the pending audio is dropped, so its buffers no longer count.
    generation: usize,
    pending: usize,
    played: usize,
}

/// The default speaker, for mono signed 16-bit PCM. The session outlives its queue.
struct Output(Queue<Spoken>, #[allow(dead_code)] Session);

impl Output {
    fn new(rate: u32, call: bool) -> Result<Self, CaptureError> {
        let session = Session::begin(call)?;
        let format = pcm16_mono(rate);
        let queue = Queue::new(Spoken::default(), |state, raw| {
            // SAFETY: the format is consumed during creation; `Queue` owns the state.
            unsafe {
                AudioQueueNewOutput(
                    &format,
                    output_buffer,
                    state,
                    CFRunLoopGetCurrent(),
                    kCFRunLoopDefaultMode,
                    0,
                    raw,
                )
            }
        })?;
        // SAFETY: the queue is live; it stays silent until a buffer arrives.
        check(unsafe { AudioQueueStart(queue.raw, ptr::null()) })?;
        Ok(Self(queue, session))
    }

    fn play(&mut self, pcm: &[u8]) -> Result<(), CaptureError> {
        let pcm = &pcm[..pcm.len() & !1];
        if pcm.is_empty() {
            return Ok(());
        }
        let size = u32::try_from(pcm.len()).map_err(|_| CaptureError::Failed)?;
        let mut buffer = ptr::null_mut();
        // SAFETY: the live queue owns the allocated buffer.
        check(unsafe { AudioQueueAllocateBuffer(self.0.raw, size, &mut buffer) })?;
        if buffer.is_null() {
            return Err(CaptureError::Failed);
        }
        let generation = self.0.state().generation;
        // SAFETY: the new buffer holds `size` bytes and nothing else uses it yet. A refused
        // buffer goes with its queue.
        check(unsafe {
            ptr::copy_nonoverlapping(pcm.as_ptr(), (*buffer).data.cast(), pcm.len());
            (*buffer).byte_count = size;
            (*buffer).user_data = ptr::without_provenance_mut(generation);
            AudioQueueEnqueueBuffer(self.0.raw, buffer, 0, ptr::null())
        })?;
        self.0.state().pending += 1;
        Ok(())
    }

    /// Drops the audio not played yet.
    fn flush(&mut self) -> Result<(), CaptureError> {
        let spoken = self.0.state();
        spoken.generation = spoken.generation.wrapping_add(1);
        spoken.pending = 0;
        // SAFETY: the queue is live and keeps running after a reset.
        check(unsafe { AudioQueueReset(self.0.raw) })
    }

    fn playing(&mut self) -> bool {
        self.0.state().pending != 0
    }

    /// Waits for `span` at most and returns how many bytes finished playing.
    fn wait(&mut self, span: Duration) -> Result<usize, CaptureError> {
        run_callbacks(span)?;
        Ok(std::mem::take(&mut self.0.state().played))
    }
}

unsafe extern "C" fn output_buffer(
    state: *mut c_void,
    queue: AudioQueueRef,
    buffer: *mut AudioQueueBuffer,
) {
    // SAFETY: AudioQueue returns a buffer it no longer uses, with the context passed to
    // NewOutput. The callback runs on the owning thread, outside any other borrow.
    unsafe {
        let spoken = &mut *state.cast::<Spoken>();
        if (*buffer).user_data.addr() == spoken.generation {
            spoken.pending = spoken.pending.saturating_sub(1);
            spoken.played += (*buffer).byte_count as usize;
        }
        AudioQueueFreeBuffer(queue, buffer);
    }
}

/// Streams the microphone until `on_chunk` returns `false`. An empty chunk only asks whether to
/// go on.
pub(super) fn stream_input(
    rate: u32,
    _call: bool,
    on_chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), CaptureError> {
    let on_chunk = RefCell::new(on_chunk);
    let wanted = || (on_chunk.borrow_mut())(&[]);
    if let Err(error) = ensure_permission(&wanted) {
        return if wanted() { Err(error) } else { Ok(()) };
    }
    let mut input = Input::new(rate)?;
    input.start()?;
    loop {
        let pcm = input.read(Duration::from_millis(20))?;
        if !(on_chunk.borrow_mut())(&pcm) {
            return Ok(());
        }
    }
}

/// Plays what `next_cmd` hands over until it closes or something else takes the sound over.
/// `on_played` counts the audio that finished playing, never what a flush dropped.
pub(super) fn stream_output(
    rate: u32,
    call: bool,
    mut next_cmd: impl FnMut() -> OutputStreamCmd,
    mut on_playing: impl FnMut(bool),
    mut on_played: impl FnMut(usize),
) -> Result<(), CaptureError> {
    let mut output = Output::new(rate, call)?;
    let mut playing = false;
    let result = (|| loop {
        let closing = loop {
            match next_cmd() {
                OutputStreamCmd::Chunk(pcm) => output.play(&pcm)?,
                OutputStreamCmd::Flush => {
                    on_played(output.wait(Duration::ZERO)?);
                    output.flush()?;
                }
                OutputStreamCmd::Idle => break Session::interrupted(),
                OutputStreamCmd::Close => break true,
            }
        };
        if output.playing() != playing {
            playing = !playing;
            on_playing(playing);
        }
        on_played(output.wait(Duration::from_millis(if closing { 0 } else { 15 }))?);
        if closing {
            return Ok(());
        }
    })();
    if playing {
        on_playing(false);
    }
    result
}
