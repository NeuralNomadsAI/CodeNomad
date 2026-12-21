use super::draft::{Attachment, MAX_FILE, MAX_FILES, MAX_PARTS, MAX_TOTAL};
use crate::{Phase, State, platform, strings::t};
use codenomad_client::{Receiver, bounded};
use std::{collections::VecDeque, sync::Arc};

pub use platform::device_picker::{Error, Offer};

type Read = Receiver<(Offer, Result<Arc<[u8]>, Error>)>;

#[derive(Clone)]
pub(super) struct ImageTarget {
    scope: std::rc::Rc<()>,
    draft_epoch: u64,
    range: (usize, usize),
    digest: String,
}

#[derive(Clone)]
enum PendingTarget {
    Scope(std::rc::Rc<()>),
    Image(ImageTarget),
}

impl ImageTarget {
    pub(super) fn capture(s: &mut State) -> Self {
        let draft_epoch = s.composer.sync_draft_epoch(&s.draft);
        Self {
            scope: s.input_scope.clone(),
            draft_epoch,
            range: s.draft.range(),
            digest: codenomad_client::speech::sha256_bytes_hex(s.draft.text.as_bytes()),
        }
    }

    pub(super) fn matches_quick(&self, s: &mut State) -> bool {
        std::rc::Rc::ptr_eq(&self.scope, &s.input_scope)
            && s.composer.sync_draft_epoch(&s.draft) == self.draft_epoch
            && s.draft.range() == self.range
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.scope, &other.scope)
            && self.draft_epoch == other.draft_epoch
            && self.range == other.range
            && self.digest == other.digest
    }

    fn insert(self, s: &mut State, marker: &str) {
        super::long_paste::insert_marker(&mut s.draft, marker);
        s.composer.bump_draft_epoch(&s.draft);
        // Only this insertion can advance other pastes at the same selection.
        let has_matching = s.composer.device.queued.iter().any(
            |(_, target)| matches!(target, PendingTarget::Image(target) if target.matches(&self)),
        );
        if !has_matching {
            return;
        }
        let next = Self::capture(s);
        for (_, target) in &mut s.composer.device.queued {
            if let PendingTarget::Image(target) = target
                && target.matches(&self)
            {
                *target = next.clone();
            }
        }
    }
}

#[derive(Default)]
pub struct Device {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) clipboard: Option<super::clipboard::Read>,
    queued: VecDeque<(Offer, PendingTarget)>,
    read: Option<(Read, PendingTarget)>,
    pub(super) range_snapshot: Option<super::line_snapshot::Pending>,
    pub(crate) choosing: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) owner: std::rc::Rc<()>,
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
        self.choosing
            || self.read.is_some()
            || !self.queued.is_empty()
            || self.range_snapshot.is_some()
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub fn set_notice(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn cancel_clipboard(&mut self) {
        self.clipboard = None;
    }

    pub(crate) fn cancel_pending_input(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.clipboard = None;
        }
        self.range_snapshot = None;
    }

    pub(crate) fn cancel_range_snapshot(&mut self) {
        self.range_snapshot = None;
    }

    pub(crate) fn has_range_snapshot(&self) -> bool {
        self.range_snapshot.is_some()
    }

    pub fn cancel(&mut self) {
        *self = Self::default();
    }
}

/// Attaches `content`'s files or image; returns whether that consumed the paste.
pub fn paste(s: &mut State, content: &rune::clipboard::ClipboardContent) -> bool {
    super::device_picker::paste(s, content)
}

