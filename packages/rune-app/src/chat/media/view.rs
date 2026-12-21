use super::{
    THUMBNAIL_MAX_EDGE,
    full_res::StepOutcome,
    gallery::{ChildOwnerCheck, Gallery, GalleryScope, PreviewItem, is_valid_ready_image},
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

pub(super) fn child_item_authorized(
    rows: &[crate::history::Row],
    children: &crate::chat::tools::children::Children,
    item: &PreviewItem,
) -> bool {
    let Some(check) = item.child_owner.as_ref() else {
        return true;
    };
    check.epochs_current(children)
        && tool_file_owner_in(
            rows,
            children,
            &check.tool_key,
            check.index,
            &item.mime,
            &item.media,
        )
        .is_some_and(|owner| owner.chain == check.chain)
}

fn open_enlarged(s: &mut State, gallery: &Gallery, index: usize, anchor: &str) {
    let items = gallery.borrow().clone();
    let Some(item) = items.get(index) else {
        return;
    };
    if !child_item_authorized(
        super::super::anchors::visible_rows(s),
        &s.transcript_display.children,
        item,
    ) {
        return;
    }
    if s.transcript_display
        .pictures
        .enlarge_items(items, index, anchor, s.revision)
    {
        (s.wake)();
    }
}

fn handle_preview_key(s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    let bare = event.mods == rune::Mods::default();
    let dir: isize = match &event.key {
        rune::Key::Left if bare => -1,
        rune::Key::Right if bare => 1,
        _ => return false,
    };
    if !s.transcript_display.pictures.preview_open() {
        return false;
    }
    if s.transcript_display.pictures.zoom.owns_escape() {
        return true;
    }
    let rows = s.transcript_display.messages.visible(&s.messages);
    let children = &*s.transcript_display.children;
    let revision = s.revision;
    let mut verify = |item: &PreviewItem| child_item_authorized(rows, children, item);
    let _ = s.transcript_display.pictures.reconcile_current_child(
        revision,
        |check| check.epochs_current(children),
        &mut verify,
    );
    if !s.transcript_display.pictures.preview_open() {
        return true;
    }
    let outcome = s
        .transcript_display
        .pictures
        .step_preview(dir, revision, &mut verify);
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
) -> Option<ToolFileOwner<'a>> {
    rows.iter().find_map(|row| {
        row.parts.iter().find_map(|part| {
            let Part::Tool(tool) = part else { return None };
            let (owner, tool) = find_tool(children, key, &[], &row.id, tool)?;
            let file = tool.pictures.get(index)?;
            (tool.status == "completed" && file.mime == mime && file.source == *source)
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
    )
}

pub(in crate::chat) fn tool<'a>(
    s: &'a State,
    key: &'a str,
    pictures: &'a [crate::content::Picture],
) -> impl Iterator<Item = El> + 'a {
    let scope = GalleryScope::ensure(&s.transcript_display.pictures);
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
        let (source, child, child_owner) = if key.contains("-task-steps-child:")
            && !matches!(picture.source, PictureSource::Unavailable)
        {
            match tool_file_owner(s, key, i, &picture.mime, &picture.source) {
                Some(owner) => (
                    &picture.source,
                    owner.child,
                    Some(ChildOwnerCheck {
                        tool_key: key.to_owned(),
                        index: i,
                        chain: owner.chain,
                    }),
                ),
                None => (&PictureSource::Unavailable, None, None),
            }
        } else {
            (&picture.source, None, None)
        };
        view_on_platform_with_owner(
            s,
            format!("{key}-image-{i}"),
            source,
            &name,
            &picture.mime,
            child,
            child_owner,
            false,
            cfg!(target_arch = "wasm32"),
        )
    })
}

