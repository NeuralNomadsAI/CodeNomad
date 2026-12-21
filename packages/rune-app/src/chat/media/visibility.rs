use super::{Entry, LocalImageState, Pictures, entry_in_view, source_key_with_origin};
use crate::{
    chat::tools::duration::{ActiveClip, Clock},
    content::PictureSource,
};
use rune::Image;
use rune_theme_codenomad::{attachment, layout::DrawnRect};
use std::rc::{Rc, Weak};

impl Pictures {
    pub(in crate::chat) fn local_images_stamp(&self) -> (u64, bool, usize) {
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

    pub(in crate::chat) fn blank_pixel(&self, wake: &rune::Waker) -> Option<Image> {
        let mut slot = self.sentinel.borrow_mut();
        let image =
            slot.get_or_insert_with(|| rune_theme_codenomad::markdown::blank_pixel(wake.clone()));
        (image.is_ready() && image.error().is_none()).then(|| image.clone())
    }

    #[cfg(test)]
    pub(in crate::chat) fn local_slot(
        &self,
        key: &str,
        source: &PictureSource,
        mime: &str,
    ) -> (String, Rc<()>, Rc<DrawnRect>, LocalImageState) {
        self.local_slot_for(key, source, mime, None)
    }

    pub(in crate::chat) fn local_slot_for(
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
    pub(in crate::chat) fn local_visibility(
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
        if matches!(media, PictureSource::Unavailable) || (visible && !self.can_observe(media)) {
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
                if self.hover.as_ref().is_some_and(|hover| hover.key == key) {
                    self.hover = None;
                    self.drop_unused_full_res();
                }
            }
            freed && !self.waiting.is_empty()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::chat) fn refresh_local_clip(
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
        if !self.can_observe(media) {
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
    pub(in crate::chat) fn local_visible_or_queued_for(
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

    pub(super) fn visibility(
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
    pub(super) fn visibility_with_scale(
        &mut self,
        key: &str,
        media: &PictureSource,
        mime: &str,
        child: Option<&Rc<str>>,
        lease: &Rc<()>,
        visible: bool,
        max_edge: Option<f32>,
    ) -> bool {
        if matches!(media, PictureSource::Unavailable) || (visible && !self.can_observe(media)) {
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
            if self.hover.as_ref().is_some_and(|hover| hover.key == key) {
                self.hover = None;
                self.drop_unused_full_res();
            }
            freed && !self.waiting.is_empty()
        } else {
            false
        }
    }
}
