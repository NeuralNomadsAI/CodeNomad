//! The transcript's thumbnails and image viewer over a [`Pictures`] that no transcript rows own,
//! for pictures whose bytes the caller already holds.
use super::{Pictures, gallery::is_valid_ready_image, source_key};
use crate::{
    State,
    content::Picture,
    screen,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::attachment;

pub(crate) type Owner = fn(&mut State) -> &mut Pictures;

/// A picture that opens the viewer, or `fallback` once its bytes failed to show.
pub(crate) fn thumbnail(
    s: &State,
    pictures: &Pictures,
    owner: Owner,
    key: &str,
    picture: &Picture,
    name: &str,
    fallback: El,
) -> El {
    let storage_key = source_key(key, &picture.source, &picture.mime);
    let entry = pictures
        .images
        .get(&storage_key)
        .filter(|entry| entry.media == picture.source);
    let lease = entry
        .and_then(|entry| entry.lease.upgrade())
        .unwrap_or_default();
    let image = entry.and_then(|entry| entry.image.as_ref());
    let bind_gen = pictures.bind_gen();
    let obs_key = pictures.observation_key(&storage_key, &s.input_scope, true);
    if entry.is_some_and(|entry| entry.settled) && image.is_none_or(|image| image.error().is_some())
    {
        // The fallback holds the lease too: dropping the entry would decode the bytes again.
        return fallback
            .key(obs_key)
            .on_visible(move |_: &mut State, _, tx| {
                let _held = &lease;
                tx.live_only();
            });
    }
    let enlarge = image.filter(|image| is_valid_ready_image(image)).map(|_| {
        let anchor = format!("{storage_key}-enlarge");
        let (lookup, focus, name) = (storage_key.clone(), anchor.clone(), name.to_owned());
        let press = screen::action(&s.input_scope, move |s| {
            owner(s).enlarge(&lookup, &focus, &name);
        });
        (t("messageItem.attachment.enlarge"), anchor, press)
    });
    let content = attachment::picture_with_enlarge(
        image,
        pictures.reserved_size(&storage_key),
        name,
        &picture.mime,
        None,
        false,
        Some(attachment::CARD_PICTURE_MAX_HEIGHT),
        enlarge,
    );
    let (request, mime, scope) = (
        picture.source.clone(),
        picture.mime.clone(),
        s.input_scope.clone(),
    );
    content
        .key(obs_key)
        // Its whole height is reserved: it loads as soon as any of it shows, not half of it.
        .on_intersection(Default::default(), move |s: &mut State, entry, tx| {
            let shown = entry.is_intersecting;
            if s.current_scope(&scope)
                && owner(s).bind_gen() == bind_gen
                && owner(s).visibility(&storage_key, &request, &mime, None, &lease, shown)
            {
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.live_only();
        })
}

/// The viewer of the picture opened from a [`thumbnail`].
pub(crate) fn viewer(
    s: &State,
    pictures: &Pictures,
    owner: Owner,
    reduced_motion: bool,
) -> Option<El> {
    let session = pictures.preview.as_ref()?;
    attachment::picture_preview(
        &session.image,
        session.current_name(),
        locale(),
        &session.return_focus,
        &pictures.zoom,
        move |s: &mut State| &mut owner(s).zoom,
        reduced_motion,
        screen::action_tx(&s.input_scope, move |s, _| owner(s).close_preview()),
        |_: &mut State, _: &rune::KeyEvent, _: &mut rune::Tx| false,
    )
}
