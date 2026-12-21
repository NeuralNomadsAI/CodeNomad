use crate::{
    backend::Backend,
    chat::tools::duration::{ActiveClip, Clock},
    content::PictureSource,
};
use codenomad_client::{Receiver, Sender};
use rune::{Image, ImageCache};
use rune_theme_codenomad::{attachment, layout::DrawnRect};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    rc::{Rc, Weak},
    sync::Arc,
};

mod budget;
mod full_res;
mod gallery;
mod poll;
mod view;
mod visibility;

use budget::{THUMBNAIL_MAX_EDGE, decoded_bytes};
pub(in crate::chat) use gallery::GalleryScope;
use gallery::{Gallery, PictureFetch, PreviewItem, PreviewSession};
pub(in crate::chat) use poll::poll_in_view;
pub(crate) use poll::reconcile_preview;
pub use view::attachment_chip;
pub(in crate::chat) use view::presentation_active;
pub(super) use view::{preview, tool, tool_file_owner};

const CONCURRENT: usize = 2;

#[cfg(all(feature = "test-support", target_arch = "wasm32"))]
pub(crate) mod browser_fixture;

pub(super) enum LocalImageState {
    Ready(Image),
    Pending(Option<[u32; 2]>),
    Failed,
}

struct HoverPreview {
    key: String,
    anchor: String,
    label: String,
}

