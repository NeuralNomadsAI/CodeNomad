mod permission;

use super::{
    CaptureError, CaptureHandle, RecordedAudio,
    pcm::{self, Mode, Pcm},
};
use codenomad_client::Wake;
use std::{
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

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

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

pub(super) fn start(
    rate: u32,
    max_audio_bytes: usize,
    wake: Wake,
) -> Result<CaptureHandle, CaptureError> {
    pcm::spawn(wake, move |control, started| {
        let rate = pcm::capture_rate(rate);
        let pcm = Pcm::new(rate, max_audio_bytes);
        if control() != Mode::Record || pcm.full() {
            return Err(CaptureError::Empty);
        }
        if !available() {
            return Err(CaptureError::Unavailable);
        }
        permission::ensure(control)?;
        if control() != Mode::Record {
            return Err(CaptureError::Empty);
        }
        let mut queue = Queue::new(rate, pcm)?;
        if control() != Mode::Record {
            return Err(CaptureError::Empty);
        }
        queue.start()?;
        started();
        let deadline = Instant::now()
            + Duration::from_secs(crate::platform::speech::wav::MAX_RECORDING_SECONDS as u64);
        while control() == Mode::Record && Instant::now() < deadline {
            let state = queue.state();
            if let Some(error) = state.error {
                return Err(error);
            }
            if state.pcm.full() {
                break;
            }
            if state.last_buffer.elapsed() >= Duration::from_secs(3) {
                return Err(CaptureError::Failed);
            }
            // SAFETY: this worker owns the queue's callback run loop. No state reference
            // remains live across this call, which can run the input callback.
            if matches!(
                unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.020, 1) },
                1 | 2
            ) {
                return Err(CaptureError::Failed);
            }
        }
        if control() == Mode::Cancel {
            return Err(CaptureError::Empty);
        }
        queue.finish()
    })
}

struct State {
    pcm: Pcm,
    error: Option<CaptureError>,
    last_buffer: Instant,
    closing: bool,
}

struct Queue {
    raw: AudioQueueRef,
    state: Option<NonNull<State>>,
    started: bool,
}

impl Queue {
    fn new(rate: u32, pcm: Pcm) -> Result<Self, CaptureError> {
        let state = Box::new(State {
            pcm,
            error: None,
            last_buffer: Instant::now(),
            closing: false,
        });
        let mut queue = Self {
            raw: ptr::null_mut(),
            state: Some(Box::leak(state).into()),
            started: false,
        };
        let format = StreamFormat {
            sample_rate: f64::from(rate),
            format_id: u32::from_be_bytes(*b"lpcm"),
            format_flags: (1 << 2) | (1 << 3), // SignedInteger | Packed; little-endian.
            bytes_per_packet: 2,
            frames_per_packet: 1,
            bytes_per_frame: 2,
            channels_per_frame: 1,
            bits_per_channel: 16,
            reserved: 0,
        };
        let mut raw = ptr::null_mut();
        // SAFETY: the format is consumed during creation, and the callback context is
        // owned by `queue` through synchronous disposal. Callbacks run on this worker.
        check(unsafe {
            AudioQueueNewInput(
                &format,
                capture_buffer,
                queue.state_ptr().cast(),
                CFRunLoopGetCurrent(),
                kCFRunLoopDefaultMode,
                0,
                &mut raw,
            )
        })?;
        if raw.is_null() {
            return Err(CaptureError::Failed);
        }
        queue.raw = raw;
        // Three 20 ms buffers keep the callback responsive without starving the device.
        for _ in 0..3 {
            let mut buffer = ptr::null_mut();
            // SAFETY: the live audio queue owns each allocated buffer.
            check(unsafe { AudioQueueAllocateBuffer(raw, rate * 2 / 50, &mut buffer) })?;
            if buffer.is_null() {
                return Err(CaptureError::Failed);
            }
            // SAFETY: buffer belongs to this queue, and PCM has no packet descriptions.
            check(unsafe { AudioQueueEnqueueBuffer(raw, buffer, 0, ptr::null()) })?;
        }
        Ok(queue)
    }

    fn state_ptr(&self) -> *mut State {
        self.state.expect("owned callback context").as_ptr()
    }

    fn state(&self) -> &State {
        // SAFETY: the allocation is live, and the current run loop cannot call back
        // until control returns to a CoreFoundation/AudioQueue call.
        unsafe { &*self.state_ptr() }
    }

    fn start(&mut self) -> Result<(), CaptureError> {
        // SAFETY: the queue is live with enqueued buffers; null means start immediately.
        check(unsafe { AudioQueueStart(self.raw, ptr::null()) })?;
        self.started = true;
        // SAFETY: no callbacks run concurrently with the owning worker.
        unsafe { (*self.state_ptr()).last_buffer = Instant::now() };
        Ok(())
    }

    fn dispose(&mut self) -> Result<(), CaptureError> {
        let raw = std::mem::replace(&mut self.raw, ptr::null_mut());
        if raw.is_null() {
            return Ok(());
        }
        // SAFETY: the queue is live, and the context remains alive through synchronous
        // stop and disposal. A callback is never the caller of this method.
        // AudioQueueStop can run pending callbacks, which must not enqueue new buffers.
        unsafe { (*self.state_ptr()).closing = true };
        let stop = if self.started {
            unsafe { AudioQueueStop(raw, 1) }
        } else {
            0
        };
        let dispose = unsafe { AudioQueueDispose(raw, 1) };
        check(stop).and(check(dispose))
    }

    fn finish(mut self) -> Result<RecordedAudio, CaptureError> {
        self.dispose()?;
        let state = self.take_state();
        if let Some(error) = state.error {
            return Err(error);
        }
        state.pcm.finish()
    }

    fn take_state(&mut self) -> Box<State> {
        let state = self.state.take().expect("owned callback context");
        // SAFETY: synchronous disposal has completed (or creation failed), and only
        // the owner can reclaim the Box, once, through Option::take.
        unsafe { Box::from_raw(state.as_ptr()) }
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let _ = self.dispose();
        if self.state.is_some() {
            drop(self.take_state());
        }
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

unsafe extern "C" fn capture_buffer(
    state: *mut c_void,
    queue: AudioQueueRef,
    buffer: *mut AudioQueueBuffer,
    _timestamp: *const c_void,
    _packet_count: u32,
    _packet_descriptions: *const c_void,
) {
    let state = state.cast::<State>();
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
                state.pcm.push(bytes);
                state.last_buffer = Instant::now();
            }
            !state.closing && !state.pcm.full() && state.error.is_none()
        };
        if requeue && let Err(error) = check(AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null()))
        {
            (*state).error = Some(error);
        }
    }
}
