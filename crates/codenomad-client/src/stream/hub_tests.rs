use super::*;
use std::time::Duration;

#[path = "hub_tests/close_and_admission.rs"]
mod close_and_admission;
#[path = "hub_tests/filtering.rs"]
mod filtering;
#[path = "hub_tests/multiplexing.rs"]
mod multiplexing;
#[path = "hub_tests/overflow.rs"]
mod overflow;
#[path = "hub_tests/replays_and_fences.rs"]
mod replays_and_fences;
#[path = "hub_tests/workspace_stop.rs"]
mod workspace_stop;

const TEST_TIMEOUT: Duration = Duration::from_secs(30);

fn block_bounded<F: std::future::Future<Output = ()>>(name: &str, future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async move {
            tokio::time::timeout(TEST_TIMEOUT, future)
                .await
                .unwrap_or_else(|_| panic!("{name} timed out after {TEST_TIMEOUT:?}"));
        });
}

fn open_test_stream(backend: &Backend) -> (Arc<SharedStream>, Arc<Subscriber>) {
    open_test_stream_with_done(backend, bounded(1).1)
}

fn open_test_stream_with_done(
    backend: &Backend,
    done: Receiver<()>,
) -> (Arc<SharedStream>, Arc<Subscriber>) {
    let anchor = Subscriber::new(u64::MAX, None, None);
    let shared = Arc::new(SharedStream {
        base: backend.base.clone(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![anchor.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: None,
        }),
        done,
    });
    backend.client.sse_hub().streams.lock().unwrap().insert(
        backend.base.clone(),
        StreamEntry {
            stream: shared.clone(),
            active: true,
        },
    );
    assert!(shared.mark_open());
    assert!(matches!(anchor.pop(), Some(HubItem::Opened)));
    (shared, anchor)
}
