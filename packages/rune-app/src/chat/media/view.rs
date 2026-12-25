use super::{
    HoverPreview, THUMBNAIL_MAX_EDGE,
    full_res::StepOutcome,
    gallery::{
        AuthorityStamp, Gallery, GalleryScope, PreviewItem, PreviewOrigin, PreviewSession,
        is_valid_ready_image,
    },
    source_key,
};
use crate::{
    State,
    chat::tools,
    content::{Part, PictureSource, Tool},
    screen,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::{attachment, catalogue, layout};
use std::rc::Rc;

fn contains_queued_picture(
    rows: &[crate::history::Row],
    queue: &[codenomad_client::inbox::QueuedPrompt],
    history_detached: bool,
    prompt_id: &str,
    file_id: &str,
    item: &PreviewItem,
) -> bool {
    if history_detached || rows.iter().any(|row| row.id == prompt_id) {
        return false;
    }
    queue.iter().any(|prompt| {
        prompt.id == prompt_id
            && prompt.parts.iter().any(|part| {
                matches!(part, Part::File(file)
                if file.id == file_id
                    && file.mime == item.mime
                    && file.picture.as_ref() == Some(&item.media)
                    && file.reference.is_none()
                    && !matches!(
                        item.media,
                        PictureSource::Attachment(_) | PictureSource::Deferred(_)
                    ))
            })
    })
}

pub(super) fn item_authorized(
    rows: &[crate::history::Row],
    queue: &[codenomad_client::inbox::QueuedPrompt],
    history_detached: bool,
    children: &crate::chat::tools::children::Children,
    item: &PreviewItem,
) -> bool {
    match &item.origin {
        PreviewOrigin::MessageFile { file_id } => {
            super::super::attachments::contains_file_picture(rows, file_id, &item.mime, &item.media)
        }
        PreviewOrigin::QueuedFile { prompt_id, file_id } => {
            contains_queued_picture(rows, queue, history_detached, prompt_id, file_id, item)
        }
        PreviewOrigin::Tool {
            tool_key,
            index,
            chain,
        } => {
            let require_completed = !chain.is_empty();
            item.origin.epochs_current(children)
                && tool_file_owner_in(
                    rows,
                    children,
                    tool_key,
                    *index,
                    &item.mime,
                    &item.media,
                    require_completed,
                )
                .is_some_and(|owner| owner.chain == *chain)
        }
        PreviewOrigin::Standalone => true,
    }
}

pub(in crate::chat) fn presentation_active(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return false;
    }
    !s.screen.is_launcher()
        && !s
            .screen
            .launcher()
            .is_some_and(|launcher| launcher.authentication_required)
        && crate::launcher::pending_selection(s).is_none()
        && !s.launcher_replaces_project()
}

pub(super) fn current_preview_authorized(s: &State, session: &PreviewSession) -> bool {
    if !presentation_active(s) {
        return false;
    }
    let Some(item) = session.current_item() else {
        return false;
    };
    let children = &*s.transcript_display.children;
    if !item.origin.epochs_current(children) {
        return false;
    }
    let rows = s.transcript_display.messages.visible(&s.messages);
    let stamp = AuthorityStamp::from_rows(
        s.revision,
        rows.len(),
        children.generation(),
        s.transcript_display.queue.content_revision(),
        s.history_detached,
    );
    if session.verified_stamp == stamp {
        return true;
    }
    let queue = s.transcript_display.queue.items();
    item_authorized(rows, queue, s.history_detached, children, item)
}

fn open_enlarged(s: &mut State, gallery: &Gallery, index: usize, anchor: &str) {
    if !presentation_active(s) {
        return;
    }
    let items = gallery.borrow().clone();
    let Some(item) = items.get(index) else {
        return;
    };
    let rows = s.transcript_display.messages.visible(&s.messages);
    let queue = s.transcript_display.queue.items();
    let history_detached = s.history_detached;
    let stamp = AuthorityStamp::from_rows(
        s.revision,
        rows.len(),
        s.transcript_display.children.generation(),
        s.transcript_display.queue.content_revision(),
        history_detached,
    );
    if !item_authorized(
        rows,
        queue,
        history_detached,
        &s.transcript_display.children,
        item,
    ) {
        return;
    }
    if s.transcript_display
        .pictures
        .enlarge_items(items, index, anchor, stamp)
    {
        (s.wake)();
    }
}

