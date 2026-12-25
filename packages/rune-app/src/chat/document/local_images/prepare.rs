use super::{
    Conversation,
    cache::{BlockImageDep, frame_stamp},
    candidates::{Candidate, match_local_image_with_options},
    paths::is_file_url,
    plan::{Plan, Slot, SlotStamp},
};
use crate::{State, chat::media::LocalImageState, content::PictureSource};
use rune::Image;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

fn image_stamp(image: &Image) -> u64 {
    let mut hasher = DefaultHasher::new();
    image.id().hash(&mut hasher);
    hasher.finish()
}

pub(in super::super) fn prepare(
    s: &State,
    group: &str,
    shown: &str,
    truncated: bool,
    conversation: Conversation<'_>,
) -> Plan {
    let clip = s.transcript_display.tool_clock.current_clip();
    if matches!(conversation, Conversation::None) || !crate::chat::media::presentation_active(s) {
        return Plan::empty(clip);
    }
    if !shown.contains("![") {
        let frozen = frame_stamp(s, group, conversation);
        s.transcript_display
            .local_images_cache
            .borrow_mut()
            .set_block_dep(group, BlockImageDep::None(frozen));
        return Plan::empty(clip);
    }
    let local_occurrences = s
        .transcript_display
        .local_images_cache
        .borrow_mut()
        .lifted
        .get_or_parse(shown, truncated);
    if local_occurrences.is_empty() {
        let frozen = frame_stamp(s, group, conversation);
        s.transcript_display
            .local_images_cache
            .borrow_mut()
            .set_block_dep(group, BlockImageDep::None(frozen));
        return Plan::empty(clip);
    }
    s.transcript_display
        .local_images_cache
        .borrow_mut()
        .set_block_dep(group, BlockImageDep::Tracked);
    let (candidates, allow_relative) = match conversation {
        Conversation::Root => (
            s.transcript_display
                .local_images_cache
                .borrow_mut()
                .session(s),
            !s.can_older && !s.history_detached,
        ),
        Conversation::Child { parent, id } => {
            let tool_state = s
                .transcript_display
                .children
                .verified_tool_state(parent, id);
            (
                s.transcript_display
                    .local_images_cache
                    .borrow_mut()
                    .child(parent, id, tool_state),
                !tool_state.older_pages,
            )
        }
        Conversation::None => (Rc::from([]), false),
    };
    if candidates.is_empty() {
        return Plan::empty(clip);
    }
    let sentinel = s.transcript_display.pictures.blank_pixel(&s.wake);
    let mut plan = Plan {
        occurrences: HashMap::new(),
        child: conversation.child_id().map(Rc::from),
        sentinel_ready: sentinel.is_some(),
        sentinel,
        clip,
        bind_gen: s.transcript_display.pictures.bind_gen(),
        stamp: Vec::new(),
    };
    let mut resolved: HashMap<&str, Option<&Candidate>> = HashMap::new();
    for (index, (raw_src, local, label)) in local_occurrences.iter().enumerate() {
        let matched = *resolved.entry(raw_src.as_str()).or_insert_with(|| {
            match_local_image_with_options(
                &candidates,
                local,
                !is_file_url(raw_src),
                allow_relative,
            )
        });
        let Some(matched) = matched else {
            plan.occurrences
                .entry(raw_src.clone())
                .or_default()
                .push(None);
            continue;
        };
        let origin = match &matched.source {
            PictureSource::Http(_) => Some(matched.origin),
            PictureSource::Deferred(_) => conversation.child_id().map(|id| {
                let mut stamp = DefaultHasher::new();
                id.hash(&mut stamp);
                stamp.finish()
            }),
            _ => None,
        };
        let (key, lease, drawn, state) = s.transcript_display.pictures.local_slot_for(
            &format!("{group}-local-image-{index}"),
            &matched.source,
            &matched.mime,
            origin,
        );
        let observe = s.transcript_display.pictures.can_observe(&matched.source);
        let obs_key = s
            .transcript_display
            .pictures
            .observation_key(&key, &s.input_scope, observe);
        match state {
            LocalImageState::Ready(image) => {
                plan.stamp.push((
                    raw_src.clone(),
                    key.clone(),
                    SlotStamp::Ready(image_stamp(&image)),
                ));
                plan.occurrences
                    .entry(raw_src.clone())
                    .or_default()
                    .push(Some(Slot {
                        key,
                        obs_key,
                        observe,
                        source: matched.source.clone(),
                        mime: matched.mime.clone(),
                        lease,
                        drawn,
                        label: label.clone(),
                        image: Some(image),
                        placeholder_size: None,
                    }));
            }
            LocalImageState::Pending(placeholder_size) => {
                let placeholder_size =
                    placeholder_size.or_else(|| crate::chat::session_cache::saved_size(s, &key));
                plan.stamp.push((
                    raw_src.clone(),
                    key.clone(),
                    placeholder_size.map_or(SlotStamp::Pending, SlotStamp::Evicted),
                ));
                if plan.sentinel_ready {
                    plan.occurrences
                        .entry(raw_src.clone())
                        .or_default()
                        .push(Some(Slot {
                            key,
                            obs_key,
                            observe,
                            source: matched.source.clone(),
                            mime: matched.mime.clone(),
                            lease,
                            drawn,
                            label: label.clone(),
                            image: None,
                            placeholder_size,
                        }));
                } else {
                    // Wait for the web 1x1 sentinel microtask before lifting this slot into Block::Image.
                    plan.occurrences
                        .entry(raw_src.clone())
                        .or_default()
                        .push(None);
                }
            }
            LocalImageState::Failed => {
                plan.stamp
                    .push((raw_src.clone(), key.clone(), SlotStamp::Failed));
                if plan.sentinel_ready {
                    plan.occurrences
                        .entry(raw_src.clone())
                        .or_default()
                        .push(Some(Slot {
                            key,
                            obs_key,
                            observe,
                            source: matched.source.clone(),
                            mime: matched.mime.clone(),
                            lease,
                            drawn,
                            label: label.clone(),
                            image: None,
                            placeholder_size: None,
                        }));
                } else {
                    // Wait for the web 1x1 sentinel microtask before lifting this slot into Block::Image.
                    plan.occurrences
                        .entry(raw_src.clone())
                        .or_default()
                        .push(None);
                }
            }
        }
    }
    plan
}
