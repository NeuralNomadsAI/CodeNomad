use super::{
    Entry, FullResLoad, Pictures,
    gallery::{
        ChildOwnerCheck, FetchPoll, PendingPreviewLoad, PictureFetch, PreviewItem, PreviewSession,
        is_valid_ready_image,
    },
};
use crate::content::PictureSource;
use rune::Image;
use rune_theme_codenomad::attachment;
use std::collections::HashMap;

pub(super) enum StepOutcome {
    Unchanged,
    Switched { wake: bool },
    Pending,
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

fn ready_preview_image(
    full_res: Option<&FullResLoad>,
    images: &HashMap<String, Entry>,
    key: &str,
    media: &PictureSource,
) -> Option<(Image, usize, bool)> {
    if let Some(slot) = full_res
        && slot.key == key
        && slot.media == *media
        && let Some(image) = slot.fetch.image.as_ref()
        && is_valid_ready_image(image)
    {
        return Some((image.clone(), slot.fetch.frames, true));
    }
    let entry = images.get(key).filter(|entry| entry.media == *media)?;
    let image = entry
        .image
        .as_ref()
        .filter(|image| is_valid_ready_image(image))?;
    Some((image.clone(), entry.frames, false))
}

impl Pictures {
    pub(crate) fn preview_open(&self) -> bool {
        self.preview.is_some()
    }

    pub(crate) fn poll_zoom(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        self.preview.is_some() && self.zoom.poll(now, tx)
    }

    #[cfg(test)]
    pub(super) fn enlarge(&mut self, lookup: &str, anchor: &str, name: &str) -> bool {
        let Some(entry) = self.images.get(lookup) else {
            self.drop_unused_full_res();
            return false;
        };
        let item = PreviewItem::new(
            lookup.to_owned(),
            name.to_owned(),
            entry.media.clone(),
            entry.mime.clone(),
            entry.child.clone(),
            None,
        );
        self.enlarge_items(vec![item], 0, anchor, 0)
    }

    pub(super) fn enlarge_items(
        &mut self,
        items: Vec<PreviewItem>,
        current: usize,
        anchor: &str,
        revision: u64,
    ) -> bool {
        self.hover = None;
        let Some(item) = items.get(current) else {
            self.drop_unused_full_res();
            return false;
        };
        let Some((image, frames, from_full_res)) =
            ready_preview_image(self.full_res.as_ref(), &self.images, &item.key, &item.media)
        else {
            self.drop_unused_full_res();
            return false;
        };
        let lookup = item.key.clone();
        self.zoom.reset();
        let generation = self
            .preview
            .as_ref()
            .map_or(0, |preview| preview.generation)
            .wrapping_add(1);
        self.preview = Some(PreviewSession {
            return_focus: anchor.to_owned(),
            items,
            current,
            image,
            frames,
            pending: None,
            generation,
            verified_revision: revision,
        });
        let wake = if from_full_res {
            false
        } else {
            self.ensure_full_res(&lookup)
        };
        self.drop_unused_full_res();
        wake
    }

    pub(super) fn reconcile_current_child(
        &mut self,
        revision: u64,
        epochs_ok: impl FnOnce(&ChildOwnerCheck) -> bool,
        verify_item: &mut impl FnMut(&PreviewItem) -> bool,
    ) -> bool {
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let Some(item) = preview.items.get(preview.current) else {
            return false;
        };
        let Some(check) = item.child_owner.as_ref() else {
            return false;
        };
        if !epochs_ok(check) {
            self.close_preview();
            return true;
        }
        if preview.verified_revision == revision {
            return false;
        }
        if verify_item(item) {
            preview.verified_revision = revision;
            false
        } else {
            self.close_preview();
            true
        }
    }

