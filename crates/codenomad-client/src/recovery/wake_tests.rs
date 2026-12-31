use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    task::{Wake, Waker},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

mod background_sync;
mod demand_wake;
mod live_sse_reconciliation;
mod stream_cancellation;

struct CounterWake(AtomicUsize);

impl Wake for CounterWake {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}

fn counter_waker() -> (Arc<CounterWake>, Waker) {
    let counter = Arc::new(CounterWake(AtomicUsize::new(0)));
    let waker = Waker::from(counter.clone());
    (counter, waker)
}

fn run(task: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(task);
}

async fn read_request_line(stream: &mut BufReader<tokio::net::TcpStream>) -> String {
    let mut first = String::new();
    assert!(stream.read_line(&mut first).await.unwrap() > 0);
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_len = value.trim().parse().unwrap_or(0);
        }
    }
    if content_len > 0 {
        let mut body = vec![0u8; content_len];
        stream.read_exact(&mut body).await.unwrap();
    }
    first
}
