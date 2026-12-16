use crate::{
    backend::Backend,
    chat::tools::duration::{ActiveClip, Clock},
    content::PictureSource,
};
use codenomad_client::{Receiver, Sender, bounded};
use rune::{Image, ImageCache};
use rune_theme_codenomad::{attachment, layout::DrawnRect};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    rc::{Rc, Weak},
    sync::Arc,
};

mod budget;
mod view;

#[cfg(test)]
use budget::encoded_frame_count_native;
use budget::{
    DECODED_BUDGET, THUMBNAIL_MAX_EDGE, animated_within_budget, decoded_bytes, decoded_bytes_for,
    encoded_frame_count, picture_cache, picture_limits,
};
pub use view::attachment_chip;
#[cfg(test)]
use view::{external_url, view_on_platform};
pub(super) use view::{preview, tool, tool_file_owner};

const CONCURRENT: usize = 2;

#[cfg(all(feature = "test-support", target_arch = "wasm32"))]
pub(crate) mod browser_fixture;

pub(super) enum LocalImageState {
    Ready(Image),
    Pending(Option<[u32; 2]>),
    Failed,
}

#[derive(Default)]
pub(crate) struct Pictures {
    backend: Option<Backend>,
    cache: Option<ImageCache>,
    sentinel: RefCell<Option<Image>>,
    local_rects: RefCell<HashMap<String, Weak<DrawnRect>>>,
    images: HashMap<String, Entry>,
    waiting: VecDeque<String>,
    preview: Option<(String, String, Image)>,
    zoom: attachment::ImageZoom,
    hover: Option<(String, String)>,
    full_res: Option<FullResLoad>,
    access_tick: u64,
    state_revision: u64,
}

