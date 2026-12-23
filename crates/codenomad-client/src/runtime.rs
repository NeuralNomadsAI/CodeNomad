//! Executor and monotonic timer adapters; shared client tasks always yield.
use std::{future::Future, time::Duration};
pub use web_time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(not(target_arch = "wasm32"))]
pub fn spawn(task: impl Future<Output = ()> + Send + 'static) {
    tokio::spawn(task);
}
#[cfg(target_arch = "wasm32")]
pub fn spawn(task: impl Future<Output = ()> + 'static) {
    wasm_bindgen_futures::spawn_local(task);
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}
#[cfg(target_arch = "wasm32")]
pub async fn sleep(duration: Duration) {
    use wasm_bindgen::{JsCast, closure::Closure};
    struct Timer {
        window: web_sys::Window,
        id: i32,
        resolve: js_sys::Function,
        _callback: Closure<dyn FnMut()>,
    }
    impl Drop for Timer {
        fn drop(&mut self) {
            self.window.clear_timeout_with_handle(self.id);
            // Settle the JS promise on cancellation so JsFuture releases its closures immediately.
            let _ = self.resolve.call0(&wasm_bindgen::JsValue::NULL);
        }
    }
    let window = web_sys::window().expect("browser window");
    let mut pending = None;
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        let settle = resolve.clone();
        let done: Closure<dyn FnMut()> = Closure::new(move || {
            let _ = resolve.call0(&wasm_bindgen::JsValue::NULL);
        });
        let id = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                done.as_ref().unchecked_ref(),
                duration.as_millis().min(i32::MAX as u128) as i32,
            )
            .expect("browser timer");
        pending = Some(Timer {
            window: window.clone(),
            id,
            resolve: settle,
            _callback: done,
        });
    });
    let _timer = pending;
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

pub async fn zip<A, B>(a: impl Future<Output = A>, b: impl Future<Output = B>) -> (A, B) {
    futures_lite::future::zip(a, b).await
}

pub async fn recv_timeout<T>(
    receiver: &async_channel::Receiver<T>,
    duration: Duration,
) -> Option<T> {
    futures_lite::future::race(async { receiver.recv().await.ok() }, async {
        sleep(duration).await;
        None
    })
    .await
}

pub async fn timeout<T>(duration: Duration, task: impl Future<Output = T>) -> Option<T> {
    futures_lite::future::race(async { Some(task.await) }, async {
        sleep(duration).await;
        None
    })
    .await
}

pub async fn until_closed<T, U>(
    sender: &async_channel::Sender<T>,
    task: impl Future<Output = U>,
) -> Option<U> {
    futures_lite::future::race(async { Some(task.await) }, async {
        sender.closed().await;
        None
    })
    .await
}

/// Polls a bounded batch of futures concurrently on both native and wasm targets,
/// returning their outputs in input order.
pub(crate) async fn join_all<T, F: Future<Output = T>>(futures: Vec<F>) -> Vec<T> {
    let mut slots: Vec<(Option<std::pin::Pin<Box<F>>>, Option<T>)> = futures
        .into_iter()
        .map(|f| (Some(Box::pin(f)), None))
        .collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (fut, out) in &mut slots {
            if let Some(pinned) = fut.as_mut() {
                match pinned.as_mut().poll(cx) {
                    std::task::Poll::Ready(value) => {
                        *out = Some(value);
                        *fut = None;
                    }
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(
                slots
                    .iter_mut()
                    .map(|(_, out)| out.take().expect("completed future output"))
                    .collect(),
            )
        }
    })
    .await
}