fn handle_preview_key(s: &mut State, rtl: bool, event: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    let bare = event.mods == rune::Mods::default();
    let dir: isize = match &event.key {
        rune::Key::Left if bare => {
            if rtl {
                1
            } else {
                -1
            }
        }
        rune::Key::Right if bare => {
            if rtl {
                -1
            } else {
                1
            }
        }
        _ => return false,
    };
    if !s.transcript_display.pictures.preview_open() {
        return false;
    }
    if !presentation_active(s) {
        s.transcript_display.pictures.dismiss_overlays();
        return true;
    }
    if s.transcript_display.pictures.zoom.owns_escape() {
        return true;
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
    let mut verify =
        |item: &PreviewItem| item_authorized(rows, queue, history_detached, children, item);
    if s.transcript_display.pictures.reconcile_current(
        stamp,
        |origin| origin.epochs_current(children),
        &mut verify,
    ) || !s.transcript_display.pictures.preview_open()
    {
        return true;
    }
    let outcome = s
        .transcript_display
        .pictures
        .step_preview(dir, stamp, &mut verify);
    match outcome {
        StepOutcome::Switched { wake } => {
            tx.instant();
            if wake {
                tx.wake_after(std::time::Duration::ZERO);
            }
        }
        StepOutcome::Pending => {
            tx.wake_after(std::time::Duration::ZERO);
        }
        StepOutcome::Unchanged => {}
    }
    true
}

pub(in crate::chat) struct ToolFileOwner<'a> {
    child: Option<&'a str>,
    pub(in crate::chat) epochs: Vec<(u64, u64)>,
    pub(super) chain: Vec<(Option<Rc<str>>, Rc<str>, (u64, u64))>,
}

// Rebuild the displayed key from the visible launch and its verified descendants.
fn find_tool<'a>(
    children: &'a crate::chat::tools::children::Children,
    target: &str,
    ancestors: &[&'a str],
    message: &str,
    tool: &'a Tool,
) -> Option<(ToolFileOwner<'a>, &'a Tool)> {
    let key = tools::tool_key(message, &tool.id);
    if key == target {
        let owner = ToolFileOwner {
            child: ancestors.last().copied(),
            epochs: Vec::with_capacity(ancestors.len()),
            chain: Vec::with_capacity(ancestors.len()),
        };
        return Some((owner, tool));
    }
    if ancestors.len() >= tools::task::MAX_DEPTH || !tools::task::is_task(tool) {
        return None;
    }
    let id = tools::task::watched_child(tool).filter(|id| !ancestors.contains(id))?;
    let prefix = format!("{key}-task-steps-child:{id}:");
    if !target.contains(&prefix) {
        return None;
    }
    let parent = ancestors.last().copied();
    let (steps, epoch) = children.verified_file_steps(parent, id)?;
    let mut next = ancestors.to_vec();
    next.push(id);
    let (mut owner, tool) = steps.iter().find_map(|(msg, step)| {
        find_tool(children, target, &next, &format!("{prefix}{msg}"), step)
    })?;
    owner.epochs.push(epoch);
    owner
        .chain
        .push((parent.map(Rc::from), Rc::from(id), epoch));
    Some((owner, tool))
}

fn tool_file_owner_in<'a>(
    rows: &'a [crate::history::Row],
    children: &'a crate::chat::tools::children::Children,
    key: &str,
    index: usize,
    mime: &str,
    source: &PictureSource,
    require_completed: bool,
) -> Option<ToolFileOwner<'a>> {
    rows.iter().find_map(|row| {
        row.parts.iter().find_map(|part| {
            let Part::Tool(tool) = part else { return None };
            let (owner, tool) = find_tool(children, key, &[], &row.id, tool)?;
            let file = tool.pictures.get(index)?;
            ((!require_completed || tool.status == "completed")
                && file.mime == mime
                && file.source == *source)
                .then_some(owner)
        })
    })
}

pub(in crate::chat) fn tool_file_owner<'a>(
    s: &'a State,
    key: &str,
    index: usize,
    mime: &str,
    source: &PictureSource,
) -> Option<ToolFileOwner<'a>> {
    tool_file_owner_in(
        super::super::anchors::visible_rows(s),
        &s.transcript_display.children,
        key,
        index,
        mime,
        source,
        true,
    )
}