impl HoverPreview {
    fn new(key: impl Into<String>, anchor: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            anchor: anchor.into(),
            label: label.into(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Pictures {
    backend: Option<Backend>,
    cache: Option<ImageCache>,
    sentinel: RefCell<Option<Image>>,
    local_rects: RefCell<HashMap<String, Weak<DrawnRect>>>,
    gallery_stack: RefCell<Vec<Option<Gallery>>>,
    images: HashMap<String, Entry>,
    waiting: VecDeque<String>,
    preview: Option<PreviewSession>,
    zoom: attachment::ImageZoom,
    hover: Option<HoverPreview>,
    full_res: Option<FullResLoad>,
    access_tick: u64,
    bind_gen: u64,
    state_revision: u64,
}

struct FullResLoad {
    key: String,
    media: PictureSource,
    child: Option<Rc<str>>,
    mime: String,
    fetch: PictureFetch,
}

struct Entry {
    lease: Weak<()>,
    media: PictureSource,
    child: Option<Rc<str>>,
    mime: String,
    max_edge: Option<f32>,
    visible: bool,
    clip_gate: Option<(Rc<DrawnRect>, ActiveClip)>,
    request: Option<(Sender<()>, Receiver<Option<Arc<Vec<u8>>>>)>,
    image: Option<Image>,
    frames: usize,
    last_size: Option<[u32; 2]>,
    settled: bool,
    last_seen: u64,
}

fn entry_in_view(entry: &Entry, view: Option<(&Clock, [f32; 4])>) -> bool {
    if entry.lease.strong_count() == 0 {
        return false;
    }
    let Some((drawn, clip)) = &entry.clip_gate else {
        return entry.visible;
    };
    let Some((clock, bounds)) = view else {
        return entry.visible;
    };
    let rect = drawn.get();
    if rect[2] > 0.0 && rect[3] > 0.0 {
        clock.rect_in_view(rect, bounds, clip)
    } else if clip.is_clipped() {
        false
    } else {
        entry.visible
    }
}

impl Pictures {
    fn register_gallery_item(&self, item: PreviewItem) -> (Gallery, usize) {
        let mut stack = self.gallery_stack.borrow_mut();
        if let Some(slot) = stack.last_mut() {
            let gallery = slot.get_or_insert_with(|| Rc::new(RefCell::new(Vec::new())));
            let mut items = gallery.borrow_mut();
            let index = items.len();
            items.push(item);
            return (Rc::clone(gallery), index);
        }
        (Rc::new(RefCell::new(vec![item])), 0)
    }

    pub(crate) fn bind(&mut self, backend: Backend) {
        self.clear();
        self.backend = Some(backend);
    }

    pub(crate) fn unbind(&mut self) {
        let had_backend = self.backend.take().is_some();
        let has_state = !self.images.is_empty()
            || !self.waiting.is_empty()
            || !self.local_rects.borrow().is_empty()
            || self.cache.is_some()
            || self.preview.is_some()
            || self.hover.is_some()
            || self.full_res.is_some();
        if had_backend || has_state {
            self.clear();
        }
    }

    pub(crate) fn unbind_connection(&mut self, connection: &codenomad_client::http::Http) {
        if self
            .backend
            .as_ref()
            .is_some_and(|bound| bound.client.same_connection(connection))
        {
            self.unbind();
        }
    }

    pub(crate) fn unbind_unless_connection(&mut self, connection: &codenomad_client::http::Http) {
        if self
            .backend
            .as_ref()
            .is_some_and(|bound| !bound.client.same_connection(connection))
        {
            self.unbind();
        }
    }

    pub(crate) fn unbind_replaced_connection(&mut self, current: &Backend) {
        if self.backend.as_ref().is_some_and(|bound| {
            bound.base == current.base
                && bound.client.server_identity().is_some()
                && bound.client.server_identity() == current.client.server_identity()
                && !bound.client.same_connection(&current.client)
        }) {
            self.unbind();
        }
    }

    pub(crate) fn unbind_workspace(
        &mut self,
        workspace_id: &str,
        connection: Option<&codenomad_client::http::Http>,
    ) {
        if self.backend.as_ref().is_some_and(|bound| {
            bound.workspace == workspace_id
                && connection.is_none_or(|conn| bound.client.same_connection(conn))
        }) {
            self.unbind();
        }
    }

    pub(in crate::chat) fn can_observe(&self, source: &PictureSource) -> bool {
        match source {
            PictureSource::Unavailable => false,
            PictureSource::Attachment(_) | PictureSource::Deferred(_) => self.backend.is_some(),
            PictureSource::Inline(_) | PictureSource::Http(_) => true,
        }
    }

    pub(in crate::chat) fn bind_gen(&self) -> u64 {
        self.bind_gen
    }

    pub(in crate::chat) fn observation_key(
        &self,
        storage_key: &str,
        scope: &Rc<()>,
        observing: bool,
    ) -> String {
        let mut stamp = DefaultHasher::new();
        (
            storage_key,
            self.bind_gen,
            Rc::as_ptr(scope) as usize,
            observing,
        )
            .hash(&mut stamp);
        format!("{storage_key}-{:x}", stamp.finish())
    }

    #[cfg(test)]
    pub(crate) fn image_count(&self) -> usize {
        self.images.len()
    }

    /// Releases decoded image handles, caches, overlays and in-flight reads while keeping
    /// acquired `last_size` dimensions so returning to a stashed tab avoids layout jumps.
    pub(crate) fn release_decoded(&mut self) {
        let mut changed = false;
        changed |= self.cache.take().is_some();
        changed |= self.preview.take().is_some();
        changed |= self.hover.take().is_some();
        changed |= self.full_res.take().is_some();
        changed |= !self.waiting.is_empty();
        self.waiting.clear();
        for entry in self.images.values_mut() {
            if let Some(size) = entry.image.as_ref().and_then(attachment::decoded_size) {
                entry.last_size = Some(size);
            }
            let cleared_image = entry.image.take().is_some();
            let cleared_request = entry.request.take().is_some();
            if cleared_image || cleared_request {
                entry.settled = false;
                changed = true;
            }
            entry.visible = false;
        }
        if changed {
            self.bind_gen = self.bind_gen.wrapping_add(1);
            self.state_revision = self.state_revision.wrapping_add(1);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.images.clear();
        self.waiting.clear();
        self.local_rects.borrow_mut().clear();
        self.cache = None;
        self.preview = None;
        self.hover = None;
        self.full_res = None;
        self.bind_gen = self.bind_gen.wrapping_add(1);
        self.state_revision = self.state_revision.wrapping_add(1);
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        let mut decoded_by_id = HashMap::new();
        let mut total = self.images.iter().fold(0usize, |total, (key, entry)| {
            if let Some(image) = entry.image.as_ref() {
                let bytes = decoded_bytes(image, entry.frames);
                decoded_by_id
                    .entry(image.id())
                    .and_modify(|existing: &mut usize| *existing = (*existing).max(bytes))
                    .or_insert(bytes);
            }
            let source = match &entry.media {
                PictureSource::Inline(bytes) => bytes.len(),
                PictureSource::Http(url) => url.len(),
                PictureSource::Attachment(_)
                | PictureSource::Deferred(_)
                | PictureSource::Unavailable => 0,
            };
            total
                .saturating_add(key.len())
                .saturating_add(entry.mime.len())
                .saturating_add(source)
        });
        if let Some(preview) = &self.preview {
            let bytes = decoded_bytes(&preview.image, preview.frames);
            decoded_by_id
                .entry(preview.image.id())
                .and_modify(|existing: &mut usize| *existing = (*existing).max(bytes))
                .or_insert(bytes);
            if let Some(pending) = &preview.pending
                && let Some(image) = pending.fetch.image.as_ref()
            {
                let bytes = decoded_bytes(image, pending.fetch.frames);
                decoded_by_id
                    .entry(image.id())
                    .and_modify(|existing: &mut usize| *existing = (*existing).max(bytes))
                    .or_insert(bytes);
            }
        }
        if let Some(slot) = &self.full_res
            && let Some(image) = slot.fetch.image.as_ref()
        {
            let bytes = decoded_bytes(image, slot.fetch.frames);
            decoded_by_id
                .entry(image.id())
                .and_modify(|existing: &mut usize| *existing = (*existing).max(bytes))
                .or_insert(bytes);
        }
        for bytes in decoded_by_id.into_values() {
            total = total.saturating_add(bytes);
        }
        total
    }
}

fn source_key(key: &str, source: &PictureSource, mime: &str) -> String {
    source_key_with_origin(key, source, mime, None)
}

fn source_key_with_origin(
    key: &str,
    source: &PictureSource,
    mime: &str,
    origin: Option<u64>,
) -> String {
    let mut stamp = DefaultHasher::new();
    (source, mime, origin).hash(&mut stamp);
    format!("{key}-{:x}", stamp.finish())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod authority_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod binding_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod navigation_tests;
#[cfg(test)]
mod tests;
