//! Native + Web WebSocket client for `/api/speech/conversation/live`.
//! Speaks the exact JSON wire contract defined in `packages/server-rs/src/speech/live/contract.rs`.

pub mod dictation;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod protocol;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[doc(hidden)]
pub use native::accept_key;

pub use protocol::{
    LIVE_VOICE_ESTABLISH_MS, LIVE_VOICE_IDLE_MS, LIVE_VOICE_MAX_CALLS, LIVE_VOICE_MEMORY_BYTES,
    LIVE_VOICE_OUTPUT_RATE, LIVE_VOICE_PATH, LIVE_VOICE_PROVIDER_BYTES, LIVE_VOICE_WORK_IDLE_MS,
    LiveVoiceClientMessage, LiveVoiceCloseReason, LiveVoiceContext, LiveVoiceEngine,
    LiveVoiceEvent, LiveVoiceServerMessage, LiveVoiceTool, LiveVoiceTranscriptRole,
    parse_server_message,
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

/// What one socket of the live voice path asks for and how it reads the answers.
struct Wire<E> {
    query: String,
    /// Reported once the server accepted the upgrade.
    connected: Option<E>,
    parse: Box<dyn Fn(&str) -> Option<E> + Send>,
    closed: fn(LiveVoiceCloseReason) -> E,
    /// Holds a browser's messages until its socket opens, instead of dropping them. Those still
    /// queued when a dictation is cancelled are never sent.
    queue_until_open: bool,
}

fn call_wire(engine: LiveVoiceEngine) -> Wire<LiveVoiceEvent> {
    Wire {
        query: format!("engine={}", engine.as_str()),
        connected: Some(LiveVoiceEvent::Connected),
        parse: Box::new(move |text| {
            parse_server_message(engine, text).map(LiveVoiceEvent::Message)
        }),
        closed: LiveVoiceEvent::Closed,
        queue_until_open: false,
    }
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
    let (events, outbound, close, task) = native::connect_task(backend, call_wire(engine), wake);
    (LiveVoiceSocket::new(events, outbound, Some(close)), task)
}

#[cfg(any(target_arch = "wasm32", test))]
pub fn connect(backend: &Backend, engine: LiveVoiceEngine, wake: Wake) -> LiveVoiceSocket {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (sock, task) = connect_native(backend, engine, wake);
        tokio::spawn(task);
        sock
    }
    #[cfg(target_arch = "wasm32")]
    {
        let (events, outbound) = web::connect(backend, call_wire(engine), wake);
        LiveVoiceSocket::new(events, outbound, None)
    }
}