struct FullResLoad {
    key: String,
    media: PictureSource,
    child: Option<Rc<str>>,
    mime: String,
    request: Option<(Sender<()>, Receiver<Option<Arc<Vec<u8>>>>)>,
    image: Option<Image>,
    frames: usize,
    settled: bool,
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

fn decode_full_res(
    cache: &mut Option<ImageCache>,
    wake: &rune::Waker,
    bytes: Option<Arc<Vec<u8>>>,
) -> (Option<Image>, usize, bool) {
    let frames = bytes
        .as_deref()
        .map_or(1, |raw| encoded_frame_count(raw.as_slice()));
    let admitted = bytes.filter(|raw| animated_within_budget(raw.as_slice(), frames));
    let settled = admitted.is_none();
    let image = admitted.map(|bytes| {
        cache
            .get_or_insert_with(|| picture_cache(wake))
            .load_with_limits(bytes.as_slice(), picture_limits())
    });
    (image, frames, settled)
}

fn decode_scaled(
    cache: &mut Option<ImageCache>,
    wake: &rune::Waker,
    bytes: Option<Arc<Vec<u8>>>,
    max_edge: f32,
) -> (Option<Image>, usize, bool) {
    let settled = bytes.is_none();
    let image = bytes.map(|bytes| {
        cache
            .get_or_insert_with(|| picture_cache(wake))
            .load_scaled_with_limits(bytes.as_slice(), max_edge, 1.0, picture_limits())
    });
    (image, 1, settled)
}

fn needs_full_res_upgrade(entry: &Entry) -> bool {
    let Some(max_edge) = entry.max_edge else {
        return false;
    };
    if matches!(
        entry.mime.as_str(),
        "image/svg+xml" | "image/gif" | "image/webp" | "image/apng"
    ) {
        return true;
    }
    entry
        .image
        .as_ref()
        .and_then(attachment::decoded_size)
        .is_none_or(|[w, h]| w.max(h) >= max_edge as u32)
}

fn spawn_picture_fetch(
    media: PictureSource,
    mime: String,
    child: Option<&Rc<str>>,
    mut backend: Option<Backend>,
    reads: crate::platform::reads::Reads,
    wake: rune::Waker,
) -> (Sender<()>, Receiver<Option<Arc<Vec<u8>>>>) {
    let (cancel, cancelled) = bounded(1);
    let (out, result) = bounded(1);
    if let (PictureSource::Deferred(_), Some(child), Some(backend)) = (&media, child, &mut backend)
    {
        backend.session = child.to_string();
    }
    crate::platform::spawn(async move {
        use crate::platform::reads::cancellable;
        let Some(_slot) = reads.background(&cancelled).await else {
            return;
        };
        let Some(bytes) = cancellable(&cancelled, media.bytes(backend.as_ref(), &mime)).await
        else {
            return;
        };
        if out.send(bytes.ok()).await.is_ok() {
            wake();
        }
    });
    (cancel, result)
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
    pub(crate) fn bind(&mut self, backend: Backend) {
        self.clear();
        self.backend = Some(backend);
    }

    pub(crate) fn preview_open(&self) -> bool {
        self.preview.is_some()
    }

    pub(crate) fn poll_zoom(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        self.preview.is_some() && self.zoom.poll(now, tx)
    }

    fn enlarge(&mut self, lookup: &str, anchor: &str, name: &str) -> bool {
        self.hover = None;
        let ready_full = self
            .full_res
            .as_ref()
            .filter(|slot| slot.key == lookup)
            .and_then(|slot| slot.image.as_ref())
            .filter(|image| image.is_ready() && image.error().is_none())
            .cloned();
        let image = ready_full.or_else(|| {
            self.images
                .get(lookup)
                .and_then(|entry| entry.image.clone())
        });
        let Some(image) = image else {
            self.drop_unused_full_res();
            return false;
        };
        self.zoom.reset();
        self.preview = Some((anchor.to_owned(), name.to_owned(), image));
        let wake = self.ensure_full_res(lookup);
        self.drop_unused_full_res();
        wake
    }

    fn close_preview(&mut self) {
        self.preview = None;
        self.drop_unused_full_res();
    }

    fn ensure_full_res(&mut self, key: &str) -> bool {
        let Some(entry) = self.images.get(key) else {
            return false;
        };
        if !needs_full_res_upgrade(entry) {
            return false;
        }
        if let Some(slot) = self.full_res.as_ref()
            && slot.key == key
            && slot.media == entry.media
        {
            return !slot.settled && slot.request.is_none() && slot.image.is_none();
        }
        self.full_res = Some(FullResLoad {
            key: key.to_owned(),
            media: entry.media.clone(),
            child: entry.child.clone(),
            mime: entry.mime.clone(),
            request: None,
            image: None,
            frames: 1,
            settled: false,
        });
        true
    }

    fn drop_unused_full_res(&mut self) {
        let preview_key = self
            .preview
            .as_ref()
            .and_then(|(anchor, _, _)| anchor.strip_suffix("-enlarge"));
        let hover_key = self.hover.as_ref().map(|(anchor, _)| anchor.as_str());
        if let Some(slot) = self.full_res.as_ref()
            && preview_key != Some(slot.key.as_str())
            && hover_key != Some(slot.key.as_str())
        {
            self.full_res = None;
        }
    }

    fn poll_full_res(&mut self, reads: &crate::platform::reads::Reads, wake: &rune::Waker) -> bool {
        self.drop_unused_full_res();
        let Some(slot) = self.full_res.as_mut() else {
            return false;
        };
        let mut changed = false;
        if let Some(bytes) = slot
            .request
            .as_ref()
            .and_then(|(_, result)| result.try_recv().ok())
        {
            slot.request = None;
            let (image, frames, settled) = decode_full_res(&mut self.cache, wake, bytes);
            slot.image = image;
            slot.frames = frames;
            slot.settled = settled;
            changed = true;
        }
        let mut upgrade_preview = None;
        if !slot.settled && slot.image.as_ref().is_some_and(Image::is_ready) {
            let decoded = slot.image.as_ref().and_then(attachment::decoded_size);
            if decoded.is_some_and(|[width, height]| {
                !codenomad_client::files::images::transcript_dimensions(
                    width as usize,
                    height as usize,
                ) || (slot.frames > 1
                    && decoded_bytes_for(width, height, slot.frames) > DECODED_BUDGET)
            }) {
                slot.image = None;
            } else if let Some(image) = slot
                .image
                .as_ref()
                .filter(|image| image.error().is_none())
                .cloned()
            {
                upgrade_preview = Some((slot.key.clone(), image));
            }
            slot.settled = true;
            changed = true;
        }
        if !slot.settled && slot.request.is_none() && slot.image.is_none() {
            slot.request = Some(spawn_picture_fetch(
                slot.media.clone(),
                slot.mime.clone(),
                slot.child.as_ref(),
                self.backend.clone(),
                reads.clone(),
                wake.clone(),
            ));
        }
        if let Some((key, image)) = upgrade_preview
            && let Some((anchor, _, current)) = self.preview.as_mut()
            && anchor.strip_suffix("-enlarge") == Some(key.as_str())
            && current.id() != image.id()
        {
            *current = image;
            self.zoom.reset();
            changed = true;
        }
        changed
    }

    #[cfg(test)]
    pub(crate) fn image_count(&self) -> usize {
        self.images.len()
    }

    #[cfg(test)]
    pub(crate) fn fixture_preview(&mut self, open: bool) {
        self.preview = open.then(|| {
            let wake: rune::Waker = Arc::new(|| {});
            let image = self
                .cache
                .get_or_insert_with(|| picture_cache(&wake))
                .load(Vec::new());
            ("preview".into(), "image.png".into(), image)
        });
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
        self.state_revision = self.state_revision.wrapping_add(1);
    }

    pub(super) fn local_images_stamp(&self) -> (u64, bool, usize) {
        let sentinel_ready = self
            .sentinel
            .borrow()
            .as_ref()
            .is_some_and(|image| image.is_ready() && image.error().is_none());
        let ready_count = self
            .images
            .values()
            .filter(|entry| entry.image.as_ref().is_some_and(Image::is_ready))
            .count();
        (self.state_revision, sentinel_ready, ready_count)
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
        if let Some((_, _, image)) = &self.preview {
            let bytes = decoded_bytes(image, 1);
            decoded_by_id
                .entry(image.id())
                .and_modify(|existing: &mut usize| *existing = (*existing).max(bytes))
                .or_insert(bytes);
        }
        if let Some(slot) = &self.full_res
            && let Some(image) = slot.image.as_ref()
        {
            let bytes = decoded_bytes(image, slot.frames);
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

    #[cfg(test)]
    pub(crate) fn retry_interrupted(&mut self) {
        self.retry_interrupted_with(None);
    }

    pub(crate) fn retry_interrupted_in_view(&mut self, clock: &Clock, bounds: [f32; 4]) {
        self.retry_interrupted_with(Some((clock, bounds)));
    }

    fn retry_interrupted_with(&mut self, view: Option<(&Clock, [f32; 4])>) {
        let mut changed = false;
        for (key, entry) in &mut self.images {
            if entry.image.is_none()
                && (entry.settled || entry.request.is_some())
                && matches!(
                    entry.media,
                    PictureSource::Attachment(_)
                        | PictureSource::Deferred(_)
                        | PictureSource::Http(_)
                )
            {
                entry.request = None;
                entry.settled = false;
                changed = true;
                if entry_in_view(entry, view) && !self.waiting.iter().any(|queued| queued == key) {
                    self.waiting.push_back(key.clone());
                }
            }
        }
        if changed {
            self.state_revision = self.state_revision.wrapping_add(1);
        }
    }

    pub(super) fn blank_pixel(&self, wake: &rune::Waker) -> Option<Image> {
        let mut slot = self.sentinel.borrow_mut();
        let image =
            slot.get_or_insert_with(|| rune_theme_codenomad::markdown::blank_pixel(wake.clone()));
        (image.is_ready() && image.error().is_none()).then(|| image.clone())
    }

    #[cfg(test)]
    pub(super) fn local_slot(
        &self,
        key: &str,
        source: &PictureSource,
        mime: &str,
    ) -> (String, Rc<()>, Rc<DrawnRect>, LocalImageState) {
        self.local_slot_for(key, source, mime, None)
    }

    pub(super) fn local_slot_for(
        &self,
        key: &str,
        source: &PictureSource,
        mime: &str,
        origin: Option<u64>,
    ) -> (String, Rc<()>, Rc<DrawnRect>, LocalImageState) {
        let key = source_key_with_origin(key, source, mime, origin);
        let entry = self.images.get(&key).filter(|entry| entry.media == *source);
        let lease = entry
            .and_then(|entry| entry.lease.upgrade())
            .unwrap_or_default();
        let drawn = {
            let mut rects = self.local_rects.borrow_mut();
            rects.retain(|_, rect| rect.strong_count() > 0);
            if let Some(existing) = rects.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                let rect = entry
                    .and_then(|entry| entry.clip_gate.as_ref().map(|(rect, _)| rect.clone()))
                    .unwrap_or_else(|| Rc::new(DrawnRect::new([0.0; 4])));
                rects.insert(key.clone(), Rc::downgrade(&rect));
                rect
            }
        };
        let ready = entry
            .and_then(|entry| entry.image.as_ref())
            .filter(|image| {
                image.is_ready()
                    && image.error().is_none()
                    && attachment::decoded_size(image).is_none_or(|[width, height]| {
                        codenomad_client::files::images::transcript_dimensions(
                            width as usize,
                            height as usize,
                        )
                    })
            })
            .cloned();
        let state = if let Some(image) = ready {
            LocalImageState::Ready(image)
        } else if entry
            .is_some_and(|entry| entry.settled || entry.image.as_ref().is_some_and(Image::is_ready))
        {
            LocalImageState::Failed
        } else {
            LocalImageState::Pending(entry.and_then(|entry| entry.last_size))
        };
        (key, lease, drawn, state)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn local_visibility(
        &mut self,
        key: &str,
        media: &PictureSource,
        mime: &str,
        child: Option<&Rc<str>>,
        lease: &Rc<()>,
        drawn: &Rc<DrawnRect>,
        clip: &ActiveClip,
        clock: &Clock,
        bounds: [f32; 4],
        visible: bool,
    ) -> bool {
        if matches!(media, PictureSource::Unavailable) {
            return false;
        }
        if visible {
            self.access_tick = self.access_tick.wrapping_add(1);
            let tick = self.access_tick;
            let entry = self.images.entry(key.into()).or_insert_with(|| Entry {
                lease: Rc::downgrade(lease),
                media: media.clone(),
                child: child.cloned(),
                mime: mime.into(),
                max_edge: None,
                visible: false,
                clip_gate: None,
                request: None,
                image: None,
                frames: 1,
                last_size: None,
                settled: false,
                last_seen: tick,
            });
            entry.lease = Rc::downgrade(lease);
            entry.visible = true;
            entry.clip_gate = Some((drawn.clone(), clip.clone()));
            let in_view = entry_in_view(entry, Some((clock, bounds)));
            if in_view {
                entry.last_seen = tick;
            }
            if in_view
                && entry.request.is_none()
                && entry.image.is_none()
                && !entry.settled
                && !self.waiting.iter().any(|queued| queued == key)
            {
                self.waiting.push_back(key.into());
                return true;
            }
            if !in_view {
                self.waiting.retain(|queued| queued != key);
                if entry.request.take().is_some() {
                    return !self.waiting.is_empty();
                }
            }
            false
        } else {
            let mut freed = false;
            if let Some(entry) = self.images.get_mut(key) {
                entry.visible = false;
                freed = entry.request.take().is_some();
                self.waiting.retain(|queued| queued != key);
                if self.hover.as_ref().is_some_and(|(anchor, _)| anchor == key) {
                    self.hover = None;
                    self.drop_unused_full_res();
                }
            }
            freed && !self.waiting.is_empty()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_local_clip(
        &mut self,
        key: &str,
        media: &PictureSource,
        mime: &str,
        child: Option<&Rc<str>>,
        lease: &Rc<()>,
        drawn: &Rc<DrawnRect>,
        clip: &ActiveClip,
        clock: &Clock,
        bounds: [f32; 4],
    ) -> bool {
        if matches!(media, PictureSource::Unavailable) {
            return false;
        }
        self.access_tick = self.access_tick.wrapping_add(1);
        let tick = self.access_tick;
        let entry = self.images.entry(key.into()).or_insert_with(|| Entry {
            lease: Rc::downgrade(lease),
            media: media.clone(),
            child: child.cloned(),
            mime: mime.into(),
            max_edge: None,
            visible: true,
            clip_gate: None,
            request: None,
            image: None,
            frames: 1,
            last_size: None,
            settled: false,
            last_seen: tick,
        });
        entry.lease = Rc::downgrade(lease);
        entry.clip_gate = Some((drawn.clone(), clip.clone()));
        let in_view = entry_in_view(entry, Some((clock, bounds)));
        if in_view {
            entry.last_seen = tick;
        }
        if in_view
            && entry.request.is_none()
            && entry.image.is_none()
            && !entry.settled
            && !self.waiting.iter().any(|queued| queued == key)
        {
            self.waiting.push_back(key.into());
            return true;
        }
        if !in_view {
            self.waiting.retain(|queued| queued != key);
            if entry.request.take().is_some() {
                return !self.waiting.is_empty();
            }
        }
        false
    }

    #[cfg(test)]
    pub(super) fn local_visible_or_queued_for(
        &self,
        key: &str,
        source: &PictureSource,
        mime: &str,
        origin: Option<u64>,
        clock: &Clock,
        bounds: [f32; 4],
    ) -> bool {
        let key = source_key_with_origin(key, source, mime, origin);
        self.waiting.iter().any(|queued| queued == &key)
            || self.images.get(&key).is_some_and(|entry| {
                entry.request.is_some() || entry_in_view(entry, Some((clock, bounds)))
            })
    }

    fn visibility(
        &mut self,
        key: &str,
        media: &PictureSource,
        mime: &str,
        child: Option<&Rc<str>>,
        lease: &Rc<()>,
        visible: bool,
    ) -> bool {
        self.visibility_with_scale(key, media, mime, child, lease, visible, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn visibility_with_scale(
        &mut self,
        key: &str,
        media: &PictureSource,
        mime: &str,
        child: Option<&Rc<str>>,
        lease: &Rc<()>,
        visible: bool,
        max_edge: Option<f32>,
    ) -> bool {
        if matches!(media, PictureSource::Unavailable) {
            return false;
        }
        if visible {
            self.access_tick = self.access_tick.wrapping_add(1);
            let tick = self.access_tick;
            let entry = self.images.entry(key.into()).or_insert_with(|| Entry {
                lease: Rc::downgrade(lease),
                media: media.clone(),
                child: child.cloned(),
                mime: mime.into(),
                max_edge,
                visible: false,
                clip_gate: None,
                request: None,
                image: None,
                frames: 1,
                last_size: None,
                settled: false,
                last_seen: tick,
            });
            entry.lease = Rc::downgrade(lease);
            entry.last_seen = tick;
            if !entry.visible && entry.request.is_none() && entry.image.is_none() && !entry.settled
            {
                self.waiting.push_back(key.into());
            }
            entry.visible = true;
            true
        } else if let Some(entry) = self.images.get_mut(key) {
            // Keep the acquired height and image until the card actually unmounts.
            entry.visible = false;
            let freed = entry.request.take().is_some();
            self.waiting.retain(|queued| queued != key);
            if self.hover.as_ref().is_some_and(|(anchor, _)| anchor == key) {
                self.hover = None;
                self.drop_unused_full_res();
            }
            freed && !self.waiting.is_empty()
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn poll(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
    ) -> bool {
        self.poll_with(reads, wake, None)
    }

    pub(crate) fn poll_in_view(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        clock: &Clock,
        bounds: [f32; 4],
    ) -> bool {
        self.poll_with(reads, wake, Some((clock, bounds)))
    }

    fn poll_with(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        view: Option<(&Clock, [f32; 4])>,
    ) -> bool {
        self.images
            .retain(|_, entry| entry.lease.strong_count() > 0);
        if self
            .hover
            .as_ref()
            .is_some_and(|(anchor, _)| !self.images.contains_key(anchor))
        {
            self.hover = None;
        }
        self.waiting.retain(|key| {
            self.images
                .get(key)
                .is_some_and(|entry| entry_in_view(entry, view))
        });
        for (key, entry) in &self.images {
            if entry.clip_gate.is_some()
                && !entry.settled
                && entry.request.is_none()
                && entry.image.is_none()
                && entry_in_view(entry, view)
                && !self.waiting.iter().any(|queued| queued == key)
            {
                self.waiting.push_back(key.clone());
            }
        }
        let mut changed = false;
        self.access_tick = self.access_tick.wrapping_add(1);
        let tick = self.access_tick;
        for entry in self.images.values_mut() {
            if entry_in_view(entry, view) {
                entry.last_seen = tick;
            } else if entry.request.is_some() {
                entry.request = None;
            }
            if let Some(bytes) = entry
                .request
                .as_ref()
                .and_then(|(_, result)| result.try_recv().ok())
            {
                entry.request = None;
                let (image, frames, settled) = match entry.max_edge {
                    Some(max_edge) => decode_scaled(&mut self.cache, wake, bytes, max_edge),
                    None => decode_full_res(&mut self.cache, wake, bytes),
                };
                entry.frames = frames;
                entry.settled = settled;
                entry.image = image;
                changed = true;
            }
            if !entry.settled && entry.image.as_ref().is_some_and(Image::is_ready) {
                let decoded = entry.image.as_ref().and_then(attachment::decoded_size);
                if decoded.is_some_and(|[width, height]| {
                    !codenomad_client::files::images::transcript_dimensions(
                        width as usize,
                        height as usize,
                    ) || (entry.frames > 1
                        && decoded_bytes_for(width, height, entry.frames) > DECODED_BUDGET)
                }) {
                    entry.image = None;
                    entry.last_size = None;
                } else if let Some(size) = decoded {
                    entry.last_size = Some(size);
                }
                entry.settled = true;
                changed = true;
            }
        }
        if self.poll_full_res(reads, wake) {
            changed = true;
        }
        if self.evict_offscreen_decoded(view, DECODED_BUDGET) {
            changed = true;
        }
        let running = self
            .images
            .values()
            .filter(|entry| {
                entry.request.is_some()
                    || entry.image.as_ref().is_some_and(|image| !image.is_ready())
            })
            .count();
        let mut remaining = CONCURRENT.saturating_sub(running);
        while remaining > 0
            && let Some(key) = self.waiting.pop_front()
        {
            let Some(entry) = self.images.get_mut(&key).filter(|entry| {
                entry_in_view(entry, view)
                    && !entry.settled
                    && entry.request.is_none()
                    && entry.image.is_none()
            }) else {
                continue;
            };
            remaining -= 1;
            entry.request = Some(spawn_picture_fetch(
                entry.media.clone(),
                entry.mime.clone(),
                entry.child.as_ref(),
                self.backend.clone(),
                reads.clone(),
                wake.clone(),
            ));
        }
        if changed {
            self.state_revision = self.state_revision.wrapping_add(1);
        }
        changed
    }

    fn evict_offscreen_decoded(&mut self, view: Option<(&Clock, [f32; 4])>, budget: usize) -> bool {
        let preview_key = self
            .preview
            .as_ref()
            .and_then(|(anchor, _, _)| anchor.strip_suffix("-enlarge"));
        let hover_key = self.hover.as_ref().map(|(anchor, _)| anchor.as_str());
        let mut bytes_by_id = HashMap::new();
        let mut protected_ids = HashSet::new();
        let mut offscreen_by_id: HashMap<_, (u64, Vec<String>)> = HashMap::new();
        for (key, entry) in &self.images {
            let Some(image) = entry.image.as_ref() else {
                continue;
            };
            let id = image.id();
            let bytes = decoded_bytes(image, entry.frames);
            if bytes > 0 {
                let slot = bytes_by_id.entry(id).or_insert(0usize);
                *slot = (*slot).max(bytes);
            }
            if entry_in_view(entry, view)
                || preview_key == Some(key.as_str())
                || hover_key == Some(key.as_str())
            {
                protected_ids.insert(id);
            } else {
                offscreen_by_id
                    .entry(id)
                    .and_modify(|(last_seen, keys)| {
                        *last_seen = (*last_seen).max(entry.last_seen);
                        keys.push(key.clone());
                    })
                    .or_insert_with(|| (entry.last_seen, vec![key.clone()]));
            }
        }
        if let Some((_, _, image)) = &self.preview {
            let id = image.id();
            protected_ids.insert(id);
            let bytes = decoded_bytes(image, 1);
            if bytes > 0 {
                let slot = bytes_by_id.entry(id).or_insert(0usize);
                *slot = (*slot).max(bytes);
            }
        }
        if let Some(slot) = &self.full_res
            && let Some(image) = slot.image.as_ref()
        {
            let id = image.id();
            protected_ids.insert(id);
            let bytes = decoded_bytes(image, slot.frames);
            if bytes > 0 {
                let entry_bytes = bytes_by_id.entry(id).or_insert(0usize);
                *entry_bytes = (*entry_bytes).max(bytes);
            }
        }
        let mut total = bytes_by_id
            .values()
            .copied()
            .fold(0usize, usize::saturating_add);
        if total <= budget {
            return false;
        }
        let mut candidates: Vec<(u64, _, usize, Vec<String>)> = offscreen_by_id
            .into_iter()
            .filter_map(|(id, (last_seen, keys))| {
                if protected_ids.contains(&id) {
                    return None;
                }
                let bytes = bytes_by_id.get(&id).copied().filter(|&bytes| bytes > 0)?;
                Some((last_seen, id, bytes, keys))
            })
            .collect();
        candidates.sort_by_key(|(last_seen, id, _, _)| (*last_seen, *id));
        let mut evicted = false;
        for (_, _, bytes, keys) in candidates {
            if total <= budget {
                break;
            }
            for key in keys {
                if let Some(entry) = self.images.get_mut(&key) {
                    if let Some(size) = entry.image.as_ref().and_then(attachment::decoded_size) {
                        entry.last_size = Some(size);
                    }
                    entry.image = None;
                    entry.settled = false;
                    evicted = true;
                }
            }
            total = total.saturating_sub(bytes);
        }
        evicted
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

#[cfg(test)]
mod tests;