pub(in crate::chat) fn tool<'a>(
    s: &'a State,
    key: &'a str,
    pictures: &'a [crate::content::Picture],
) -> impl Iterator<Item = El> + 'a {
    let is_child = key.contains("-task-steps-child:");
    let scope = if is_child {
        Some(GalleryScope::enter(&s.transcript_display.pictures))
    } else {
        GalleryScope::ensure(&s.transcript_display.pictures)
    };
    let mut image_number = 0usize;
    pictures.iter().enumerate().map(move |(i, picture)| {
        let _scope = &scope;
        if !picture.is_image() {
            return super::super::attachments::tool_file(s, key, i, picture);
        }
        image_number += 1;
        let name = picture.name.clone().unwrap_or_else(|| {
            catalogue::format(
                locale(),
                "toolCall.image.label",
                &[("number", &image_number.to_string())],
            )
        });
        let (source, child, origin) =
            if is_child && !matches!(picture.source, PictureSource::Unavailable) {
                match tool_file_owner(s, key, i, &picture.mime, &picture.source) {
                    Some(owner) => (
                        &picture.source,
                        owner.child,
                        PreviewOrigin::Tool {
                            tool_key: key.to_owned(),
                            index: i,
                            chain: owner.chain,
                        },
                    ),
                    None => (
                        &PictureSource::Unavailable,
                        None,
                        PreviewOrigin::Tool {
                            tool_key: key.to_owned(),
                            index: i,
                            chain: Vec::new(),
                        },
                    ),
                }
            } else {
                (
                    &picture.source,
                    None,
                    PreviewOrigin::Tool {
                        tool_key: key.to_owned(),
                        index: i,
                        chain: Vec::new(),
                    },
                )
            };
        view_on_platform_with_owner(
            s,
            format!("{key}-image-{i}"),
            source,
            &name,
            &picture.mime,
            child,
            origin,
            false,
            cfg!(target_arch = "wasm32"),
        )
    })
}

