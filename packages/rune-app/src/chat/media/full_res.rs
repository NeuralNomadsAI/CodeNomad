use super::{
    Entry, FullResLoad, Pictures,
    budget::{DECODED_BUDGET, decoded_bytes_for},
    poll::{decode_full_res, spawn_picture_fetch},
};
use rune::Image;
use rune_theme_codenomad::attachment;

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

impl Pictures {
    pub(crate) fn preview_open(&self) -> bool {
        self.preview.is_some()
    }

    pub(crate) fn poll_zoom(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        self.preview.is_some() && self.zoom.poll(now, tx)
    }

    pub(super) fn enlarge(&mut self, lookup: &str, anchor: &str, name: &str) -> bool {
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
    pub(crate) fn fixture_preview(&mut self, open: bool) {
        self.preview = open.then(|| {
            let wake: rune::Waker = std::sync::Arc::new(|| {});
            let image = self
                .cache
                .get_or_insert_with(|| super::budget::picture_cache(&wake))
                .load(Vec::new());
            ("preview".into(), "image.png".into(), image)
        });
    }
}
