use super::paths::{file_url_fallback_label, filename_label, is_file_url, local_image_path};
use crate::{State, chat::tools::duration::ActiveClip, content::PictureSource};
use rune::{El, Image, col};
use rune_theme_codenomad::{
    layout::{DrawnRect, Layout},
    markdown,
};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(in super::super) enum SlotStamp {
    Ready(u64),
    Evicted([u32; 2]),
    Pending,
    Failed,
}

pub(super) struct Slot {
    pub(super) key: String,
    pub(super) obs_key: String,
    pub(super) observe: bool,
    pub(super) source: PictureSource,
    pub(super) mime: String,
    pub(super) lease: Rc<()>,
    pub(super) drawn: Rc<DrawnRect>,
    pub(super) label: String,
    pub(super) image: Option<Image>,
    pub(super) placeholder_size: Option<[u32; 2]>,
}

pub(in super::super) struct Plan {
    pub(super) occurrences: HashMap<String, Vec<Option<Slot>>>,
    pub(super) child: Option<Rc<str>>,
    pub(super) sentinel: Option<Image>,
    pub(super) clip: ActiveClip,
    pub(super) bind_gen: u64,
    pub(in super::super) stamp: Vec<(String, String, SlotStamp)>,
    pub(in super::super) sentinel_ready: bool,
}

fn fallback_matcher(kept: HashMap<String, Vec<bool>>) -> impl Fn(&str, bool) -> Option<String> {
    let cursors: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
    move |src: &str, liftable: bool| {
        let Some(local) = local_image_path(src) else {
            return is_file_url(src).then(|| file_url_fallback_label(src));
        };
        if !liftable {
            return Some(filename_label(&local));
        }
        let Some(entries) = kept.get(src) else {
            return Some(filename_label(&local));
        };
        let mut cursors = cursors.borrow_mut();
        let index = cursors.entry(src.to_owned()).or_insert(0);
        let kept_occurrence = entries.get(*index).copied().unwrap_or(false);
        *index += 1;
        if kept_occurrence {
            None
        } else {
            Some(filename_label(&local))
        }
    }
}

fn image_search_matcher(
    kept_meta: HashMap<String, Vec<markdown::ImageSearch>>,
) -> impl Fn(&str) -> markdown::ImageSearch {
    let cursors: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
    move |src: &str| {
        let Some(entries) = kept_meta.get(src) else {
            return markdown::ImageSearch::Inline;
        };
        let mut cursors = cursors.borrow_mut();
        let index = cursors.entry(src.to_owned()).or_insert(0);
        let entry = entries.get(*index).cloned();
        *index += 1;
        entry.unwrap_or(markdown::ImageSearch::Inline)
    }
}

impl Plan {
    pub(super) fn empty(clip: ActiveClip) -> Self {
        Self {
            occurrences: HashMap::new(),
            child: None,
            sentinel: None,
            clip,
            bind_gen: 0,
            stamp: Vec::new(),
            sentinel_ready: false,
        }
    }

    pub(in super::super) fn fallback_label(&self) -> impl Fn(&str, bool) -> Option<String> {
        let kept = self
            .occurrences
            .iter()
            .map(|(src, entries)| {
                (
                    src.clone(),
                    entries.iter().map(Option::is_some).collect::<Vec<_>>(),
                )
            })
            .collect();
        fallback_matcher(kept)
    }

    pub(in super::super) fn image_search_text(&self) -> impl Fn(&str) -> markdown::ImageSearch {
        let kept_meta = self
            .occurrences
            .iter()
            .map(|(src, entries)| {
                let meta = entries
                    .iter()
                    .filter_map(Option::as_ref)
                    .map(|slot| {
                        if slot.image.is_some() || slot.placeholder_size.is_some() {
                            markdown::ImageSearch::Hidden {
                                label: slot.label.clone(),
                            }
                        } else {
                            markdown::ImageSearch::Fallback {
                                key: slot.key.clone(),
                                label: slot.label.clone(),
                            }
                        }
                    })
                    .collect::<Vec<_>>();
                (src.clone(), meta)
            })
            .collect();
        image_search_matcher(kept_meta)
    }

