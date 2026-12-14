use super::draft::{Attachment, MAX_FILE, MAX_FILES, MAX_PARTS, MAX_TOTAL};
use crate::{Phase, State, platform, strings::t};
use codenomad_client::{Receiver, bounded, scoped_op::ScopeGate};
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

#[derive(Clone)]
struct ImageTarget {
    scope: std::rc::Rc<()>,
    range: (usize, usize),
    digest: String,
}

impl ImageTarget {
    fn capture(scope: &std::rc::Rc<()>, draft: &rune::TextEdit) -> Self {
        Self {
            scope: scope.clone(),
            range: draft.range(),
            digest: codenomad_client::speech::sha256_bytes_hex(draft.text.as_bytes()),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.scope, &other.scope)
            && self.range == other.range
            && self.digest == other.digest
    }

    fn insert(self, s: &mut State, marker: &str) {
        super::long_paste::insert_marker(&mut s.draft, marker);
        // Only this insertion can advance other pastes at the same selection.
        let mut next = None;
        for (_, target) in &mut s.composer.device.queued {
            if let Some(target) = target
                && target.matches(&self)
            {
                target.clone_from(
                    next.get_or_insert_with(|| Self::capture(&s.input_scope, &s.draft)),
                );
            }
        }
    }
}

#[derive(Default)]
pub struct Device {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) clipboard: Option<super::clipboard::Read>,
    queued: VecDeque<(Offer, Option<ImageTarget>)>,
    read: Option<(Read, Option<ImageTarget>)>,
    pub(crate) choosing: bool,
    pub(crate) gate: ScopeGate<()>,
    #[cfg(target_arch = "wasm32")]
    pub(crate) browser: Option<platform::device_picker::Choice>,
    pub notice: Option<String>,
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
    }

    pub fn set_notice(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    pub fn cancel(&mut self) {
        let mut gate = std::mem::take(&mut self.gate);
        gate.invalidate();
        *self = Self {
            gate,
            ..Self::default()
        };
    }
}

/// Attaches `content`'s files or image; returns whether that consumed the paste.
pub fn paste(s: &mut State, content: &rune::clipboard::ClipboardContent) -> bool {
    platform::device_picker::paste(s, content)
}