/// Compact user-message image attachment chip matching Solid `message-item.tsx` `.attachment-chip`
/// (20×20 thumbnail, truncated filename, download icon, hover preview, and click-to-enlarge).
pub fn attachment_chip(
    s: &State,
    key: String,
    source: &PictureSource,
    name: &str,
    mime: &str,
    download_button: Option<El>,
) -> El {
    let key = source_key(&key, source, mime);
    let preview = crate::launcher::pending_selection(s).is_some();
    let entry = (!preview)
        .then(|| {
            s.transcript_display
                .pictures
                .images
                .get(&key)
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
    let gallery_slot = (!preview && !unavailable).then(|| {
        s.transcript_display
            .pictures
            .register_gallery_item(PreviewItem::new(
                key.clone(),
                name.to_owned(),
                source.clone(),
                mime.to_owned(),
                None,
                None,
            ))
    });
    let ready = image.filter(|image| is_valid_ready_image(image));
    let leading = ready
        .zip(gallery_slot)
        .and_then(|(image, (gallery, index))| {
            let anchor = format!("{key}-enlarge");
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
    if ready.is_some() && !preview {
        let (anchor, label, scope) = (key.clone(), name.to_owned(), s.input_scope.clone());
        chip = chip.on_hover_change(move |s: &mut State, inside, tx| {
            if !s.current_scope(&scope) || crate::launcher::pending_selection(s).is_some() {
                return;
            }
            let pictures = &mut s.transcript_display.pictures;
            if inside && pictures.preview.is_none() {
                pictures.hover = Some((anchor.clone(), label.clone()));
                if pictures.ensure_full_res(&anchor) {
                    tx.wake_after(std::time::Duration::ZERO);
                }
            } else if pictures
                .hover
                .as_ref()
                .is_some_and(|(key, _)| key == &anchor)
            {
                pictures.hover = None;
                pictures.drop_unused_full_res();
            }
        });
    }
    if preview {
        return chip.key(key);
    }
    let (request, mime, scope, target) = (
        source.clone(),
        mime.to_owned(),
        s.input_scope.clone(),
        key.clone(),
    );
    chip.key(key).on_visible(move |s: &mut State, visible, tx| {
        if s.current_scope(&scope)
            && crate::launcher::pending_selection(s).is_none()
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
    view_on_platform_with_owner(s, key, source, name, mime, child, None, attachment, web)
}

#[allow(clippy::too_many_arguments)]
fn view_on_platform_with_owner(
    s: &State,
    key: String,
    source: &PictureSource,
    name: &str,
    mime: &str,
    child: Option<&str>,
    child_owner: Option<ChildOwnerCheck>,
    attachment: bool,
    web: bool,
) -> El {
    let key = source_key(&key, source, mime);
    let preview = crate::launcher::pending_selection(s).is_some();
    let entry = (!preview)
        .then(|| {
            s.transcript_display
                .pictures
                .images
                .get(&key)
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
    let gallery_slot = (!preview && !unavailable).then(|| {
        s.transcript_display
            .pictures
            .register_gallery_item(PreviewItem::new(
                key.clone(),
                name.to_owned(),
                source.clone(),
                mime.to_owned(),
                child.map(Rc::from),
                child_owner,
            ))
    });
    let ready = image.filter(|image| is_valid_ready_image(image));
    let placeholder_size = (!unavailable)
        .then(|| entry.and_then(|entry| entry.last_size))
        .flatten();
    let external = external_url(source, unavailable, web);
    let error_text = (unavailable && external.is_none()).then(|| t("toolCall.image.unavailable"));
    let mut content = if !attachment
        && !preview
        && ready.is_some()
        && let Some((gallery, index)) = gallery_slot.as_ref()
    {
        let anchor = format!("{key}-enlarge");
        let gallery = Rc::clone(gallery);
        let index = *index;
        attachment::picture_with_enlarge(
            image,
            placeholder_size,
            name,
            mime,
            error_text,
            false,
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
                .key(format!("{key}-external"))
                .on_press_tx(screen::action_tx(&s.input_scope, move |_, tx| {
                    let _ = tx.open_url(&url);
                }))
                .build(),
        );
    }
    if attachment
        && !preview
        && ready.is_some()
        && let Some((gallery, index)) = gallery_slot
    {
        let anchor = format!("{key}-enlarge");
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
        let (anchor, label, scope) = (key.clone(), name.to_owned(), s.input_scope.clone());
        content = content.on_hover_change(move |s: &mut State, inside, _| {
            if !s.current_scope(&scope) || crate::launcher::pending_selection(s).is_some() {
                return;
            }
            let pictures = &mut s.transcript_display.pictures;
            if inside && pictures.preview.is_none() {
                pictures.hover = Some((anchor.clone(), label.clone()));
            } else if pictures
                .hover
                .as_ref()
                .is_some_and(|(key, _)| key == &anchor)
            {
                pictures.hover = None;
                pictures.drop_unused_full_res();
            }
        });
    }
    if preview {
        return content.key(key);
    }
    let (request, mime, scope, target) = (
        source.clone(),
        mime.to_owned(),
        s.input_scope.clone(),
        key.clone(),
    );
    let child = child.map(Rc::from);
    content
        .key(key)
        .on_visible(move |s: &mut State, visible, tx| {
            if s.current_scope(&scope)
                && crate::launcher::pending_selection(s).is_none()
                && s.transcript_display.pictures.visibility(
                    &target,
                    &request,
                    &mime,
                    child.as_ref(),
                    &lease,
                    visible,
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
    let pictures = &s.transcript_display.pictures;
    if let Some(session) = &pictures.preview {
        let close = screen::action(&s.input_scope, |s| {
            s.transcript_display.pictures.close_preview();
        });
        let scope = s.input_scope.clone();
        return attachment::picture_preview(
            &session.image,
            session.current_name(),
            crate::strings::locale(),
            &session.return_focus,
            &pictures.zoom,
            |s: &mut State| &mut s.transcript_display.pictures.zoom,
            reduced_motion,
            move |s, _| close(s),
            move |s, event, tx| {
                if !s.current_scope(&scope) {
                    return false;
                }
                handle_preview_key(s, event, tx)
            },
        );
    }
    let (anchor, name) = pictures.hover.as_ref()?;
    let image = pictures
        .full_res
        .as_ref()
        .filter(|slot| slot.key == *anchor)
        .and_then(|slot| slot.fetch.image.as_ref())
        .filter(|image| is_valid_ready_image(image))
        .or_else(|| pictures.images.get(anchor)?.image.as_ref())?;
    attachment::picture_hover(image, name, anchor)
}
