use super::{
    CONCURRENT, Pictures,
    budget::{
        DECODED_BUDGET, animated_within_budget, decoded_bytes, encoded_frame_count, picture_cache,
        picture_limits,
    },
    entry_in_view,
    gallery::{AuthorityStamp, PreviewItem, PreviewSession, validate_decoded},
};
use crate::{State, backend::Backend, chat::tools::duration::Clock, content::PictureSource};
use codenomad_client::{Receiver, Sender, bounded};
use rune::{Image, ImageCache};
use rune_theme_codenomad::attachment;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

fn run_preview_pass(s: &mut State, include_gallery_poll: bool) -> bool {
    if !super::view::presentation_active(s) {
        return s.transcript_display.pictures.dismiss_overlays();
    }
    let view = Some((
        &s.transcript_display.tool_clock,
        s.tool_diff_preferences.history_bounds.get(),
    ));
    if !s.transcript_display.pictures.preview_open() {
        return include_gallery_poll
            && s.transcript_display.pictures.poll_with(
                &s.reads,
                &s.wake,
                view,
                AuthorityStamp::default(),
                &|_| true,
                &mut |_| true,
            );
    }
    let rows = s.transcript_display.messages.visible(&s.messages);
    let queue = s.transcript_display.queue.items();
    let children = &*s.transcript_display.children;
    let history_detached = s.history_detached;
    let stamp = AuthorityStamp::from_rows(
        s.revision,
        rows.len(),
        children.generation(),
        s.transcript_display.queue.content_revision(),
        history_detached,
    );
    let epochs_ok = |origin: &super::gallery::PreviewOrigin| origin.epochs_current(children);
    let mut verify = |item: &PreviewItem| {
        super::view::item_authorized(rows, queue, history_detached, children, item)
    };
    let reconciled =
        s.transcript_display
            .pictures
            .reconcile_current(stamp, &epochs_ok, &mut verify);
    if include_gallery_poll {
        reconciled
            | s.transcript_display.pictures.poll_with(
                &s.reads,
                &s.wake,
                view,
                stamp,
                &epochs_ok,
                &mut verify,
            )
    } else if s
        .transcript_display
        .pictures
        .preview
        .as_ref()
        .and_then(|preview| preview.pending.as_ref())
        .is_some_and(|pending| pending.verified_stamp != stamp || !epochs_ok(&pending.item.origin))
    {
        reconciled
            | s.transcript_display.pictures.poll_preview_pending(
                &s.reads,
                &s.wake,
                view,
                stamp,
                &epochs_ok,
                &mut verify,
            )
    } else {
        reconciled
    }
}

pub(crate) fn reconcile_preview(s: &mut State) -> bool {
    run_preview_pass(s, false)
}

pub(in crate::chat) fn poll_in_view(s: &mut State) -> bool {
    let changed = run_preview_pass(s, true);
    for slot in s.transcript_display.pictures.take_unusable() {
        s.session_snapshots.forget_size(slot);
    }
    changed
}

pub(super) fn decode_full_res(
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

pub(super) fn spawn_picture_fetch(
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

impl Pictures {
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

    /// [`Self::poll_with`] for a view that no transcript rows own.
    pub(crate) fn poll(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
    ) -> bool {
        self.poll_with(
            reads,
            wake,
            None,
            AuthorityStamp::default(),
            &|_| true,
            &mut |_| true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn poll_with(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        view: Option<(&Clock, [f32; 4])>,
        stamp: AuthorityStamp,
        epochs_ok: &impl Fn(&super::gallery::PreviewOrigin) -> bool,
        verify_item: &mut impl FnMut(&PreviewItem) -> bool,
    ) -> bool {
        self.images
            .retain(|_, entry| entry.lease.strong_count() > 0);
        if self
            .hover
            .as_ref()
            .is_some_and(|hover| !self.images.contains_key(&hover.key))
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
        for (key, entry) in &mut self.images {
            if entry_in_view(entry, view) {
                entry.last_seen = tick;
            } else if entry.request.is_some() {
                entry.request = None;
            }
            let mut settled_now = false;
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
                settled_now = settled;
                changed = true;
            }
            if !entry.settled && entry.image.as_ref().is_some_and(Image::is_ready) {
                let decoded = entry.image.as_ref().and_then(attachment::decoded_size);
                if entry
                    .image
                    .as_ref()
                    .is_some_and(|image| !validate_decoded(image, entry.frames))
                {
                    entry.image = None;
                    entry.last_size = None;
                } else if let Some(size) = decoded {
                    entry.last_size = Some(size);
                    // The entry goes with its element: the size stays.
                    self.sizes.note(key, Some(size));
                }
                entry.settled = true;
                settled_now = true;
                changed = true;
            }
            if settled_now
                && entry
                    .image
                    .as_ref()
                    .is_none_or(|image| image.error().is_some())
            {
                entry.last_size = None;
                self.unusable.push(self.sizes.forget(key));
            }
        }
        if self.poll_preview_pending(reads, wake, view, stamp, epochs_ok, verify_item) {
            changed = true;
        }
        if self.poll_full_res(reads, wake, stamp, epochs_ok, verify_item) {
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
        let pending_key = self
            .preview
            .as_ref()
            .and_then(|preview| preview.pending.as_ref())
            .filter(|pending| pending.fetch.in_flight())
            .map(|pending| pending.item.key.clone());
        let mut deferred = Vec::new();
        let mut remaining = CONCURRENT.saturating_sub(running);
        while remaining > 0
            && let Some(key) = self.waiting.pop_front()
        {
            if pending_key.as_deref() == Some(key.as_str()) {
                deferred.push(key);
                continue;
            }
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
        for key in deferred.into_iter().rev() {
            self.waiting.push_front(key);
        }
        if changed {
            self.state_revision = self.state_revision.wrapping_add(1);
        }
        changed
    }

    pub(super) fn evict_offscreen_decoded(
        &mut self,
        view: Option<(&Clock, [f32; 4])>,
        budget: usize,
    ) -> bool {
        let preview_key = self.preview.as_ref().map(PreviewSession::current_key);
        let hover_key = self.hover.as_ref().map(|hover| hover.key.as_str());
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
        if let Some(preview) = &self.preview {
            let id = preview.image.id();
            protected_ids.insert(id);
            let bytes = decoded_bytes(&preview.image, preview.frames);
            if bytes > 0 {
                let slot = bytes_by_id.entry(id).or_insert(0usize);
                *slot = (*slot).max(bytes);
            }
            if let Some(pending) = &preview.pending
                && let Some(image) = pending.fetch.image.as_ref()
            {
                let id = image.id();
                protected_ids.insert(id);
                let bytes = decoded_bytes(image, pending.fetch.frames);
                if bytes > 0 {
                    let slot = bytes_by_id.entry(id).or_insert(0usize);
                    *slot = (*slot).max(bytes);
                }
            }
        }
        if let Some(slot) = &self.full_res
            && let Some(image) = slot.fetch.image.as_ref()
        {
            let id = image.id();
            protected_ids.insert(id);
            let bytes = decoded_bytes(image, slot.fetch.frames);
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

    /// Evicts off-screen decoded images on rest or OS memory pressure while keeping visible,
    /// preview, hover, and full-res images intact and preserving `last_size` placeholder bounds.
    pub(in crate::chat) fn trim_offscreen_decoded(
        &mut self,
        view: Option<(&Clock, [f32; 4])>,
    ) -> bool {
        let evicted = self.evict_offscreen_decoded(view, 0);
        if evicted {
            self.state_revision = self.state_revision.wrapping_add(1);
        }
        evicted
    }
}
