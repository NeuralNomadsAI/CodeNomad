use std::{cell::Cell, rc::Rc};

use codenomad_client::{
    Wake, bounded,
    speech::{SpeechApiError, SpeechStream},
};
use wasm_bindgen::{JsCast, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{EventTarget, HtmlAudioElement, MediaSource, SourceBuffer, Url};

use super::{PlaybackHandle, PlaybackOutcome};
use crate::platform::reads::cancellable;

struct Listener(EventTarget, &'static str, Closure<dyn FnMut()>);

fn listen(
    target: &EventTarget,
    event: &'static str,
    callback: impl FnMut() + 'static,
) -> Result<Listener, ()> {
    let callback = Closure::<dyn FnMut()>::new(callback);
    target
        .add_event_listener_with_callback(event, callback.as_ref().unchecked_ref())
        .map_err(|_| ())?;
    Ok(Listener(target.clone(), event, callback))
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self
            .0
            .remove_event_listener_with_callback(self.1, self.2.as_ref().unchecked_ref());
    }
}

pub(crate) struct Source {
    player: Player,
    media: MediaSource,
    buffer: SourceBuffer,
}

impl Source {
    // Leave the response unread until the browser accepts its actual MIME type.
    pub(super) async fn open(mime: &str) -> Option<Self> {
        let media = MediaSource::new().ok()?;
        if !MediaSource::is_type_supported(mime) {
            return None;
        }
        let (tx, rx) = bounded(1);
        let opened = tx.clone();
        let _open = listen(&media, "sourceopen", move || {
            let _ = opened.try_send(());
        })
        .ok()?;
        let failed = move || {
            tx.close();
        };
        let _close = listen(&media, "sourceclose", failed.clone()).ok()?;
        let player = Player::new(Url::create_object_url_with_source(&media).ok()?).ok()?;
        let _error = listen(&player.audio, "error", failed).ok()?;
        player.audio.set_preload("auto");
        player.audio.load();
        rx.recv().await.ok()?;
        let buffer = media.add_source_buffer(mime).ok()?;
        Some(Self {
            player,
            media,
            buffer,
        })
    }

    pub(super) fn play(self, stream: SpeechStream, wake: Wake) -> Result<PlaybackHandle, ()> {
        let Self {
            player,
            media,
            buffer,
        } = self;
        let (updated, updates) = bounded(1);
        let pump = async move {
            let failed = updated.clone();
            let fail = move || {
                failed.close();
            };
            let _error =
                listen(&buffer, "error", fail.clone()).map_err(|_| SpeechApiError::Failed)?;
            let _abort =
                listen(&buffer, "abort", fail.clone()).map_err(|_| SpeechApiError::Failed)?;
            let _close = listen(&media, "sourceclose", fail).map_err(|_| SpeechApiError::Failed)?;
            let _update = listen(&buffer, "updateend", move || {
                let _ = updated.try_send(());
            })
            .map_err(|_| SpeechApiError::Failed)?;
            stream
                .read_chunks(|chunk| {
                    let appended =
                        buffer.append_buffer_with_js_u8_array(&js_sys::Uint8Array::from(chunk));
                    let updates = &updates;
                    async move {
                        appended.map_err(|_| SpeechApiError::Failed)?;
                        updates.recv().await.map_err(|_| SpeechApiError::Failed)
                    }
                })
                .await?;
            media.end_of_stream().map_err(|_| SpeechApiError::Failed)
        };
        player.start(wake, pump)
    }
}

pub(super) struct Player {
    audio: HtmlAudioElement,
    url: String,
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.audio.pause();
        let _ = self.audio.remove_attribute("src");
        self.audio.load();
        let _ = Url::revoke_object_url(&self.url);
    }
}

impl Player {
    pub(super) fn new(url: String) -> Result<Self, ()> {
        let audio = HtmlAudioElement::new_with_src(&url).map_err(|_| {
            let _ = Url::revoke_object_url(&url);
        })?;
        Ok(Self { audio, url })
    }

    pub(super) fn play(self, wake: Wake) -> Result<PlaybackHandle, ()> {
        self.start(wake, async { Ok(()) })
    }

    fn start(
        self,
        wake: Wake,
        pump: impl Future<Output = Result<(), SpeechApiError>> + 'static,
    ) -> Result<PlaybackHandle, ()> {
        let audio = self.audio.clone();
        let player = Rc::new(Cell::new(Some(self)));
        let (tx, done) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        let stop = move || {
            cancel.close();
            player.take().is_some()
        };
        let finish = {
            let stop = stop.clone();
            move |outcome| {
                if stop() {
                    let _ = tx.try_send(outcome);
                    wake();
                }
            }
        };
        let failed = {
            let finish = finish.clone();
            move || finish(PlaybackOutcome::Failed)
        };
        let ended = listen(&audio, "ended", move || finish(PlaybackOutcome::Finished))?;
        let error = listen(&audio, "error", failed.clone())?;
        // play() can only resolve once the pump has appended enough decodable frames.
        let playing = JsFuture::from(audio.play().map_err(|_| ())?);
        let rejected = failed.clone();
        spawn_local(async move {
            if playing.await.is_err() {
                rejected();
            }
        });
        spawn_local(async move {
            if let Some(Err(_)) = cancellable(&cancelled, pump).await {
                failed();
            }
        });
        Ok(PlaybackHandle {
            done,
            stop_fn: Some(Box::new(move || {
                drop((ended, error));
                stop();
            })),
        })
    }
}
