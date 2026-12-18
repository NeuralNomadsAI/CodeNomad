use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

use codenomad_client::{Receiver, Sender, bounded};

use super::{LiveAudioEvent, LiveAudioHandle, LiveOutputCommand};

pub(crate) struct MockLiveAudioState {
    pub event_tx: Sender<LiveAudioEvent>,
    pub played_bytes: Arc<AtomicU64>,
    pub flush_count: Arc<AtomicU32>,
}

static SERIALIZE: Mutex<()> = Mutex::new(());
static NEXT: Mutex<Option<(Receiver<LiveAudioEvent>, Arc<AtomicU64>, Arc<AtomicU32>)>> =
    Mutex::new(None);

pub(crate) struct LiveAudioMockGuard {
    _lock: MutexGuard<'static, ()>,
}

impl Drop for LiveAudioMockGuard {
    fn drop(&mut self) {
        *NEXT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

pub(crate) fn install_mock() -> (LiveAudioMockGuard, MockLiveAudioState) {
    let lock = SERIALIZE.lock().unwrap_or_else(|e| e.into_inner());
    let (event_tx, event_rx) = bounded(64);
    let played_bytes = Arc::new(AtomicU64::new(0));
    let flush_count = Arc::new(AtomicU32::new(0));
    *NEXT.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((event_rx, played_bytes.clone(), flush_count.clone()));
    (
        LiveAudioMockGuard { _lock: lock },
        MockLiveAudioState {
            event_tx,
            played_bytes,
            flush_count,
        },
    )
}

pub(super) fn take_mock() -> Option<LiveAudioHandle> {
    let (events, played_bytes, flushes) = NEXT.lock().unwrap().take()?;
    let (output_tx, output_rx) = bounded::<LiveOutputCommand>(64);
    let muted = Arc::new(AtomicBool::new(false));
    let input_level = Arc::new(AtomicU32::new(0));
    let output_level = Arc::new(AtomicU32::new(0));
    let flush_generation = Arc::new(AtomicU64::new(0));
    let flushes_hook = flushes.clone();
    std::thread::spawn(move || {
        while let Ok(cmd) = output_rx.recv_blocking() {
            match cmd {
                LiveOutputCommand::Chunk { .. } | LiveOutputCommand::Flush => {}
                LiveOutputCommand::Close => break,
            }
        }
    });
    Some(LiveAudioHandle {
        events,
        muted,
        input_level,
        output_level,
        played_bytes,
        flush_generation,
        output_tx,
        flush_hook: Some(Box::new(move || {
            flushes_hook.fetch_add(1, Ordering::AcqRel);
        })),
        close_fn: None,
    })
}
