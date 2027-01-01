use codenomad_client::{Wake, files::MediaFile};
use rune_media_av::{Player, PlayerState};

// Keep only the viewing position across a lost connection, never its media URL or bytes.
pub(super) struct Position {
    version: String,
    seconds: f64,
    muted: bool,
}

pub(super) struct Video {
    pub player: Player,
    pub retained: usize,
    pub version: String,
    observed: Option<(PlayerState, u64)>,
    #[cfg(not(target_arch = "wasm32"))]
    cancel: codenomad_client::Sender<()>,
}

impl Video {
    pub fn new(file: MediaFile, path: &str, wake: &Wake, position: Option<Position>) -> Self {
        let version = file.version.clone();
        let retained = file.first.len();
        #[cfg(not(target_arch = "wasm32"))]
        let (player, cancel) = native::player(file, path);
        #[cfg(target_arch = "wasm32")]
        let player = {
            let _ = path;
            Player::url(file.playback_url())
        };
        // Opening or reconnecting loads a frame. Play is an explicit user gesture.
        let resume = position.filter(|p| p.version == version);
        player.set_waker(wake.clone());
        player.set_muted(resume.as_ref().is_some_and(|p| p.muted));
        if let Some(p) = resume {
            player.seek(p.seconds);
        } else {
            player.preload();
        }
        Self {
            player,
            retained,
            version,
            observed: None,
            #[cfg(not(target_arch = "wasm32"))]
            cancel,
        }
    }

    pub fn position(&self) -> Position {
        Position {
            version: self.version.clone(),
            seconds: self.player.time(),
            muted: self.player.muted(),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.player.state(), PlayerState::Failed(_))
    }

    pub fn poll(&mut self) -> bool {
        let current = (self.player.state(), (self.player.time() * 10.0) as u64);
        if self.observed.as_ref() == Some(&current) {
            return false;
        }
        self.observed = Some(current);
        true
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.cancel.close();
        self.player.pause();
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::platform;
    use codenomad_client::{Receiver, Sender, bounded, files::video_mime};
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    // The decoder reads synchronously on its worker. Keep one block for adjacent reads;
    // the authenticated client handles pairing, TLS and saved-server routing.
    struct Stream {
        file: MediaFile,
        block: Mutex<(u64, Vec<u8>)>,
        mime: &'static str,
        ext: String,
        cancelled: Receiver<()>,
    }

    pub(super) fn player(mut file: MediaFile, path: &str) -> (Player, Sender<()>) {
        let (cancel, cancelled) = bounded(1);
        let stream = Stream {
            block: Mutex::new((0, std::mem::take(&mut file.first))),
            file,
            mime: video_mime(path).unwrap_or("application/octet-stream"),
            ext: path
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase(),
            cancelled,
        };
        (
            Player::stream(rune_media_av::MediaStream::new(Arc::new(stream))),
            cancel,
        )
    }

    impl rune_media_av::ByteStream for Stream {
        fn len(&self) -> u64 {
            self.file.length
        }
        fn mime(&self) -> &str {
            self.mime
        }
        fn ext(&self) -> &str {
            &self.ext
        }

        fn read_at(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
            if dst.is_empty() || offset >= self.file.length {
                return Ok(0);
            }
            let mut cached = self
                .block
                .lock()
                .map_err(|_| io::Error::other("video cache"))?;
            if offset < cached.0 || offset - cached.0 >= cached.1.len() as u64 {
                let bytes = platform::block_on(platform::reads::cancellable(
                    &self.cancelled,
                    self.file.block_at(offset),
                ))
                .ok_or(io::ErrorKind::BrokenPipe)?
                .map_err(io::Error::other)?;
                // A probe that consumes the entire tail has no read-ahead to keep.
                // Preserve the block the decoder will return to after probing.
                if self.file.length - offset <= dst.len() as u64 {
                    dst[..bytes.len()].copy_from_slice(&bytes);
                    return Ok(bytes.len());
                }
                *cached = (offset, bytes);
            }
            let bytes = &cached.1[(offset - cached.0) as usize..];
            let n = dst.len().min(bytes.len());
            dst[..n].copy_from_slice(&bytes[..n]);
            Ok(n)
        }
    }
}
