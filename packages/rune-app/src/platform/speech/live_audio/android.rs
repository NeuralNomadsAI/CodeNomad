//! The Android side of [`super::native`], with the same contract as `codenomad_host_process::audio`.
use super::{
    super::{CaptureError, android},
    OutputStreamCmd,
};

/// Stands in for the desktop's canceller: the phone has already removed the echo.
#[derive(Clone)]
pub(super) struct Echo;

impl Echo {
    pub(super) fn new(_: u32, _: u32) -> Self {
        Self
    }

    pub(super) fn play(&self, _: &[u8]) {}

    pub(super) fn flush(&self) {}

    pub(super) fn hear(&self, pcm: &[u8], _: bool) -> Vec<u8> {
        pcm.to_vec()
    }
}

pub(super) fn stream_pcm16_mono_input(
    rate: u32,
    on_chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), CaptureError> {
    android::stream_input(rate, true, on_chunk)
}

pub(super) fn stream_pcm16_mono_output(
    rate: u32,
    next_cmd: impl FnMut() -> OutputStreamCmd,
    on_playing: impl FnMut(bool),
    on_played: impl FnMut(usize),
) -> Result<(), CaptureError> {
    android::stream_output(rate, true, next_cmd, on_playing, on_played)
}