    pub(super) fn step_preview(
        &mut self,
        dir: isize,
        revision: u64,
        verify_item: &mut impl FnMut(&PreviewItem) -> bool,
    ) -> StepOutcome {
        let Some(preview) = self.preview.as_mut() else {
            return StepOutcome::Unchanged;
        };
        let mut origin = preview
            .pending
            .as_ref()
            .map_or(preview.current, |pending| pending.target_index);
        while let Some(idx) = preview.next_candidate_index(origin, dir) {
            if idx == preview.current {
                preview.generation = preview.generation.wrapping_add(1);
                preview.pending = None;
                return StepOutcome::Unchanged;
            }
            if !verify_item(&preview.items[idx]) {
                preview.items[idx].unavailable = true;
                origin = idx;
                continue;
            }
            let ready = {
                let item = &preview.items[idx];
                ready_preview_image(self.full_res.as_ref(), &self.images, &item.key, &item.media)
            };
            if let Some((image, frames, from_full_res)) = ready {
                let lookup = preview.items[idx].key.clone();
                preview.promote(idx, image, frames, revision, &mut self.zoom);
                let wake = if from_full_res {
                    false
                } else {
                    self.ensure_full_res(&lookup)
                };
                self.drop_unused_full_res();
                return StepOutcome::Switched { wake };
            }
            let settled_unavailable = {
                let item = &preview.items[idx];
                self.images
                    .get(&item.key)
                    .filter(|entry| entry.media == item.media)
                    .is_some_and(|entry| entry.settled)
            };
            if settled_unavailable {
                preview.items[idx].unavailable = true;
                origin = idx;
                continue;
            }
            preview.generation = preview.generation.wrapping_add(1);
            let generation = preview.generation;
            let target = preview.items[idx].clone();
            preview.pending = Some(PendingPreviewLoad::new(generation, idx, dir, target));
            return StepOutcome::Pending;
        }
        if preview
            .pending
            .as_ref()
            .is_some_and(|pending| pending.direction != dir)
        {
            preview.generation = preview.generation.wrapping_add(1);
            preview.pending = None;
        }
        StepOutcome::Unchanged
    }

    fn advance_after_failure(
        preview: &mut PreviewSession,
        failed_index: usize,
        dir: isize,
        verify_item: &mut impl FnMut(&PreviewItem) -> bool,
    ) -> bool {
        let mut origin = failed_index;
        while let Some(next) = preview.next_candidate_index(origin, dir) {
            if next == preview.current {
                return false;
            }
            if !verify_item(&preview.items[next]) {
                preview.items[next].unavailable = true;
                origin = next;
                continue;
            }
            preview.generation = preview.generation.wrapping_add(1);
            let generation = preview.generation;
            let item = preview.items[next].clone();
            preview.pending = Some(PendingPreviewLoad::new(generation, next, dir, item));
            return true;
        }
        false
    }

    fn fail_pending_and_advance(
        preview: &mut PreviewSession,
        verify_item: &mut impl FnMut(&PreviewItem) -> bool,
    ) -> bool {
        let Some(pending) = preview.pending.take() else {
            return false;
        };
        let failed_index = pending.target_index;
        let dir = pending.direction;
        if let Some(slot) = preview.items.get_mut(failed_index) {
            slot.unavailable = true;
        }
        Self::advance_after_failure(preview, failed_index, dir, verify_item)
    }

