use super::{Request, request};
use serde_json::json;
use tokio::{io::AsyncWriteExt, net::TcpListener};

mod depth_writes;
mod reopen_and_library;
mod stream_events;

async fn accept_sse_stream(listener: &TcpListener) -> Request {
    loop {
        let req = request(listener).await;
        if req.first == "GET /api/meta HTTP/1.1" {
            req.reply(200, json!({"capabilities":[]})).await;
            continue;
        }
        assert!(
            req.first.starts_with("GET /api/events?"),
            "unexpected pre-SSE request: {}",
            req.first
        );
        let mut req = req;
        req.socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n",
            )
            .await
            .unwrap();
        return req;
    }
}
