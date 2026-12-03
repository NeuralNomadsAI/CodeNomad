use super::draft::{Attachment, MAX_FILE, MAX_FILES, MAX_PARTS, MAX_TOTAL};
use crate::{Phase, State, platform, strings::t};
use codenomad_client::{Receiver, bounded};
use std::{collections::VecDeque, sync::Arc};

#[derive(Clone, Copy, Debug)]
pub enum Error {
    TooLarge,
    Limit,
    Unreadable,
}

pub struct Offer {
    pub name: String,
    pub mime: String,
    pub source: platform::device_picker::Source,
}

type Read = Receiver<(Offer, Result<Arc<[u8]>, Error>)>;

#[derive(Default)]
pub struct Device {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) clipboard: Option<super::clipboard::Read>,
    queued: VecDeque<Offer>,
    read: Option<Read>,
    pub(crate) choosing: bool,
    pub(crate) generation: u64,
    #[cfg(target_arch = "wasm32")]
    pub(crate) browser: Option<platform::device_picker::Choice>,
    pub notice: Option<String>,
    /// Counts raised notices, so a paste can tell whether it raised one.
    raised: u64,
    /// The draft text a paste lands beside the notice its image raised: composer edits that
    /// leave exactly this text keep the notice, any other edit clears it.
    pub(crate) keep_notice: Option<String>,
}

impl Device {
    pub fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.clipboard.is_some() {
            return true;
        }
        self.file_work()
    }

    fn file_work(&self) -> bool {
        self.choosing || self.read.is_some() || !self.queued.is_empty()
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
        self.keep_notice = None;
    }

    pub fn set_notice(&mut self, notice: String) {
        self.notice = Some(notice);
        self.keep_notice = None;
        self.raised = self.raised.wrapping_add(1);
    }

    pub fn cancel(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            raised: self.raised,
            ..Self::default()
        };
    }
}

/// Attaches `content`'s files or image; returns whether that consumed the paste and the notice
/// this paste raised, if any.
pub fn paste(s: &mut State, content: &rune::clipboard::ClipboardContent) -> (bool, Option<String>) {
    let raised = s.composer.device.raised;
    let consumed = platform::device_picker::paste(s, content);
    let device = &s.composer.device;
    let notice = (device.raised != raised)
        .then(|| device.notice.clone())
        .flatten();
    (consumed, notice)
}

/// Keeps `notice`, raised by a pasted image, while the draft holds the text its paste landed.
pub fn hold_notice(s: &mut State, notice: Option<String>) {
    if notice.is_some() {
        s.composer.device.notice = notice;
        s.composer.device.keep_notice = Some(s.draft.text.clone());
    }
}

pub fn available(s: &State) -> bool {
    // Limit: Rune's iOS host has no document picker yet; clipboard paste still attaches.
    if cfg!(target_os = "ios") || s.composer.recall.is_some() || s.composer_editing_locked() {
        return false;
    }
    if s.no_session_composer_active() {
        return s
            .screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.pending);
    }
    !s.screen.is_launcher()
        && s.composer.picker.attachments_supported()
        && matches!(
            s.phase,
            Phase::Ready | Phase::Streaming | Phase::StreamDisconnected { .. }
        )
}

pub fn enqueue(s: &mut State, offers: impl IntoIterator<Item = Offer>) {
    if !available(s) {
        return;
    }
    let queue = &mut s.composer.device;
    if !queue.busy() {
        queue.clear_notice();
    }
    for offer in offers {
        if queue.queued.len() >= MAX_FILES {
            queue.set_notice(notice(&offer.name, Error::Limit));
            break;
        }
        queue.queued.push_back(offer);
    }
}