pub fn available(s: &State) -> bool {
    if super::recall::is_active(s) || s.composer_editing_locked() {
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
    if !s.composer.device.busy() {
        s.composer.device.clear_notice();
    }
    for offer in offers {
        if s.composer.device.queued.len() >= MAX_FILES {
            s.composer
                .device
                .set_notice(notice(&offer.name, Error::Limit));
            break;
        }
        let target = if matches!(offer.source, platform::device_picker::Source::Png(_)) {
            PendingTarget::Image(ImageTarget::capture(s))
        } else {
            PendingTarget::Scope(s.input_scope.clone())
        };
        s.composer.device.queued.push_back((offer, target));
    }
}

pub fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    s.composer.sync_draft_epoch(&s.draft);
    if !available(s) {
        if s.composer.device.file_work() {
            s.composer.device.cancel();
            return true;
        }
        return false;
    }
    let mut changed = super::line_snapshot::poll(s, tx);
    #[cfg(target_arch = "wasm32")]
    if let Some(choice) = &s.composer.device.browser {
        match choice.result.try_recv() {
            Ok(offers) => {
                let current = s.current_scope(&choice.scope);
                s.composer.device.browser = None;
                s.composer.device.choosing = false;
                if current {
                    enqueue(s, offers);
                }
                changed = true;
            }
            Err(codenomad_client::TryRecvError::Closed) => {
                s.composer.device.browser = None;
                s.composer.device.choosing = false;
                changed = true;
            }
            Err(codenomad_client::TryRecvError::Empty) => {}
        }
    }
    if let Some((read, target)) = &s.composer.device.read {
        match read.try_recv() {
            Ok((offer, result)) => {
                let target = target.clone();
                s.composer.device.read = None;
                let stale = match &target {
                    PendingTarget::Scope(scope) => !s.current_scope(scope),
                    PendingTarget::Image(target) => !target.matches(&ImageTarget::capture(s)),
                };
                let error = match result {
                    _ if stale => None,
                    Ok(bytes) => {
                        let marker =
                            matches!(target, PendingTarget::Image(_)).then(|| image_marker(s));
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
                            && super::attachment_draft_admissible(s)
                        {
                            if let (Some(marker), PendingTarget::Image(target)) = (marker, target) {
                                target.insert(s, &marker);
                            }
                            if s.composer.shell_mode {
                                s.composer.picker.reset();
                            } else {
                                s.composer.picker.draft_updated(
                                    &s.draft,
                                    &s.composer.draft,
                                    &s.reads,
                                    &s.wake,
                                );
                            }
                            super::draft_changed(s, tx);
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
    while let Some((offer, target)) = s.composer.device.queued.pop_front() {
        let stale = match &target {
            PendingTarget::Scope(scope) => !s.current_scope(scope),
            PendingTarget::Image(target) => !target.matches(&ImageTarget::capture(s)),
        };
        if stale {
            changed = true;
            continue;
        }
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
            let bytes = platform::device_picker::read(&offer.source, limit, MAX_FILE).await;
            if out.send((offer, bytes)).await.is_ok() {
                wake();
            }
        });
        return true;
    }
    changed
}

fn image_marker(s: &State) -> String {
    super::draft_media::media_marker(
        &s.draft.text,
        &s.composer.draft.attachments,
        super::draft_media::MediaKind::Image,
    )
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
        s.composer.device.read = Some((input, PendingTarget::Scope(s.input_scope.clone())));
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
        s.composer.device.read = Some((input, PendingTarget::Scope(s.input_scope.clone())));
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
        let owner = s.composer.device.owner.clone();
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_none());
        assert!(std::rc::Rc::ptr_eq(&s.composer.device.owner, &owner));
        assert_eq!(s.composer.draft.attachments.len(), 1);

        // A closed channel must not cancel other work owned by this device.
        let (out, input) = bounded(1);
        drop(out);
        s.composer.device.read = Some((input, PendingTarget::Scope(s.input_scope.clone())));
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.device.read.is_none());
        assert!(std::rc::Rc::ptr_eq(&s.composer.device.owner, &owner));
        assert_eq!(s.composer.draft.attachments.len(), 1);
    }

    #[test]
    fn pending_image_rejects_text_and_selection_aba_returns() {
        // 1. Text edit A -> B -> A returning to identical text and range rejects stale image.
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        s.draft = rune::TextEdit::new("hello");
        s.draft.set_caret(5);
        let mut tx = rune::Tx::default();
        let target = PendingTarget::Image(ImageTarget::capture(&mut s));
        let (out, input) = bounded(1);
        s.composer.device.read = Some((input, target));
        s.draft.insert("x");
        crate::composer::view::changed(&mut s, &mut tx);
        s.draft.set_selection(5, 6);
        s.draft.insert("");
        crate::composer::view::changed(&mut s, &mut tx);
        assert_eq!(s.draft.text, "hello");
        assert_eq!(s.draft.range(), (5, 5));
        let offer = Offer {
            name: "clipboard.png".into(),
            mime: "image/png".into(),
            source: platform::device_picker::Source::Png(clipboard_png(1).image().unwrap().clone()),
        };
        out.try_send((offer, Ok(Arc::from(b"png".as_slice()))))
            .unwrap();
        assert!(poll(&mut s, &mut tx));
        assert_eq!(s.draft.text, "hello");
        assert!(s.composer.draft.attachments.is_empty());

        // 2. Selection move A -> B -> A observed between polls also rejects stale image.
        s.draft.set_caret(5);
        let target = PendingTarget::Image(ImageTarget::capture(&mut s));
        let (out, input) = bounded(1);
        s.composer.device.read = Some((input, target));
        s.draft.set_caret(0);
        let _ = poll(&mut s, &mut tx);
        s.draft.set_caret(5);
        let offer = Offer {
            name: "clipboard.png".into(),
            mime: "image/png".into(),
            source: platform::device_picker::Source::Png(clipboard_png(2).image().unwrap().clone()),
        };
        out.try_send((offer, Ok(Arc::from(b"png".as_slice()))))
            .unwrap();
        assert!(poll(&mut s, &mut tx));
        assert_eq!(s.draft.text, "hello");
        assert!(s.composer.draft.attachments.is_empty());
    }

    #[test]
    fn pending_document_and_queued_items_reject_renewed_scope_while_accepting_unchanged_identical_images()
     {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        let mut tx = rune::Tx::default();

        let (out, input) = bounded(1);
        s.composer.device.read = Some((input, PendingTarget::Scope(s.input_scope.clone())));
        s.renew_scope();
        let offer = Offer {
            name: "notes.txt".into(),
            mime: "text/plain".into(),
            source: platform::device_picker::Source::Document(
                rune::file_dialog::FileHandle::from_bytes("notes.txt", b"hello"),
            ),
        };
        out.try_send((offer, Ok(Arc::from(b"hello".as_slice()))))
            .unwrap();
        assert!(poll(&mut s, &mut tx));
        assert!(s.composer.draft.attachments.is_empty());
        assert!(!s.composer.device.busy());

        // Legitimate identical-content PNGs pasted consecutively without edits are both accepted.
        let image = clipboard_png(1);
        for expected in ["[Image #1]", "[Image #1][Image #2]"] {
            let target = PendingTarget::Image(ImageTarget::capture(&mut s));
            let (out, input) = bounded(1);
            s.composer.device.read = Some((input, target));
            let offer = Offer {
                name: "clipboard.png".into(),
                mime: "image/png".into(),
                source: platform::device_picker::Source::Png(image.image().unwrap().clone()),
            };
            out.try_send((offer, Ok(Arc::from(image.image().unwrap().png()))))
                .unwrap();
            assert!(poll(&mut s, &mut tx));
            assert_eq!(s.draft.text, expected);
        }
        assert_eq!(s.composer.draft.attachments.len(), 2);
    }
}
