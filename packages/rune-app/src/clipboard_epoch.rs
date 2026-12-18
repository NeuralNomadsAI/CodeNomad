use std::sync::atomic::{AtomicU64, Ordering};

fn clipboard_epoch<T>(read: impl FnOnce(&AtomicU64) -> T) -> T {
    #[cfg(not(test))]
    {
        static EPOCH: AtomicU64 = AtomicU64::new(0);
        read(&EPOCH)
    }
    #[cfg(test)]
    {
        // Each harness thread drives its own in-memory clipboard.
        std::thread_local! { static EPOCH: AtomicU64 = const { AtomicU64::new(0) }; }
        EPOCH.with(read)
    }
}

pub(crate) fn note_clipboard_write() {
    next();
}

pub(crate) fn next() -> u64 {
    clipboard_epoch(|epoch| epoch.fetch_add(1, Ordering::SeqCst).wrapping_add(1))
}

pub(crate) fn current() -> u64 {
    clipboard_epoch(|epoch| epoch.load(Ordering::SeqCst))
}
