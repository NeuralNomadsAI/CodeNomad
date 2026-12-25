//! One socket's outbound side: a task owns the sink, fed through a queue bounded in messages and bytes.
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::{SinkExt, stream::SplitSink};
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message as WsMessage,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};
use tokio_util::sync::CancellationToken;

use super::contract::{LIVE_VOICE_PROVIDER_BYTES, LiveVoiceEndReason};

const MAX_QUEUE_BYTES: usize = 2 * LIVE_VOICE_PROVIDER_BYTES;
const WRITER_CHANNEL_CAPACITY: usize = 256;

pub(super) enum WriterCmd {
    Text(String),
    Ping,
    Close(CloseFrame),
}

pub(super) struct WsWriter {
    pub(super) tx: mpsc::Sender<WriterCmd>,
    queued_bytes: Arc<AtomicUsize>,
    pub(super) failed: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl WsWriter {
    pub(super) fn spawn<S>(mut sink: SplitSink<WebSocketStream<S>, WsMessage>) -> Self
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (tx, mut rx) = mpsc::channel::<WriterCmd>(WRITER_CHANNEL_CAPACITY);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let failed = CancellationToken::new();
        let bytes_bg = Arc::clone(&queued_bytes);
        let failed_bg = failed.clone();
        let task = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    WriterCmd::Text(text) => {
                        let len = text.len();
                        let res = sink.send(WsMessage::Text(text.into())).await;
                        bytes_bg.fetch_sub(len, Ordering::AcqRel);
                        if res.is_err() {
                            failed_bg.cancel();
                            break;
                        }
                    }
                    WriterCmd::Ping => {
                        if sink.send(WsMessage::Ping(Default::default())).await.is_err() {
                            failed_bg.cancel();
                            break;
                        }
                    }
                    WriterCmd::Close(frame) => {
                        let _ = tokio::time::timeout(Duration::from_secs(1), sink.send(WsMessage::Close(Some(frame))))
                            .await;
                        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
                        break;
                    }
                }
            }
        });
        Self { tx, queued_bytes, failed, task }
    }

    pub(super) fn try_send_text(&self, text: String) -> Result<(), LiveVoiceEndReason> {
        let len = text.len();
        let prev = self.queued_bytes.fetch_add(len, Ordering::AcqRel);
        if prev.saturating_add(len) > MAX_QUEUE_BYTES {
            self.queued_bytes.fetch_sub(len, Ordering::AcqRel);
            return Err(LiveVoiceEndReason::Limit);
        }
        match self.tx.try_send(WriterCmd::Text(text)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.queued_bytes.fetch_sub(len, Ordering::AcqRel);
                Err(LiveVoiceEndReason::Limit)
            }
            Err(TrySendError::Closed(_)) => {
                self.queued_bytes.fetch_sub(len, Ordering::AcqRel);
                Err(LiveVoiceEndReason::Connection)
            }
        }
    }

    pub(super) fn abort(self) {
        self.task.abort();
    }

    pub(super) async fn close_or_abort(mut self, reason: LiveVoiceEndReason, hard: bool) {
        if hard || self.failed.is_cancelled() || self.queued_bytes.load(Ordering::Acquire) > MAX_QUEUE_BYTES {
            self.task.abort();
            return;
        }
        let frame = CloseFrame { code: CloseCode::from(reason.close_code()), reason: reason.as_str().into() };
        if self.tx.try_send(WriterCmd::Close(frame)).is_err() {
            self.task.abort();
            return;
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), &mut self.task).await;
        self.task.abort();
    }
}
