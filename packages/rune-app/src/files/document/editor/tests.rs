use crate::files::{Ui, test_http as http};
use http::{Http, Request};
use std::time::{Duration, Instant};

mod fencing_and_lifecycle;
mod project_and_peers;
mod save_and_conflicts;

async fn poll(ui: &mut Ui, done: impl Fn(&Ui) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !done(ui) {
        assert!(Instant::now() < deadline, "document completion deadline");
        ui.poll(20.0);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}
async fn request(ui: &mut Ui, http: &Http, method: &str, path: &str) -> Request {
    driven(ui, http.request(method, path)).await
}
/// Awaits the fixture while the window goes on.
async fn driven<T>(ui: &mut Ui, task: impl std::future::Future<Output = T>) -> T {
    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };
    let mut task = std::pin::pin!(task);
    let mut tick = tokio::time::interval(Duration::from_millis(2));
    poll_fn(|cx| {
        ui.poll(20.0);
        if let Poll::Ready(result) = task.as_mut().poll(cx) {
            return Poll::Ready(result);
        }
        if tick.poll_tick(cx).is_ready() {
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    })
    .await
}
async fn open(ui: &mut Ui, http: &Http, path: &str, encoded: &str, text: &str) {
    ui.open(path.into());
    request(ui, http, "GET", path)
        .await
        .preview(path, encoded, Some("v1"))
        .await;
    poll(ui, |ui| {
        !ui.reader.busy() && ui.document.edit().text == text
    })
    .await;
}
fn edit(ui: &mut Ui, text: &str) {
    let scope = ui.document.scope();
    ui.document.input(scope).replace_text(text);
    ui.document.changed(scope);
}
fn save(ui: &mut Ui) {
    ui.save_document(ui.document.scope());
}
