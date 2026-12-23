//! The macOS side of [`super::native`], with the same contract as `codenomad_host_process::audio`.
use std::{cell::RefCell, time::Duration};

use super::super::{
    CaptureError,
    core_audio::{Input, Output, ensure_permission},
};

pub(super) enum OutputStreamCmd {
    Chunk(Vec<u8>),
    Flush,
    Idle,
    Close,
}

/// Streams the microphone until `on_chunk` returns `false`. An empty chunk only asks whether to
/// go on.
pub(super) fn stream_pcm16_mono_input(
    rate: u32,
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

/// Plays what `next_cmd` hands over until it closes. `on_played` counts the audio that finished
/// playing, never what a flush dropped.
pub(super) fn stream_pcm16_mono_output(
    rate: u32,
    mut next_cmd: impl FnMut() -> OutputStreamCmd,
    mut on_playing: impl FnMut(bool),
    mut on_played: impl FnMut(usize),
) -> Result<(), CaptureError> {
    let mut output = Output::new(rate)?;
    let mut playing = false;
    let result = (|| loop {
        let closing = loop {
            match next_cmd() {
                OutputStreamCmd::Chunk(pcm) => output.play(&pcm)?,
                OutputStreamCmd::Flush => {
                    on_played(output.wait(Duration::ZERO)?);
                    output.flush()?;
                }
                OutputStreamCmd::Idle => break false,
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
