//! Agent messages a Direct call announces by itself, in a silence.
use std::{future::pending, time::Duration};

use serde_json::Value;
use tokio::{
    sync::broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
    time::{Instant, sleep_until},
};

use super::contract::{LIVE_VOICE_OUTPUT_RATE, pcm_bytes};
use crate::{
    Shared,
    direct::voice::{self, DirectTool},
};

/// Silence kept before the assistant speaks on its own.
pub(super) const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3_000 });
/// The same while the user still expects an answer, which some models never give.
pub(super) const REPLY_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 10_000 });

pub(super) struct News {
    arrivals: Option<broadcast::Receiver<String>>,
    /// Threads to announce, oldest first.
    waiting: Vec<String>,
    /// When the last voice ends, in the future while the assistant's audio still plays.
    last_voice: Instant,
}

impl News {
    pub(super) fn none() -> Self {
        Self { arrivals: None, waiting: Vec::new(), last_voice: Instant::now() }
    }

    /// Starts with what already waits for the user, unless a resumed call has told them, then
    /// follows each new message.
    pub(super) fn follow(app: &Shared, resumed: bool) -> Self {
        let arrivals = app.direct.arrivals();
        let waiting = if resumed { Vec::new() } else { voice::waiting_threads(app) };
        Self { arrivals: Some(arrivals), waiting, last_voice: Instant::now() }
    }

    /// The user was just heard.
    pub(super) fn heard(&mut self) {
        self.last_voice = self.last_voice.max(Instant::now());
    }

    /// The application just received this event. Providers send audio faster than it plays.
    pub(super) fn sent(&mut self, event: &Value) {
        self.heard();
        if event["type"] == "interrupted" {
            self.last_voice = Instant::now();
        } else if event["type"] == "audio" {
            let samples = (pcm_bytes(event.get("pcm")) / 2) as f64;
            self.last_voice += Duration::from_secs_f64(samples / f64::from(LIVE_VOICE_OUTPUT_RATE));
        }
    }

    /// Resolves once there is something to say and the silence lasted `pause`; `None` while
    /// someone speaks. Cancelling it loses nothing.
    pub(super) async fn due(&mut self, pause: Option<Duration>) {
        loop {
            let silence = self.last_voice + pause.unwrap_or_default();
            let arrival = async {
                match self.arrivals.as_mut() {
                    Some(arrivals) => arrivals.recv().await,
                    None => pending().await,
                }
            };
            tokio::select! {
                arrived = arrival => match arrived {
                    Ok(thread) => {
                        self.waiting.retain(|known| *known != thread);
                        self.waiting.push(thread);
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => self.arrivals = None,
                },
                () = sleep_until(silence), if pause.is_some() && !self.waiting.is_empty() => return,
            }
        }
    }

    /// The model reads this with a tool, so announcing it again would only make it repeat itself.
    pub(super) fn told(&mut self, tool: &DirectTool) {
        while let Some(arrivals) = &mut self.arrivals {
            match arrivals.try_recv() {
                Ok(thread) => {
                    self.waiting.retain(|known| *known != thread);
                    self.waiting.push(thread);
                }
                Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        match tool {
            DirectTool::List => self.waiting.clear(),
            DirectTool::Read { thread_id } => self.waiting.retain(|known| known != thread_id),
            _ => {}
        }
    }

    /// What to say now, without the threads the user has dealt with in the meantime.
    pub(super) fn take(&mut self, app: &Shared) -> Option<String> {
        voice::news(app, &std::mem::take(&mut self.waiting))
    }
}
