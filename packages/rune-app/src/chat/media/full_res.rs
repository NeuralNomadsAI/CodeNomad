use super::{
    Entry, FullResLoad, Pictures,
    gallery::{
        PendingPreviewLoad, PreviewItem, PreviewSession, is_valid_ready_image, validate_decoded,
    },
    poll::{decode_full_res, spawn_picture_fetch},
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
        && let Some(image) = slot.image.as_ref()
        && is_valid_ready_image(image)
    {
        return Some((image.clone(), slot.frames, true));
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
        self.enlarge_items(vec![item], 0, anchor)
    }

    pub(super) fn enlarge_items(
        &mut self,
        items: Vec<PreviewItem>,
        current: usize,
        anchor: &str,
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
        });
        let wake = if from_full_res {
            false
        } else {
            self.ensure_full_res(&lookup)
        };
        self.drop_unused_full_res();
        wake
    }

    pub(super) fn step_preview(&mut self, dir: isize) -> StepOutcome {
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
            let ready = {
                let item = &preview.items[idx];
                ready_preview_image(self.full_res.as_ref(), &self.images, &item.key, &item.media)
            };
            if let Some((image, frames, from_full_res)) = ready {
                let lookup = preview.items[idx].key.clone();
                preview.generation = preview.generation.wrapping_add(1);
                preview.pending = None;
                preview.current = idx;
                preview.image = image;
                preview.frames = frames;
                self.zoom.reset();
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
        StepOutcome::Unchanged
    }

    pub(super) fn invalidate_preview_items(&mut self, invalid: &[usize]) -> bool {
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let mut changed = false;
        for &idx in invalid {
            if let Some(item) = preview.items.get_mut(idx)
                && !item.unavailable
            {
                item.unavailable = true;
                changed = true;
            }
        }
        if invalid.contains(&preview.current) {
            self.close_preview();
            return true;
        }
        if let Some(pending) = preview.pending.as_ref()
            && invalid.contains(&pending.target_index)
        {
            let failed = pending.target_index;
            let dir = pending.direction;
            preview.pending = None;
            Self::queue_next_pending(preview, failed, dir);
            changed = true;
        }
        changed
    }

    fn queue_next_pending(preview: &mut PreviewSession, failed_index: usize, dir: isize) -> bool {
        let Some(next) = preview.next_candidate_index(failed_index, dir) else {
            return false;
        };
        if next == preview.current {
            return false;
        }
        preview.generation = preview.generation.wrapping_add(1);
        let generation = preview.generation;
        let item = preview.items[next].clone();
        preview.pending = Some(PendingPreviewLoad::new(generation, next, dir, item));
        true
    }

    pub(super) fn poll_preview_pending(
        &mut self,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        view: Option<(&crate::chat::tools::duration::Clock, [f32; 4])>,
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
                if let Some((image, frames, from_full_res)) = ready_preview_image(
                    self.full_res.as_ref(),
                    &self.images,
                    &pending.item.key,
                    &pending.item.media,
                ) {
                    let target_index = pending.target_index;
                    let key = pending.item.key.clone();
                    preview.pending = None;
                    preview.current = target_index;
                    preview.image = image;
                    preview.frames = frames;
                    self.zoom.reset();
                    if !from_full_res {
                        ensure_upgrade = Some(key);
                    }
                    drop_unused = true;
                    changed = true;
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
                    let failed_index = pending.target_index;
                    let dir = pending.direction;
                    preview.pending = None;
                    if let Some(slot) = preview.items.get_mut(failed_index) {
                        slot.unavailable = true;
                    }
                    changed = true;
                    if !Self::queue_next_pending(preview, failed_index, dir) {
                        break;
                    }
                    continue;
                }
                if let Some((false, true)) = entry_state {
                    break;
                }
                if let Some(bytes) = pending
                    .request
                    .as_ref()
                    .and_then(|(_, result)| result.try_recv().ok())
                {
                    pending.request = None;
                    let (image, frames, settled) = decode_full_res(&mut self.cache, wake, bytes);
                    pending.image = image;
                    pending.frames = frames;
                    pending.settled = settled;
                    changed = true;
                }
                if !pending.settled && pending.image.as_ref().is_some_and(Image::is_ready) {
                    let ok = pending.image.as_ref().is_some_and(|img| {
                        is_valid_ready_image(img) && validate_decoded(img, pending.frames)
                    });
                    if ok && let Some(image) = pending.image.clone() {
                        let target_index = pending.target_index;
                        let frames = pending.frames;
                        preview.pending = None;
                        preview.current = target_index;
                        preview.image = image;
                        preview.frames = frames;
                        self.zoom.reset();
                        drop_unused = true;
                        changed = true;
                        break;
                    }
                    pending.image = None;
                    pending.settled = true;
                    changed = true;
                }
                if pending.settled {
                    let failed_index = pending.target_index;
                    let dir = pending.direction;
                    preview.pending = None;
                    if let Some(slot) = preview.items.get_mut(failed_index) {
                        slot.unavailable = true;
                    }
                    changed = true;
                    if !Self::queue_next_pending(preview, failed_index, dir) {
                        break;
                    }
                    continue;
                }
                if pending.request.is_none() && pending.image.is_none() {
                    pending.request = Some(spawn_picture_fetch(
                        pending.item.media.clone(),
                        pending.item.mime.clone(),
                        pending.item.child.as_ref(),
                        self.backend.clone(),
                        reads.clone(),
                        wake.clone(),
                    ));
                }
                break;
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
            if slot
                .image
                .as_ref()
                .is_some_and(|image| !validate_decoded(image, slot.frames))
            {
                slot.image = None;
            } else if let Some(image) = slot
                .image
                .as_ref()
                .filter(|image| is_valid_ready_image(image))
                .cloned()
            {
                upgrade_preview = Some((slot.key.clone(), image, slot.frames));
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