pub fn available(s: &State) -> bool {
    if s.composer.recall.is_some() || s.composer_editing_locked() {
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
        let target = matches!(offer.source, platform::device_picker::Source::Png(_))
            .then(|| ImageTarget::capture(&s.input_scope, &s.draft));
        queue.queued.push_back((offer, target));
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
    if let Some((read, target)) = &s.composer.device.read {
        match read.try_recv() {
            Ok((offer, result)) => {
                let target = target.clone();
                s.composer.device.read = None;
                let error = match result {
                    _ if target.as_ref().is_some_and(|target| {
                        !target.matches(&ImageTarget::capture(&s.input_scope, &s.draft))
                    }) =>
                    {
                        None
                    }
                    Ok(bytes) => {
                        let marker = target.as_ref().map(|_| image_marker(s));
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
                            if let (Some(marker), Some(target)) = (marker, target) {
                                target.insert(s, &marker);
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
    if let Some((offer, target)) = s.composer.device.queued.pop_front() {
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
        s.composer.device.read = Some((input, target));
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

fn image_marker(s: &State) -> String {
    let tokens = s
        .composer
        .draft
        .attachments
        .iter()
        .filter_map(|part| match part {
            Attachment::Device { token, .. } => token.as_deref(),
            _ => None,
        });
    let used = std::iter::once(s.draft.text.as_str())
        .chain(tokens)
        .flat_map(|text| super::long_paste::numbered_tokens(text, "image"))
        .map(|(_, id)| id);
    format!("[Image #{}]", super::long_paste::next_id(used, 0))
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
    fn draft_review_first_file_is_kept_before_session_creation() {
        let mut s = crate::init();
        let project = crate::catalog::Project {
            id: "ws-1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.connection =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        launcher.project = Some(project.clone());
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        crate::workspace::opened(&mut s, &project);
        s.screen.launcher_mut().unwrap().authentication_required = true;
        assert!(!s.no_session_composer_active());
        assert!(!crate::workspace::attachment_draft_admissible(&s));
        s.screen.launcher_mut().unwrap().authentication_required = false;
        assert!(s.no_session_composer_active() && available(&s));

        let offer = Offer {
            name: "notes.txt".into(),
            mime: "text/plain".into(),
            source: platform::device_picker::Source::Document(
                rune::file_dialog::FileHandle::from_bytes("notes.txt", b"hello"),
            ),
        };
        let (out, input) = bounded(1);
        s.composer.device.read = Some((input, None));
        out.try_send((offer, Ok(Arc::from(b"hello".as_slice()))))
            .unwrap();
        poll(&mut s, &mut rune::Tx::default());
        assert_eq!(s.composer.draft.inline_usage(), (1, 5));
        assert!(s.composer.device.notice.is_none());
    }

    fn clipboard_png(width: u8) -> rune::clipboard::ClipboardContent {
        use rune::clipboard::{ClipboardContent, ClipboardImage};
        let png = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, width, 0, 0, 0,
            1,
        ];
        ClipboardContent::default().with_image(ClipboardImage::from_png(png.as_slice()).unwrap())
    }

    fn paste_image(s: &mut State, before_completion: impl FnOnce(&mut State)) {
        assert!(paste(s, &clipboard_png(1)));
        drain_images(s, before_completion);
    }

    fn drain_images(s: &mut State, before_completion: impl FnOnce(&mut State)) {
        let (wake, ready) = std::sync::mpsc::channel();
        s.wake = Arc::new(move || {
            let _ = wake.send(());
        });
        let mut tx = rune::Tx::default();
        poll(s, &mut tx);
        before_completion(s);
        while s.composer.device.busy() {
            ready
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            poll(s, &mut tx);
        }
    }

    #[test]
    fn review_input_two_queued_images_replace_the_same_selection_once() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        s.draft = rune::TextEdit::new("aXb");
        s.draft.set_selection(1, 2);
        let images = [clipboard_png(1), clipboard_png(2)];
        for image in &images {
            assert!(paste(&mut s, image));
        }
        drain_images(&mut s, |_| {});
        assert_eq!(s.draft.text, "a[Image #1][Image #2]b");
        assert_eq!(s.composer.draft.attachments.len(), 2);
        for (part, image) in s.composer.draft.attachments.iter().zip(images) {
            let Attachment::Device { bytes, .. } = part else {
                panic!("expected image");
            };
            assert_eq!(bytes.as_ref(), image.image().unwrap().png());
        }
    }

    #[test]
    fn draft_review_pending_image_does_not_replace_a_new_selection() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        s.draft = rune::TextEdit::new("keep");
        s.draft.set_caret(0);
        paste_image(&mut s, |s| s.draft.set_selection(0, 4));
        assert_eq!(s.draft.text, "keep");
        assert_eq!(s.draft.range(), (0, 4));
        assert!(s.composer.draft.attachments.is_empty());
    }

    #[test]
    fn draft_review_clearing_text_does_not_reassign_a_retained_image_marker() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        paste_image(&mut s, |_| {});
        crate::composer::menu::clear(&mut s, &mut rune::Tx::default());
        assert!(s.draft.text.is_empty());
        assert_eq!(s.composer.draft.attachments.len(), 1);
        paste_image(&mut s, |_| {});
        assert_eq!(s.composer.draft.attachments.len(), 2);
        s.composer.draft.remove(&mut s.draft, 0);
        assert_eq!(s.draft.text, "[Image #2]");
    }

    #[test]
    fn poll_drains_buffered_device_read_after_sender_drop_and_clears_when_closed_empty() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        assert!(available(&s));
        let mut tx = rune::Tx::default();

        // Pending empty channel stays open and reports unchanged.
        let (out, input) = bounded(1);
        s.composer.device.read = Some((input, None));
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
        let ticket = s.composer.device.gate.current();
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_none());
        assert!(s.composer.device.gate.accepts(&ticket));
        assert_eq!(s.composer.draft.attachments.len(), 1);

        // Closed empty channel clears read without calling cancel() (generation unchanged).
        let (out, input) = bounded(1);
        drop(out);
        s.composer.device.read = Some((input, None));
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_none());
        assert!(s.composer.device.gate.accepts(&ticket));
        assert_eq!(s.composer.draft.attachments.len(), 1);
    }
}