    #[allow(clippy::type_complexity)]
    pub(in super::super) fn into_render(
        self,
        scope: Rc<()>,
        search_terms: Option<(Vec<String>, bool)>,
    ) -> (
        impl Fn(&str, bool) -> Option<String>,
        impl Fn(&str) -> markdown::ImageSearch,
        impl Fn(&str) -> Option<Image> + 'static,
        impl Fn(El, &markdown::ImageFrame<'_>, Option<&str>) -> El + 'static,
    ) {
        let mut kept: HashMap<String, Vec<bool>> = HashMap::with_capacity(self.occurrences.len());
        let mut kept_meta: HashMap<String, Vec<markdown::ImageSearch>> =
            HashMap::with_capacity(self.occurrences.len());
        let mut active_slots: HashMap<String, VecDeque<Slot>> = HashMap::new();
        for (src, entries) in self.occurrences {
            let mut flags = Vec::with_capacity(entries.len());
            let mut meta = Vec::new();
            for entry in entries {
                if let Some(slot) = entry {
                    flags.push(true);
                    meta.push(if slot.image.is_some() || slot.placeholder_size.is_some() {
                        markdown::ImageSearch::Hidden {
                            label: slot.label.clone(),
                        }
                    } else {
                        markdown::ImageSearch::Fallback {
                            key: slot.key.clone(),
                            label: slot.label.clone(),
                        }
                    });
                    active_slots.entry(src.clone()).or_default().push_back(slot);
                } else {
                    flags.push(false);
                }
            }
            kept.insert(src.clone(), flags);
            kept_meta.insert(src, meta);
        }
        let fallback = fallback_matcher(kept);
        let search_text = image_search_matcher(kept_meta);
        let slots = Rc::new(RefCell::new(active_slots));
        let lookup_slots = slots.clone();
        let sentinel = self.sentinel;
        let clip = self.clip;
        let child = self.child;
        let bind_gen = self.bind_gen;
        let images = move |src: &str| {
            let slots = lookup_slots.borrow();
            let slot = slots.get(src)?.front()?;
            slot.image.clone().or_else(|| sentinel.clone())
        };
        let frame =
            move |el: El, frame: &markdown::ImageFrame<'_>, active_slot_key: Option<&str>| {
                let slot = slots
                    .borrow_mut()
                    .get_mut(frame.src)
                    .and_then(VecDeque::pop_front);
                let Some(slot) = slot else {
                    return markdown::prose_image(el);
                };
                let content = if slot.image.is_some() {
                    markdown::prose_image(el).label(slot.label.clone())
                } else if let Some(size) = slot.placeholder_size {
                    markdown::prose_image_placeholder(size, slot.drawn.get()[3], &slot.label)
                } else {
                    let frame_query = search_terms.as_ref().map(|(terms, ranked)| {
                        rune_theme_codenomad::timeline::search::Query {
                            terms,
                            ranked: *ranked,
                            active: active_slot_key == Some(slot.key.as_str()),
                            claimed: None,
                        }
                    });
                    markdown::prose_fallback_text(&slot.label, frame_query)
                };
                let Slot {
                    key,
                    obs_key,
                    observe,
                    source,
                    mime,
                    lease,
                    drawn,
                    ..
                } = slot;
                // Rune Kit stamps a positional `bN` key on the root element returned by `image_frame`.
                // Keep the source-scoped key and live clip-gate handlers on a child so Pictures
                // re-evaluates live image and pane clip geometry on every admission/reconnect and
                // replacing a failed source at the same path fires a fresh visibility event on screen.
                if !observe {
                    return col()
                        .full_width()
                        .child(content.key(obs_key).drawn_rect_into(&drawn));
                }
                let layout_drawn = drawn.clone();
                let layout_clip = clip.clone();
                let layout_scope = scope.clone();
                let layout_target = key.clone();
                let layout_source = source.clone();
                let child = child.clone();
                let layout_child = child.clone();
                let layout_mime = mime.clone();
                let layout_lease = lease.clone();
                let visible_drawn = drawn.clone();
                let visible_clip = clip.clone();
                let scope = scope.clone();
                let target = key;
                col().full_width().child(
                    content
                        .key(obs_key)
                        .drawn_rect_into(&drawn)
                        .on_drawn_layout_tx(move |s: &mut State, _, tx| {
                            if s.current_scope(&layout_scope)
                                && s.transcript_display.pictures.bind_gen() == bind_gen
                                && crate::chat::media::presentation_active(s)
                            {
                                let rect = layout_drawn.get();
                                if rect[2] > 0.0
                                    && rect[3] > 0.0
                                    && s.transcript_display.pictures.refresh_local_clip(
                                        &layout_target,
                                        &layout_source,
                                        &layout_mime,
                                        layout_child.as_ref(),
                                        &layout_lease,
                                        &layout_drawn,
                                        &layout_clip,
                                        &s.transcript_display.tool_clock,
                                        s.tool_diff_preferences.history_bounds.get(),
                                    )
                                {
                                    tx.wake_after(std::time::Duration::ZERO);
                                }
                            }
                            tx.live_only();
                        })
                        .on_visible(move |s: &mut State, visible, tx| {
                            if s.current_scope(&scope)
                                && s.transcript_display.pictures.bind_gen() == bind_gen
                                && crate::chat::media::presentation_active(s)
                                && s.transcript_display.pictures.local_visibility(
                                    &target,
                                    &source,
                                    &mime,
                                    child.as_ref(),
                                    &lease,
                                    &visible_drawn,
                                    &visible_clip,
                                    &s.transcript_display.tool_clock,
                                    s.tool_diff_preferences.history_bounds.get(),
                                    visible,
                                )
                            {
                                tx.wake_after(std::time::Duration::ZERO);
                            }
                            tx.live_only();
                        }),
                )
            };
        (fallback, search_text, images, frame)
    }
}
