use super::{
    Pictures,
    budget::{DECODED_BUDGET, decoded_bytes_for},
    poll::{decode_full_res, spawn_picture_fetch},
};
use crate::{backend::Backend, content::PictureSource};
use codenomad_client::{Receiver, Sender};
use rune::{Image, ImageCache};
use rune_theme_codenomad::attachment;
use std::{cell::RefCell, rc::Rc, sync::Arc};

pub(super) type Gallery = Rc<RefCell<Vec<PreviewItem>>>;

/// Lazily scopes presented images within one response or attachment group on the owning `Pictures`.
pub(in crate::chat) struct GalleryScope<'a> {
    stack: &'a RefCell<Vec<Option<Gallery>>>,
}

impl<'a> GalleryScope<'a> {
    pub(in crate::chat) fn enter(pictures: &'a Pictures) -> Self {
        pictures.gallery_stack.borrow_mut().push(None);
        Self {
            stack: &pictures.gallery_stack,
        }
    }

    pub(super) fn ensure(pictures: &'a Pictures) -> Option<Self> {
        let empty = pictures.gallery_stack.borrow().is_empty();
        empty.then(|| Self::enter(pictures))
    }
}

impl Drop for GalleryScope<'_> {
    fn drop(&mut self) {
        self.stack.borrow_mut().pop();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AuthorityStamp {
    pub(super) revision: u64,
    pub(super) rows_len: usize,
    pub(super) children_generation: u64,
    pub(super) queue_revision: u64,
    pub(super) history_detached: bool,
}

impl AuthorityStamp {
    pub(super) fn from_rows(
        revision: u64,
        rows_len: usize,
        children_generation: u64,
        queue_revision: u64,
        history_detached: bool,
    ) -> Self {
        Self {
            revision,
            rows_len,
            children_generation,
            queue_revision,
            history_detached,
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn capture(s: &crate::State) -> Self {
        let rows = s.transcript_display.messages.visible(&s.messages);
        Self::from_rows(
            s.revision,
            rows.len(),
            s.transcript_display.children.generation(),
            s.transcript_display.queue.content_revision(),
            s.history_detached,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PreviewOrigin {
    MessageFile {
        file_id: String,
    },
    QueuedFile {
        prompt_id: String,
        file_id: String,
    },
    Tool {
        tool_key: String,
        index: usize,
        chain: Vec<(Option<Rc<str>>, Rc<str>, (u64, u64))>,
    },
    /// Opened from [`super::standalone`] or a test: no transcript row owns it.
    Standalone,
}

impl PreviewOrigin {
    pub(super) fn epochs_current(&self, children: &crate::chat::tools::children::Children) -> bool {
        match self {
            Self::Tool { chain, .. } if !chain.is_empty() => {
                chain.iter().all(|(parent, id, epoch)| {
                    children
                        .verified_file_steps(parent.as_deref(), id)
                        .is_some_and(|(_, current)| current == *epoch)
                })
            }
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PreviewItem {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) media: PictureSource,
    pub(super) mime: String,
    pub(super) child: Option<Rc<str>>,
    pub(super) origin: PreviewOrigin,
    pub(super) unavailable: bool,
}

impl PreviewItem {
    pub(super) fn new(
        key: String,
        name: String,
        media: PictureSource,
        mime: String,
        child: Option<Rc<str>>,
        origin: PreviewOrigin,
    ) -> Self {
        Self {
            key,
            name,
            media,
            mime,
            child,
            origin,
            unavailable: false,
        }
    }
}

pub(super) struct PictureFetch {
    pub(super) request: Option<(Sender<()>, Receiver<Option<Arc<Vec<u8>>>>)>,
    pub(super) image: Option<Image>,
    pub(super) frames: usize,
    pub(super) settled: bool,
}

impl Default for PictureFetch {
    fn default() -> Self {
        Self {
            request: None,
            image: None,
            frames: 1,
            settled: false,
        }
    }
}

pub(super) enum FetchPoll {
    Idle,
    Progressed,
    Ready(Image, usize),
    Failed,
}

impl PictureFetch {
    pub(super) fn waiting_to_start(&self) -> bool {
        !self.settled && self.request.is_none() && self.image.is_none()
    }

    pub(super) fn in_flight(&self) -> bool {
        !self.settled
            && (self.request.is_some()
                || self.image.as_ref().is_some_and(|image| !image.is_ready()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn poll(
        &mut self,
        media: &PictureSource,
        mime: &str,
        child: Option<&Rc<str>>,
        backend: &Option<Backend>,
        cache: &mut Option<ImageCache>,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
    ) -> FetchPoll {
        if self.settled {
            return FetchPoll::Idle;
        }
        let mut progressed = false;
        if let Some(bytes) = self
            .request
            .as_ref()
            .and_then(|(_, result)| result.try_recv().ok())
        {
            self.request = None;
            let (image, frames, settled) = decode_full_res(cache, wake, bytes);
            self.image = image;
            self.frames = frames;
            self.settled = settled;
            if self.settled {
                return FetchPoll::Failed;
            }
            progressed = true;
        }
        if self.image.as_ref().is_some_and(Image::is_ready) {
            let valid = self
                .image
                .as_ref()
                .filter(|image| is_valid_ready_image(image) && validate_decoded(image, self.frames))
                .cloned();
            self.settled = true;
            if let Some(image) = valid {
                return FetchPoll::Ready(image, self.frames);
            }
            self.image = None;
            return FetchPoll::Failed;
        }
        if self.request.is_none() && self.image.is_none() {
            self.request = Some(spawn_picture_fetch(
                media.clone(),
                mime.to_owned(),
                child,
                backend.clone(),
                reads.clone(),
                wake.clone(),
            ));
        }
        if progressed {
            FetchPoll::Progressed
        } else {
            FetchPoll::Idle
        }
    }
}

pub(super) struct PendingPreviewLoad {
    pub(super) generation: u64,
    pub(super) target_index: usize,
    pub(super) direction: isize,
    pub(super) item: PreviewItem,
    pub(super) verified_stamp: AuthorityStamp,
    pub(super) fetch: PictureFetch,
}

impl PendingPreviewLoad {
    pub(super) fn new(
        generation: u64,
        target_index: usize,
        direction: isize,
        item: PreviewItem,
        verified_stamp: AuthorityStamp,
    ) -> Self {
        Self {
            generation,
            target_index,
            direction,
            item,
            verified_stamp,
            fetch: PictureFetch::default(),
        }
    }
}

pub(super) struct PreviewSession {
    pub(super) return_focus: String,
    pub(super) items: Vec<PreviewItem>,
    pub(super) current: usize,
    pub(super) image: Image,
    pub(super) frames: usize,
    pub(super) pending: Option<PendingPreviewLoad>,
    pub(super) generation: u64,
    pub(super) verified_stamp: AuthorityStamp,
}

impl PreviewSession {
    #[cfg(test)]
    pub(super) fn single(
        return_focus: String,
        key: String,
        name: String,
        media: PictureSource,
        mime: String,
        image: Image,
    ) -> Self {
        Self {
            return_focus,
            items: vec![PreviewItem::new(
                key,
                name,
                media,
                mime,
                None,
                PreviewOrigin::Standalone,
            )],
            current: 0,
            image,
            frames: 1,
            pending: None,
            generation: 1,
            verified_stamp: AuthorityStamp::default(),
        }
    }

    pub(super) fn current_item(&self) -> Option<&PreviewItem> {
        self.items.get(self.current)
    }

    pub(super) fn current_key(&self) -> &str {
        self.current_item().map_or("", |item| item.key.as_str())
    }

    pub(super) fn current_name(&self) -> &str {
        self.current_item().map_or("", |item| item.name.as_str())
    }

    pub(super) fn next_candidate_index(&self, from: usize, dir: isize) -> Option<usize> {
        let mut idx = from.checked_add_signed(dir)?;
        while idx < self.items.len() {
            if !self.items[idx].unavailable {
                return Some(idx);
            }
            idx = idx.checked_add_signed(dir)?;
        }
        None
    }

    pub(super) fn promote(
        &mut self,
        index: usize,
        image: Image,
        frames: usize,
        stamp: AuthorityStamp,
        zoom: &mut attachment::ImageZoom,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.current = index;
        self.image = image;
        self.frames = frames;
        self.verified_stamp = stamp;
        zoom.reset();
    }
}

pub(super) fn is_valid_ready_image(image: &Image) -> bool {
    image.is_ready()
        && image.error().is_none()
        && image.intrinsic_size().is_some()
        && attachment::decoded_size(image).is_none_or(|[width, height]| {
            codenomad_client::files::images::transcript_dimensions(width as usize, height as usize)
        })
}

pub(super) fn validate_decoded(image: &Image, frames: usize) -> bool {
    attachment::decoded_size(image).is_none_or(|[width, height]| {
        codenomad_client::files::images::transcript_dimensions(width as usize, height as usize)
            && (frames <= 1 || decoded_bytes_for(width, height, frames) <= DECODED_BUDGET)
    })
}
