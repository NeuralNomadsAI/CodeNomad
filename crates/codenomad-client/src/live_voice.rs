//! Native + Web WebSocket client for `/api/speech/conversation/live`.
//! Speaks the exact JSON wire contract defined in `packages/server-rs/src/speech/live/contract.rs`.

#[cfg(not(target_arch = "wasm32"))]
mod native;
mod protocol;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod web;

pub use protocol::{
    LIVE_VOICE_ABSOLUTE_MS, LIVE_VOICE_ESTABLISH_MS, LIVE_VOICE_IDLE_MS, LIVE_VOICE_MAX_CALLS,
    LIVE_VOICE_OUTPUT_RATE, LIVE_VOICE_PATH, LIVE_VOICE_PROVIDER_BYTES, LiveVoiceClientMessage,
    LiveVoiceCloseReason, LiveVoiceContext, LiveVoiceEngine, LiveVoiceEvent,
    LiveVoiceServerMessage, LiveVoiceTool, LiveVoiceTranscriptRole, parse_server_message,
};

use crate::{Receiver, Sender, Wake, backend::Backend, bounded};

pub struct LiveVoiceSocket {
    pub events: Receiver<LiveVoiceEvent>,
    outbound: Sender<OutboundCommand>,
    test_outbound: Option<Sender<String>>,
    close_fn: Option<Box<dyn FnOnce() + Send>>,
}

enum OutboundCommand {
    Text(String),
    Close,
}

impl LiveVoiceSocket {
    fn new(
        events: Receiver<LiveVoiceEvent>,
        outbound: Sender<OutboundCommand>,
        close_fn: Option<Box<dyn FnOnce() + Send>>,
    ) -> Self {
        Self {
            events,
            outbound,
            test_outbound: None,
            close_fn,
        }
    }

    pub fn send(&self, message: &LiveVoiceClientMessage) -> bool {
        let text = message.to_json_string();
        if let Some(out) = &self.test_outbound {
            return out.try_send(text).is_ok();
        }
        self.outbound.try_send(OutboundCommand::Text(text)).is_ok()
    }

    pub fn close(&mut self) {
        let _ = self.outbound.try_send(OutboundCommand::Close);
        self.outbound.close();
        if let Some(out) = &self.test_outbound {
            out.close();
        }
        if let Some(close) = self.close_fn.take() {
            close();
        }
    }

    #[doc(hidden)]
    pub fn from_test_channels(
        events: Receiver<LiveVoiceEvent>,
        outbound_tx: Sender<String>,
    ) -> Self {
        let (cmd_tx, _cmd_rx) = bounded::<OutboundCommand>(1);
        let close_out = outbound_tx.clone();
        Self {
            events,
            outbound: cmd_tx,
            test_outbound: Some(outbound_tx),
            close_fn: Some(Box::new(move || {
                close_out.close();
            })),
        }
    }
}

impl Drop for LiveVoiceSocket {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn connect_native(
    backend: &Backend,
    engine: LiveVoiceEngine,
    wake: Wake,
) -> (
    LiveVoiceSocket,
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>,
) {
    native::connect_task(backend, engine, wake)
}

#[cfg(any(target_arch = "wasm32", test))]
pub fn connect(backend: &Backend, engine: LiveVoiceEngine, wake: Wake) -> LiveVoiceSocket {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (sock, task) = native::connect_task(backend, engine, wake);
        tokio::spawn(task);
        sock
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::connect(backend, engine, wake)
    }
}
