use super::{THUMBNAIL_MAX_EDGE, source_key};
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

pub(in crate::chat) struct ToolFileOwner<'a> {
    child: Option<&'a str>,
    pub(in crate::chat) epochs: Vec<(u64, u64)>,
}

// Rebuild the displayed key from the visible launch and its verified descendants.
fn find_tool<'a>(
    s: &'a State,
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
    let (steps, epoch) = s
        .transcript_display
        .children
        .verified_file_steps(ancestors.last().copied(), id)?;
    let mut next = ancestors.to_vec();
    next.push(id);
    let (mut owner, tool) = steps
        .iter()
        .find_map(|(msg, step)| find_tool(s, target, &next, &format!("{prefix}{msg}"), step))?;
    owner.epochs.push(epoch);
    Some((owner, tool))
}

pub(in crate::chat) fn tool_file_owner<'a>(
    s: &'a State,
    key: &str,
    index: usize,
    mime: &str,
    source: &PictureSource,
) -> Option<ToolFileOwner<'a>> {
    super::super::anchors::visible_rows(s)
        .iter()
        .find_map(|row| {
            row.parts.iter().find_map(|part| {
                let Part::Tool(tool) = part else { return None };
                let (owner, tool) = find_tool(s, key, &[], &row.id, tool)?;
                let file = tool.pictures.get(index)?;
                (tool.status == "completed" && file.mime == mime && file.source == *source)
                    .then_some(owner)
            })
        })
}

pub(in crate::chat) fn tool<'a>(
    s: &'a State,
    key: &'a str,
    pictures: &'a [crate::content::Picture],
) -> impl Iterator<Item = El> + 'a {
    let mut image_number = 0usize;
    pictures.iter().enumerate().map(move |(i, picture)| {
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
        let (source, child) = if matches!(picture.source, PictureSource::Deferred(_))
            && key.contains("-task-steps-child:")
        {
            match tool_file_owner(s, key, i, &picture.mime, &picture.source) {
                Some(owner) => (&picture.source, owner.child),
                None => (&PictureSource::Unavailable, None),
            }
        } else {
            (&picture.source, None)
        };
        view_on_platform(
            s,
            format!("{key}-image-{i}"),
            source,
            &name,
            &picture.mime,
            child,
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
    let ready = image.filter(|image| image.is_ready() && image.error().is_none());
    let leading = ready.and_then(|image| {
        let (preview_name, anchor, lookup) =
            (name.to_owned(), format!("{key}-enlarge"), key.clone());
        attachment::chip_thumbnail(
            image,
            name,
            t("messageItem.attachment.enlarge"),
            anchor.clone(),
            screen::action(&s.input_scope, move |s| {
                if s.transcript_display
                    .pictures
                    .enlarge(&lookup, &anchor, &preview_name)
                {
                    (s.wake)();
                }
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
    let placeholder_size = (!unavailable)
        .then(|| entry.and_then(|entry| entry.last_size))
        .flatten();
    let external = external_url(source, unavailable, web);
    let mut content = attachment::picture_with_placeholder(
        image,
        placeholder_size,
        name,
        mime,
        (unavailable && external.is_none()).then(|| t("toolCall.image.unavailable")),
        attachment,
    );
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
        && image.is_some_and(|image| image.is_ready() && image.error().is_none())
    {
        let (preview_name, anchor, lookup) =
            (name.to_owned(), format!("{key}-enlarge"), key.clone());
        content = content.child(
            layout::button(
                t("messageItem.attachment.enlarge"),
                false,
                screen::action(&s.input_scope, {
                    let anchor = anchor.clone();
                    move |s| {
                        if s.transcript_display
                            .pictures
                            .enlarge(&lookup, &anchor, &preview_name)
                        {
                            (s.wake)();
                        }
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
    if let Some((anchor, name, image)) = &pictures.preview {
        let close = screen::action(&s.input_scope, |s| {
            s.transcript_display.pictures.close_preview();
        });
        return attachment::picture_preview(
            image,
            name,
            crate::strings::locale(),
            anchor,
            &pictures.zoom,
            |s: &mut State| &mut s.transcript_display.pictures.zoom,
            reduced_motion,
            move |s, _| close(s),
        );
    }
    let (anchor, name) = pictures.hover.as_ref()?;
    let image = pictures
        .full_res
        .as_ref()
        .filter(|slot| slot.key == *anchor)
        .and_then(|slot| slot.image.as_ref())
        .filter(|image| image.is_ready() && image.error().is_none())
        .or_else(|| pictures.images.get(anchor)?.image.as_ref())?;
    attachment::picture_hover(image, name, anchor)
}