/// Compact user-message image attachment chip matching Solid `message-item.tsx` `.attachment-chip`
/// (20×20 thumbnail, truncated filename, download icon, hover preview, and click-to-enlarge).
#[allow(clippy::too_many_arguments)]
pub fn attachment_chip(
    s: &State,
    key: String,
    file_id: &str,
    queued_prompt: Option<&str>,
    source: &PictureSource,
    name: &str,
    mime: &str,
    download_button: Option<El>,
) -> El {
    let storage_key = source_key(&key, source, mime);
    let pictures = &s.transcript_display.pictures;
    let observing = presentation_active(s) && pictures.can_observe(source);
    let bind_gen = pictures.bind_gen();
    let obs_key = pictures.observation_key(&storage_key, &s.input_scope, observing);
    let entry = observing
        .then(|| {
            pictures
                .images
                .get(&storage_key)
                .filter(|entry| entry.media == *source)
        })
        .flatten();
    let lease = entry
        .and_then(|entry| entry.lease.upgrade())
        .unwrap_or_default();
    let image = entry
        .and_then(|entry| entry.image.as_ref())
        .filter(|image| {
            attachment::decoded_size(image).is_none_or(|[width, height]| {
                codenomad_client::files::images::transcript_dimensions(
                    width as usize,
                    height as usize,
                )
            })
        });
    let unavailable = matches!(source, PictureSource::Unavailable)
        || entry.is_some_and(|entry| {
            entry.settled && image.is_none_or(|image| image.error().is_some())
        });
    let gallery_slot = (observing && !unavailable).then(|| {
        let origin = match queued_prompt {
            Some(prompt_id) => PreviewOrigin::QueuedFile {
                prompt_id: prompt_id.to_owned(),
                file_id: file_id.to_owned(),
            },
            None => PreviewOrigin::MessageFile {
                file_id: file_id.to_owned(),
            },
        };
        pictures.register_gallery_item(PreviewItem::new(
            storage_key.clone(),
            name.to_owned(),
            source.clone(),
            mime.to_owned(),
            None,
            origin,
        ))
    });
    let ready = image.filter(|image| is_valid_ready_image(image));
    let leading = ready
        .zip(gallery_slot)
        .and_then(|(image, (gallery, index))| {
            let anchor = format!("{storage_key}-enlarge");
            attachment::chip_thumbnail(
                image,
                name,
                t("messageItem.attachment.enlarge"),
                anchor.clone(),
                screen::action(&s.input_scope, move |s| {
                    open_enlarged(s, &gallery, index, &anchor);
                }),
            )
        });
    let mut chip = attachment::file_chip_with_leading(
        name,
        leading,
        Some(&rune_theme_codenomad::workspace_tree::icons::IMAGE),
        download_button,
    );
    if ready.is_some() && observing {
        let (lookup, anchor, label, scope) = (
            storage_key.clone(),
            obs_key.clone(),
            name.to_owned(),
            s.input_scope.clone(),
        );
        chip = chip.on_hover_change(move |s: &mut State, inside, tx| {
            if !s.current_scope(&scope)
                || s.transcript_display.pictures.bind_gen() != bind_gen
                || !presentation_active(s)
            {
                return;
            }
            let pictures = &mut s.transcript_display.pictures;
            if inside && pictures.preview.is_none() {
                pictures.hover = Some(HoverPreview::new(
                    lookup.clone(),
                    anchor.clone(),
                    label.clone(),
                ));
                if pictures.ensure_full_res(&lookup) {
                    tx.wake_after(std::time::Duration::ZERO);
                }
            } else if pictures
                .hover
                .as_ref()
                .is_some_and(|hover| hover.key == lookup && hover.anchor == anchor)
            {
                pictures.hover = None;
                pictures.drop_unused_full_res();
            }
        });
    }
    if !observing {
        return chip.key(obs_key);
    }
    let (request, mime, scope, target) = (
        source.clone(),
        mime.to_owned(),
        s.input_scope.clone(),
        storage_key,
    );
    chip.key(obs_key)
        .on_visible(move |s: &mut State, visible, tx| {
            if s.current_scope(&scope)
                && s.transcript_display.pictures.bind_gen() == bind_gen
                && presentation_active(s)
                && s.transcript_display.pictures.visibility_with_scale(
                    &target,
                    &request,
                    &mime,
                    None,
                    &lease,
                    visible,
                    Some(THUMBNAIL_MAX_EDGE),
                )
            {
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.live_only();
        })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn view_on_platform(
    s: &State,
    key: String,
    source: &PictureSource,
    name: &str,
    mime: &str,
    child: Option<&str>,
    attachment: bool,
    web: bool,
) -> El {
    view_on_platform_with_owner(
        s,
        key,
        source,
        name,
        mime,
        child,
        PreviewOrigin::Standalone,
        attachment,
        web,
    )
}

#[allow(clippy::too_many_arguments)]
fn view_on_platform_with_owner(
    s: &State,
    key: String,
    source: &PictureSource,
    name: &str,
    mime: &str,
    child: Option<&str>,
    origin: PreviewOrigin,
    attachment: bool,
    web: bool,
) -> El {
    let storage_key = source_key(&key, source, mime);
    let pictures = &s.transcript_display.pictures;
    let observing = presentation_active(s) && pictures.can_observe(source);
    let bind_gen = pictures.bind_gen();
    let obs_key = pictures.observation_key(&storage_key, &s.input_scope, observing);
    let entry = observing
        .then(|| {
            pictures
                .images
                .get(&storage_key)
                .filter(|entry| entry.media == *source)
        })
        .flatten();
    let lease = entry
        .and_then(|entry| entry.lease.upgrade())
        .unwrap_or_default();
    let image = entry
        .and_then(|entry| entry.image.as_ref())
        .filter(|image| {
            attachment::decoded_size(image).is_none_or(|[width, height]| {
                codenomad_client::files::images::transcript_dimensions(
                    width as usize,
                    height as usize,
                )
            })
        });
    let unavailable = matches!(source, PictureSource::Unavailable)
        || entry.is_some_and(|entry| {
            entry.settled && image.is_none_or(|image| image.error().is_some())
        });
    let gallery_slot = (observing && !unavailable).then(|| {
        pictures.register_gallery_item(PreviewItem::new(
            storage_key.clone(),
            name.to_owned(),
            source.clone(),
            mime.to_owned(),
            child.map(Rc::from),
            origin,
        ))
    });
    let ready = image.filter(|image| is_valid_ready_image(image));
    let placeholder_size = (!unavailable)
        .then(|| {
            pictures
                .reserved_size(&storage_key)
                .or_else(|| crate::chat::session_cache::saved_size(s, &storage_key))
        })
        .flatten();
    let external = external_url(source, unavailable, web);
    let error_text = (unavailable && external.is_none()).then(|| t("toolCall.image.unavailable"));
    let mut content = if !attachment
        && observing
        && ready.is_some()
        && let Some((gallery, index)) = gallery_slot.as_ref()
    {
        let anchor = format!("{storage_key}-enlarge");
        let gallery = Rc::clone(gallery);
        let index = *index;
        attachment::picture_with_enlarge(
            image,
            placeholder_size,
            name,
            mime,
            error_text,
            false,
            None,
            Some((
                t("messageItem.attachment.enlarge"),
                anchor.clone(),
                screen::action(&s.input_scope, move |s| {
                    open_enlarged(s, &gallery, index, &anchor);
                }),
            )),
        )
    } else {
        attachment::picture_with_placeholder(
            image,
            placeholder_size,
            name,
            mime,
            error_text,
            attachment,
        )
    };
    if let Some(url) = external {
        let url = url.to_owned();
        content = content.child(
            rune_theme_codenomad::button::Button::link(t("toolCall.image.openExternal"))
                .navigation_link(true)
                .key(format!("{storage_key}-external"))
                .on_press_tx(screen::action_tx(&s.input_scope, move |_, tx| {
                    let _ = tx.open_url(&url);
                }))
                .build(),
        );
    }
    if attachment
        && observing
        && ready.is_some()
        && let Some((gallery, index)) = gallery_slot
    {
        let anchor = format!("{storage_key}-enlarge");
        content = content.child(
            layout::button(
                t("messageItem.attachment.enlarge"),
                false,
                screen::action(&s.input_scope, {
                    let anchor = anchor.clone();
                    move |s| {
                        open_enlarged(s, &gallery, index, &anchor);
                    }
                }),
            )
            .key(anchor),
        );
        let (lookup, anchor, label, scope) = (
            storage_key.clone(),
            obs_key.clone(),
            name.to_owned(),
            s.input_scope.clone(),
        );
        content = content.on_hover_change(move |s: &mut State, inside, _| {
            if !s.current_scope(&scope)
                || s.transcript_display.pictures.bind_gen() != bind_gen
                || !presentation_active(s)
            {
                return;
            }
            let pictures = &mut s.transcript_display.pictures;
            if inside && pictures.preview.is_none() {
                pictures.hover = Some(HoverPreview::new(
                    lookup.clone(),
                    anchor.clone(),
                    label.clone(),
                ));
            } else if pictures
                .hover
                .as_ref()
                .is_some_and(|hover| hover.key == lookup && hover.anchor == anchor)
            {
                pictures.hover = None;
                pictures.drop_unused_full_res();
            }
        });
    }
    if !observing {
        return content.key(obs_key);
    }
    let (request, mime, scope, target) = (
        source.clone(),
        mime.to_owned(),
        s.input_scope.clone(),
        storage_key,
    );
    let child = child.map(Rc::from);
    content
        .key(obs_key)
        // Its whole height is reserved: it loads as soon as any of it shows, not half of it.
        .on_intersection(Default::default(), move |s: &mut State, entry, tx| {
            if s.current_scope(&scope)
                && s.transcript_display.pictures.bind_gen() == bind_gen
                && presentation_active(s)
                && s.transcript_display.pictures.visibility(
                    &target,
                    &request,
                    &mime,
                    child.as_ref(),
                    &lease,
                    entry.is_intersecting,
                )
            {
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.live_only();
        })
}

pub(super) fn external_url(source: &PictureSource, unavailable: bool, web: bool) -> Option<&str> {
    match source {
        PictureSource::Http(url) if unavailable && web => Some(url),
        _ => None,
    }
}

pub(in crate::chat) fn preview(s: &State, reduced_motion: bool) -> Option<El> {
    if !presentation_active(s) {
        return None;
    }
    let pictures = &s.transcript_display.pictures;
    if let Some(session) = &pictures.preview {
        if !current_preview_authorized(s, session) {
            return None;
        }
        let close = screen::action(&s.input_scope, |s| {
            s.transcript_display.pictures.close_preview();
        });
        let scope = s.input_scope.clone();
        let active_locale = locale();
        let rtl = catalogue::direction(active_locale) == "rtl";
        return attachment::picture_preview(
            &session.image,
            session.current_name(),
            active_locale,
            &session.return_focus,
            &pictures.zoom,
            |s: &mut State| &mut s.transcript_display.pictures.zoom,
            reduced_motion,
            move |s, _| close(s),
            move |s, event, tx| {
                if !s.current_scope(&scope) {
                    return false;
                }
                handle_preview_key(s, rtl, event, tx)
            },
        );
    }
    let hover = pictures.hover.as_ref()?;
    let image = pictures
        .full_res
        .as_ref()
        .filter(|slot| slot.key == hover.key)
        .and_then(|slot| slot.fetch.image.as_ref())
        .filter(|image| is_valid_ready_image(image))
        .or_else(|| pictures.images.get(&hover.key)?.image.as_ref())?;
    attachment::picture_hover(image, &hover.label, &hover.anchor)
}
