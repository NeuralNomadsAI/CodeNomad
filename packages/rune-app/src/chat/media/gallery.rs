use super::budget::{DECODED_BUDGET, decoded_bytes_for};
use crate::content::PictureSource;
use codenomad_client::{Receiver, Sender};
use rune::Image;
use rune_theme_codenomad::attachment;
use std::{cell::RefCell, rc::Rc, sync::Arc};

pub(super) type Gallery = Rc<RefCell<Vec<PreviewItem>>>;

thread_local! {
    static GALLERIES: RefCell<Vec<Gallery>> = const { RefCell::new(Vec::new()) };
}

/// Scopes presented images within one response or attachment group during row build.
pub(in crate::chat) struct GalleryScope {
    _private: (),
}

impl GalleryScope {
    pub(in crate::chat) fn enter() -> Self {
        GALLERIES.with(|stack| stack.borrow_mut().push(Rc::new(RefCell::new(Vec::new()))));
        Self { _private: () }
    }

    pub(super) fn ensure() -> Option<Self> {
        let empty = GALLERIES.with(|stack| stack.borrow().is_empty());
        empty.then(Self::enter)
    }

    pub(super) fn register(item: PreviewItem) -> (Gallery, usize) {
        GALLERIES.with(|stack| {
            if let Some(gallery) = stack.borrow().last() {
                let mut items = gallery.borrow_mut();
                let index = items.len();
                items.push(item);
                return (Rc::clone(gallery), index);
            }
            (Rc::new(RefCell::new(vec![item])), 0)
        })
    }
}

impl Drop for GalleryScope {
    fn drop(&mut self) {
        GALLERIES.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildOwnerCheck {
    pub(super) tool_key: String,
    pub(super) index: usize,
    pub(super) epochs: Vec<(u64, u64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PreviewItem {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) media: PictureSource,
    pub(super) mime: String,
    pub(super) child: Option<Rc<str>>,
    pub(super) child_owner: Option<ChildOwnerCheck>,
    pub(super) unavailable: bool,
}

impl PreviewItem {
    pub(super) fn new(
        key: String,
        name: String,
        media: PictureSource,
        mime: String,
        child: Option<Rc<str>>,
        child_owner: Option<ChildOwnerCheck>,
    ) -> Self {
        Self {
            key,
            name,
            media,
            mime,
            child,
            child_owner,
            unavailable: false,
        }
    }
}

pub(super) struct PendingPreviewLoad {
    pub(super) generation: u64,
    pub(super) target_index: usize,
    pub(super) direction: isize,
    pub(super) item: PreviewItem,
    pub(super) request: Option<(Sender<()>, Receiver<Option<Arc<Vec<u8>>>>)>,
    pub(super) image: Option<Image>,
    pub(super) frames: usize,
    pub(super) settled: bool,
}

impl PendingPreviewLoad {
    pub(super) fn new(
        generation: u64,
        target_index: usize,
        direction: isize,
        item: PreviewItem,
    ) -> Self {
        Self {
            generation,
            target_index,
            direction,
            item,
            request: None,
            image: None,
            frames: 1,
            settled: false,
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
            items: vec![PreviewItem::new(key, name, media, mime, None, None)],
            current: 0,
            image,
            frames: 1,
            pending: None,
            generation: 1,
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

    pub(super) fn has_child_items(&self) -> bool {
        self.items.iter().any(|item| item.child_owner.is_some())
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