pub fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    if !available(s) {
        if s.composer.device.file_work() {
            s.composer.device.cancel();
            return true;
        }
        return false;
    }
    let mut changed = false;
    #[cfg(target_arch = "wasm32")]
    if let Some(offers) = s
        .composer
        .device
        .browser
        .as_ref()
        .and_then(|choice| choice.result.try_recv().ok())
    {
        s.composer.device.browser = None;
        s.composer.device.choosing = false;
        enqueue(s, offers);
        changed = true;
    }
    if let Some(read) = &s.composer.device.read {
        match read.try_recv() {
            Ok((offer, result)) => {
                s.composer.device.read = None;
                let error = match result {
                    Ok(bytes) => {
                        // Like Solid, a clipboard image is referenced by an `[Image #N]` marker.
                        let marker =
                            matches!(offer.source, platform::device_picker::Source::Png(_))
                                .then(|| image_marker(&s.draft.text));
                        let draft = &mut s.composer.draft;
                        if !draft.attach_for(
                            &s.draft,
                            Attachment::Device {
                                name: offer.name.clone(),
                                mime: offer.mime,
                                bytes,
                                token: marker.clone(),
                            },
                        ) {
                            Some(Error::Limit)
                        } else if (!super::long_paste::active_tokens(&s.draft).any(|(_, id)| {
                            s.composer.draft.attachments.iter().any(|part| {
                                matches!(
                                    part, Attachment::Pasted { id: candidate, .. } if *candidate == id
                                )
                            })
                        }) || super::long_paste::prompt_body_admissible(s))
                            && crate::workspace::attachment_draft_admissible(s)
                        {
                            // The read completes a frame or two after the paste: the marker
                            // lands at the caret then, replacing a selection as the paste would.
                            if let Some(marker) = marker {
                                s.draft.insert(&marker);
                            }
                            crate::workspace::draft_changed(s, tx);
                            None
                        } else {
                            s.composer.draft.attachments.pop();
                            Some(Error::Limit)
                        }
                    }
                    Err(error) => Some(error),
                };
                if let Some(error) = error {
                    s.composer.device.set_notice(notice(&offer.name, error));
                }
                changed = true;
            }
            Err(codenomad_client::TryRecvError::Empty) => return changed,
            Err(codenomad_client::TryRecvError::Closed) => {
                s.composer.device.read = None;
                changed = true;
            }
        }
    }
    if let Some(offer) = s.composer.device.queued.pop_front() {
        let (count, total) = s.composer.draft.inline_usage();
        if count >= MAX_FILES
            || s.composer.draft.active_count(&s.draft) >= MAX_PARTS
            || total >= MAX_TOTAL
        {
            s.composer
                .device
                .set_notice(notice(&offer.name, Error::Limit));
            s.composer.device.queued.clear();
            return true;
        }
        let limit = (MAX_TOTAL - total).min(MAX_FILE);
        let (out, input) = bounded(1);
        s.composer.device.read = Some(input);
        let wake = s.wake.clone();
        platform::spawn(async move {
            let bytes = platform::device_picker::read(&offer.source, limit).await;
            if out.send((offer, bytes)).await.is_ok() {
                wake();
            }
        });
        return true;
    }
    changed
}

/// The next `[Image #N]` marker, numbered past the highest one in `text` as Solid does.
fn image_marker(text: &str) -> String {
    let highest = text
        .split_inclusive(']')
        .filter_map(|chunk| {
            let inner = chunk.strip_suffix(']')?;
            let inner = inner[inner.rfind('[')? + 1..].trim();
            let (kind, count) = inner.split_at_checked(5)?;
            if !kind.eq_ignore_ascii_case("image") {
                return None;
            }
            let count = count.trim_start().strip_prefix('#')?.trim();
            // `parse` alone would also take a leading `+`.
            count.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
            count.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0);
    format!("[Image #{}]", highest.saturating_add(1))
}

pub fn notice(name: &str, error: Error) -> String {
    t(match error {
        Error::TooLarge => "promptInput.attachFiles.rejected.tooLarge",
        Error::Limit => "promptInput.attachFiles.rejected.limit",
        Error::Unreadable => "promptInput.attachFiles.rejected.unreadable",
    })
    .replace("{name}", name)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn poll_drains_buffered_device_read_after_sender_drop_and_clears_when_closed_empty() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        assert!(available(&s));
        let mut tx = rune::Tx::default();

        // Pending empty channel stays open and reports unchanged.
        let (out, input) = bounded(1);
        s.composer.device.read = Some(input);
        assert!(!poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_some());

        // Buffered item is still attached even after the sender has dropped.
        let offer = Offer {
            name: "notes.txt".into(),
            mime: "text/plain".into(),
            source: platform::device_picker::Source::Document(
                rune::file_dialog::FileHandle::from_path(std::path::Path::new("notes.txt")),
            ),
        };
        out.try_send((offer, Ok(Arc::from(b"hello".as_slice()))))
            .unwrap();
        drop(out);
        let gen_before = s.composer.device.generation;
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_none());
        assert_eq!(s.composer.device.generation, gen_before);
        assert_eq!(s.composer.draft.attachments.len(), 1);

        // Closed empty channel clears read without calling cancel() (generation unchanged).
        let (out, input) = bounded(1);
        drop(out);
        s.composer.device.read = Some(input);
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_none());
        assert_eq!(s.composer.device.generation, gen_before);
        assert_eq!(s.composer.draft.attachments.len(), 1);
    }
}
