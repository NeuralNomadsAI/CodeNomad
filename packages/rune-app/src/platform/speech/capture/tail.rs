//! The end of a recording, readable while it is still being made.
use std::sync::{Arc, Mutex, MutexGuard};

/// Ten seconds at 16 kHz: more words than their one preview line holds, at a bounded cost.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const KEPT: usize = 10 * super::HEX_PCM_RATE as usize * 2;

#[derive(Default)]
struct Latest {
    pcm: Vec<u8>,
    /// Bytes recorded so far, kept or not.
    total: usize,
}

/// Shared between a capture, which fills it, and whoever previews the recording.
#[derive(Clone, Default)]
pub struct Tail(Arc<Mutex<Latest>>);

// The browser records no PCM and previews nothing.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl Tail {
    fn latest(&self) -> MutexGuard<'_, Latest> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn push(&self, pcm: &[u8]) {
        let mut latest = self.latest();
        latest.total += pcm.len();
        latest.pcm.extend_from_slice(pcm);
        // Whole samples leave, so what stays starts on one.
        let excess = latest.pcm.len().saturating_sub(KEPT);
        latest.pcm.drain(..excess + excess % 2);
    }

    /// The bytes recorded so far and the latest of them, once `fresh` bytes follow `seen`.
    pub(crate) fn newer(&self, seen: usize, fresh: usize) -> Option<(usize, Vec<u8>)> {
        let latest = self.latest();
        (latest.total >= seen + fresh).then(|| (latest.total, latest.pcm.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_recording_keeps_whole_samples_from_its_end() {
        let tail = Tail::default();
        tail.push(&vec![1; KEPT]);
        // An odd read splits a sample across two pushes.
        tail.push(&[2, 2, 3]);
        let (total, pcm) = tail.newer(0, 1).unwrap();
        assert_eq!(total, KEPT + 3);
        assert_eq!((total - pcm.len()) % 2, 0);
        assert_eq!(pcm[pcm.len() - 3..], [2, 2, 3]);
        assert!(tail.newer(total, 1).is_none());
    }
}