    pub(super) fn poll_preview_pending(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        view: Option<(&crate::chat::tools::duration::Clock, [f32; 4])>,
        revision: u64,
        verify_item: &mut impl FnMut(&PreviewItem) -> bool,
    ) -> bool {
        let mut changed = false;
        let mut ensure_upgrade: Option<String> = None;
        let mut drop_unused = false;
        if let Some(preview) = self.preview.as_mut() {
            loop {
                let Some(pending) = preview.pending.as_mut() else {
                    break;
                };
                if pending.generation != preview.generation {
                    preview.pending = None;
                    changed = true;
                    break;
                }
                if !verify_item(&pending.item) {
                    changed = true;
                    if !Self::fail_pending_and_advance(preview, verify_item) {
                        break;
                    }
                    continue;
                }
                if let Some((image, frames, from_full_res)) = ready_preview_image(
                    self.full_res.as_ref(),
                    &self.images,
                    &pending.item.key,
                    &pending.item.media,
                ) {
                    let target_index = pending.target_index;
                    let key = pending.item.key.clone();
                    preview.promote(target_index, image, frames, revision, &mut self.zoom);
                    if !from_full_res {
                        ensure_upgrade = Some(key);
                    }
                    drop_unused = true;
                    changed = true;
                    break;
                }
                let full_res_in_flight = self.full_res.as_ref().is_some_and(|slot| {
                    slot.key == pending.item.key
                        && slot.media == pending.item.media
                        && slot.fetch.in_flight()
                });
                if full_res_in_flight {
                    break;
                }
                let entry_state = self
                    .images
                    .get(&pending.item.key)
                    .filter(|entry| entry.media == pending.item.media)
                    .map(|entry| {
                        (
                            entry.settled,
                            super::entry_in_view(entry, view)
                                && (entry.request.is_some()
                                    || entry.image.as_ref().is_some_and(|img| !img.is_ready())),
                        )
                    });
                if let Some((true, _)) = entry_state {
                    changed = true;
                    if !Self::fail_pending_and_advance(preview, verify_item) {
                        break;
                    }
                    continue;
                }
                if let Some((false, true)) = entry_state {
                    break;
                }
                match pending.fetch.poll(
                    &pending.item.media,
                    &pending.item.mime,
                    pending.item.child.as_ref(),
                    &self.backend,
                    &mut self.cache,
                    reads,
                    wake,
                ) {
                    FetchPoll::Idle => break,
                    FetchPoll::Progressed => {
                        changed = true;
                        break;
                    }
                    FetchPoll::Ready(image, frames) => {
                        let target_index = pending.target_index;
                        preview.promote(target_index, image, frames, revision, &mut self.zoom);
                        drop_unused = true;
                        changed = true;
                        break;
                    }
                    FetchPoll::Failed => {
                        changed = true;
                        if !Self::fail_pending_and_advance(preview, verify_item) {
                            break;
                        }
                        continue;
                    }
                }
            }
        }
        if let Some(key) = ensure_upgrade {
            self.ensure_full_res(&key);
        }
        if drop_unused {
            self.drop_unused_full_res();
        }
        changed
    }

    pub(super) fn close_preview(&mut self) {
        self.preview = None;
        self.drop_unused_full_res();
    }

    pub(super) fn ensure_full_res(&mut self, key: &str) -> bool {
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
            return slot.fetch.waiting_to_start();
        }
        self.full_res = Some(FullResLoad {
            key: key.to_owned(),
            media: entry.media.clone(),
            child: entry.child.clone(),
            mime: entry.mime.clone(),
            fetch: PictureFetch::default(),
        });
        true
    }

    pub(super) fn drop_unused_full_res(&mut self) {
        let preview_key = self.preview.as_ref().map(PreviewSession::current_key);
        let hover_key = self.hover.as_ref().map(|(anchor, _)| anchor.as_str());
        if let Some(slot) = self.full_res.as_ref()
            && preview_key != Some(slot.key.as_str())
            && hover_key != Some(slot.key.as_str())
        {
            self.full_res = None;
        }
    }

    pub(super) fn poll_full_res(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
    ) -> bool {
        self.drop_unused_full_res();
        let Some(slot) = self.full_res.as_mut() else {
            return false;
        };
        let (changed, upgrade_preview) = match slot.fetch.poll(
            &slot.media,
            &slot.mime,
            slot.child.as_ref(),
            &self.backend,
            &mut self.cache,
            reads,
            wake,
        ) {
            FetchPoll::Idle => (false, None),
            FetchPoll::Progressed | FetchPoll::Failed => (true, None),
            FetchPoll::Ready(image, frames) => (true, Some((slot.key.clone(), image, frames))),
        };
        let mut changed = changed;
        if let Some((key, image, frames)) = upgrade_preview
            && let Some(preview) = self.preview.as_mut()
            && preview.pending.is_none()
            && preview.current_key() == key.as_str()
            && preview.image.id() != image.id()
        {
            preview.image = image;
            preview.frames = frames;
            self.zoom.reset();
            changed = true;
        }
        changed
    }

    #[cfg(test)]
    pub(crate) fn fixture_preview(&mut self, open: bool) {
        self.preview = open.then(|| {
            let wake: rune::Waker = std::sync::Arc::new(|| {});
            let image = self
                .cache
                .get_or_insert_with(|| super::budget::picture_cache(&wake))
                .load(Vec::new());
            PreviewSession::single(
                "preview".into(),
                "preview".into(),
                "image.png".into(),
                PictureSource::Unavailable,
                "image/png".into(),
                image,
            )
        });
    }
}
