use super::{
    device::{self, Error, Offer},
    draft::{MAX_FILE, MAX_FILES},
};
use crate::{
    State,
    platform::device_picker::{self as platform_picker, Source},
    strings::t,
};
use rune::Tx;

pub(crate) const PASTED_IMAGE: &str = "clipboard.png";

/// The files among `paths`, one past the limit so that the excess is reported.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn path_offers(paths: &[std::path::PathBuf]) -> impl Iterator<Item = Offer> + '_ {
    paths.iter().take(MAX_FILES + 1).filter_map(|path| {
        path.file_name()?;
        Some(platform_picker::document_offer(
            rune::file_dialog::FileHandle::from_path(path),
        ))
    })
}

/// What a paste attaches: its files, else its image when it has no text. `None` leaves it to the
/// field; an error is that of the image.
pub(crate) fn pasted(
    content: &rune::clipboard::ClipboardContent,
) -> Option<Result<Vec<Offer>, Error>> {
    #[cfg(not(target_arch = "wasm32"))]
    if !content.files().is_empty() {
        return Some(Ok(path_offers(content.files()).collect()));
    }
    if !content.text().trim().is_empty() {
        return None;
    }
    let image = content.image()?;
    Some(if image.png().len() > MAX_FILE {
        Err(Error::TooLarge)
    } else {
        Ok(vec![Offer {
            name: PASTED_IMAGE.into(),
            mime: "image/png".into(),
            source: Source::Png(image.clone()),
        }])
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn drop_files(s: &mut State, paths: &[std::path::PathBuf]) {
    device::enqueue(s, path_offers(paths));
}

pub fn paste(s: &mut State, content: &rune::clipboard::ClipboardContent) -> bool {
    match pasted(content) {
        None => return false,
        Some(Ok(offers)) => device::enqueue(s, offers),
        Some(Err(error)) if device::available(s) => s
            .composer
            .device
            .set_notice(device::notice(PASTED_IMAGE, error)),
        Some(Err(_)) => {}
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
fn finish_choose<E>(
    s: &mut State,
    scope: &std::rc::Rc<()>,
    owner: &std::rc::Rc<()>,
    result: Result<Option<Vec<rune::file_dialog::FileHandle>>, E>,
) {
    // A replacement composer can have its own dialog open by the time this one returns.
    if !std::rc::Rc::ptr_eq(&s.composer.device.owner, owner) {
        return;
    }
    s.composer.device.choosing = false;
    if !s.current_scope(scope) {
        return;
    }
    match result {
        Ok(Some(files)) => device::enqueue(
            s,
            files
                .into_iter()
                .take(MAX_FILES + 1)
                .map(platform_picker::document_offer),
        ),
        Ok(None) => {}
        Err(_) => s
            .composer
            .device
            .set_notice(t("promptInput.attachFiles.errorTitle").into()),
    }
}

pub fn choose(s: &mut State, tx: &mut Tx) {
    if !device::available(s) || s.composer.device.busy() {
        return;
    }
    s.composer.device.choosing = true;
    s.composer.device.clear_notice();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let scope = s.input_scope.clone();
        s.composer.device.owner = std::rc::Rc::new(());
        let owner = s.composer.device.owner.clone();
        tx.pick_files(
            rune::file_dialog::FileDialogOptions {
                title: t("promptInput.attachFiles.ariaLabel").into(),
                ..Default::default()
            },
            move |s: &mut State, result, _| finish_choose(s, &scope, &owner, result),
        );
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tx;
        match platform_picker::Choice::open(s.wake.clone(), s.input_scope.clone(), MAX_FILES) {
            Some(choice) => s.composer.device.browser = Some(choice),
            None => {
                s.composer.device.choosing = false;
                s.composer
                    .device
                    .set_notice(t("promptInput.attachFiles.errorTitle").into());
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn renew_scope_during_native_file_picker_clears_choosing_without_enqueueing() {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        let (tx, _rx) = codenomad_client::bounded(4);
        s.commands = Some(tx);
        s.composer.picker.set_attachments_supported(true);
        s.draft = rune::edit::TextEdit::new("ready to send");
        let scope = s.input_scope.clone();
        let owner = s.composer.device.owner.clone();
        s.composer.device.choosing = true;
        assert!(!crate::composer::can_send(&s));

        // Simulate Event::Connected renewing input_scope while the native file dialog is open.
        s.renew_scope();
        finish_choose::<()>(
            &mut s,
            &scope,
            &owner,
            Ok(Some(vec![rune::file_dialog::FileHandle::from_bytes(
                "note.txt", b"abc",
            )])),
        );
        assert!(!s.composer.device.choosing);
        assert!(!s.composer.device.busy());
        assert!(s.composer.draft.attachments.is_empty());
        assert!(crate::composer::can_send(&s));
    }

    #[test]
    fn late_dialog_cannot_release_another_composers_send_hold() {
        let mut s = crate::init();
        let scope = s.input_scope.clone();
        let owner = s.composer.device.owner.clone();
        s.renew_scope();
        s.composer = Default::default();
        s.composer.device.choosing = true;
        finish_choose::<()>(&mut s, &scope, &owner, Ok(None));
        assert!(s.composer.device.busy());
        let current = s.composer.device.owner.clone();
        let scope = s.input_scope.clone();
        finish_choose::<()>(&mut s, &scope, &current, Ok(None));
        assert!(!s.composer.device.busy());
    }

    #[test]
    fn late_dialog_cannot_release_subsequent_dialog_in_same_composer() {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        let mut tx = rune::Tx::default();
        let scope = s.input_scope.clone();
        choose(&mut s, &mut tx);
        let first_owner = s.composer.device.owner.clone();
        assert!(s.composer.device.choosing);

        // First dialog ends without replacing the composer, and a second dialog opens.
        s.composer.device.choosing = false;
        choose(&mut s, &mut tx);
        let second_owner = s.composer.device.owner.clone();
        assert!(!std::rc::Rc::ptr_eq(&first_owner, &second_owner));
        assert!(s.composer.device.choosing);

        // Late completion from the first dialog must not clear the second dialog's hold.
        finish_choose::<()>(&mut s, &scope, &first_owner, Ok(None));
        assert!(s.composer.device.choosing);
        assert!(s.composer.device.busy());

        finish_choose::<()>(&mut s, &scope, &second_owner, Ok(None));
        assert!(!s.composer.device.choosing);
        assert!(!s.composer.device.busy());
    }

    #[test]
    fn paste_prefers_text_over_spurious_clipboard_bitmap() {
        use rune::clipboard::{ClipboardContent, ClipboardImage};

        let png = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
        ];
        let image = ClipboardImage::from_png(png.as_slice()).unwrap();

        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.composer.picker.set_attachments_supported(true);

        // Rich copy from Word/Excel/Slack carrying both text and a bitmap preview must paste text only.
        let rich = ClipboardContent::from("Cell A\tCell B").with_image(image.clone());
        assert!(!paste(&mut s, &rich));
        assert!(!s.composer.device.busy());
        assert!(s.composer.draft.attachments.is_empty());
        assert!(s.composer.device.notice.is_none());

        // Even an oversized bitmap alongside text must be ignored without raising a file-size notice.
        let mut huge = png.to_vec();
        huge.resize(MAX_FILE + 1, 0);
        let huge_image = ClipboardImage::from_png(huge.as_slice()).unwrap();
        let rich_huge = ClipboardContent::from("Table text").with_image(huge_image);
        assert!(!paste(&mut s, &rich_huge));
        assert!(!s.composer.device.busy());
        assert!(s.composer.device.notice.is_none());

        // Whitespace-only text alongside a bitmap (e.g. Copy Image from Notion/Slack/Notes/browsers)
        // still attaches clipboard.png, whereas whitespace-only text alone pastes as text.
        let mut s_ws = crate::init();
        s_ws.phase = crate::Phase::Ready;
        s_ws.composer.picker.set_attachments_supported(true);
        let ws_only = ClipboardContent::from(" \n\t");
        assert!(!paste(&mut s_ws, &ws_only));
        assert!(!s_ws.composer.device.busy());
        let ws_with_image = ClipboardContent::from(" \n\t").with_image(image.clone());
        assert!(paste(&mut s_ws, &ws_with_image));
        assert!(s_ws.composer.device.busy());

        // Image-only clipboard (screenshot / Copy Image) still attaches clipboard.png.
        let image_only = ClipboardContent::default().with_image(image);
        assert!(paste(&mut s, &image_only));
        assert!(s.composer.device.busy());

        // Copied files still attach even when the clipboard also carries path text.
        let mut s_files = crate::init();
        s_files.phase = crate::Phase::Ready;
        s_files.composer.picker.set_attachments_supported(true);
        let file_paste =
            ClipboardContent::from("photo.png").with_files([std::path::PathBuf::from("photo.png")]);
        assert!(paste(&mut s_files, &file_paste));
        assert!(s_files.composer.device.busy());
    }
}
