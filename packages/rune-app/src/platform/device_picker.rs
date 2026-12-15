use crate::{
    State,
    composer::{
        device::{self, Error, Offer},
        draft::{MAX_FILE, MAX_FILES},
    },
    strings::t,
};
use rune::Tx;
use std::sync::Arc;

pub enum Source {
    #[cfg(not(target_arch = "wasm32"))]
    Document(rune::file_dialog::FileHandle),
    #[cfg(target_arch = "wasm32")]
    File(web_sys::File),
    Png(rune::clipboard::ClipboardImage),
}

#[cfg(not(target_arch = "wasm32"))]
fn document_offer(file: rune::file_dialog::FileHandle) -> Offer {
    Offer {
        name: file.name().into(),
        mime: super::device_file::mime(std::path::Path::new(file.name())).into(),
        source: Source::Document(file),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn drop_files(s: &mut State, paths: &[std::path::PathBuf]) {
    device::enqueue(
        s,
        paths.iter().take(MAX_FILES + 1).filter_map(|path| {
            path.file_name()?;
            Some(document_offer(rune::file_dialog::FileHandle::from_path(
                path,
            )))
        }),
    );
}

pub fn paste(s: &mut State, content: &rune::clipboard::ClipboardContent) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if !content.files().is_empty() {
        drop_files(s, content.files());
        return true;
    }
    if !content.text().trim().is_empty() {
        return false;
    }
    let Some(image) = content.image() else {
        return false;
    };
    if !device::available(s) {
        return true;
    }
    let name = "clipboard.png";
    if image.png().len() > MAX_FILE {
        s.composer
            .device
            .set_notice(device::notice(name, Error::TooLarge));
    } else {
        device::enqueue(
            s,
            [Offer {
                name: name.into(),
                mime: "image/png".into(),
                source: Source::Png(image.clone()),
            }],
        );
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
        Ok(Some(files)) => {
            device::enqueue(s, files.into_iter().take(MAX_FILES + 1).map(document_offer))
        }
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
        match Choice::open(s.wake.clone(), s.input_scope.clone()) {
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

pub async fn read(source: &Source, limit: usize) -> Result<Arc<[u8]>, Error> {
    let limit = limit.min(MAX_FILE);
    match source {
        #[cfg(not(target_arch = "wasm32"))]
        Source::Document(file) => super::device_file::read(file.clone(), limit).await,
        Source::Png(image) if image.png().len() <= limit => Ok(image.png().into()),
        Source::Png(_) => Err(Error::Limit),
        #[cfg(target_arch = "wasm32")]
        Source::File(file) => {
            let over = if limit == MAX_FILE {
                Error::TooLarge
            } else {
                Error::Limit
            };
            let length = js_sys::Reflect::get(file, &wasm_bindgen::JsValue::from_str("size"))
                .ok()
                .and_then(|value| value.as_f64())
                .ok_or(Error::Unreadable)?;
            if length > limit as f64 {
                return Err(over);
            }
            let buffer = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                .await
                .map_err(|_| Error::Unreadable)?;
            let bytes = js_sys::Uint8Array::new(&buffer);
            if bytes.length() as usize > limit {
                return Err(over);
            }
            Ok(bytes.to_vec().into())
        }
    }
}

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, closure::Closure};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn pathless_document_keeps_its_name_and_respects_the_remaining_budget() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let offer = document_offer(rune::file_dialog::FileHandle::from_bytes(
            "note.txt", b"abc",
        ));
        assert_eq!(offer.name, "note.txt");
        assert_eq!(offer.mime, "text/plain");
        assert!(matches!(
            runtime.block_on(read(&offer.source, 2)),
            Err(Error::Limit)
        ));
        assert_eq!(&*runtime.block_on(read(&offer.source, 3)).unwrap(), b"abc");
    }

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

#[cfg(target_arch = "wasm32")]
pub struct Choice {
    pub scope: std::rc::Rc<()>,
    input: web_sys::HtmlInputElement,
    change: Closure<dyn FnMut(web_sys::Event)>,
    cancel: Closure<dyn FnMut(web_sys::Event)>,
    pub result: codenomad_client::Receiver<Vec<Offer>>,
}

#[cfg(target_arch = "wasm32")]
impl Choice {
    fn open(wake: rune::Waker, scope: std::rc::Rc<()>) -> Option<Self> {
        let document = web_sys::window()?.document()?;
        let input = document
            .create_element("input")
            .ok()?
            .dyn_into::<web_sys::HtmlInputElement>()
            .ok()?;
        input.set_type("file");
        input.set_multiple(true);
        input.set_hidden(true);
        let (out, result) = codenomad_client::bounded(1);
        let cancel = {
            let out = out.clone();
            let wake = wake.clone();
            Closure::new(move |_: web_sys::Event| {
                if out.try_send(Vec::new()).is_ok() {
                    wake();
                }
            })
        };
        let change = {
            let input = input.clone();
            Closure::new(move |_: web_sys::Event| {
                let offers = input
                    .files()
                    .into_iter()
                    .flat_map(|files| {
                        (0..files.length().min((MAX_FILES + 1) as u32))
                            .filter_map(move |index| files.get(index))
                    })
                    .map(|source| {
                        let mime = source.type_();
                        Offer {
                            name: source.name(),
                            mime: if mime.is_empty() {
                                "application/octet-stream".into()
                            } else {
                                mime
                            },
                            source: Source::File(source),
                        }
                    })
                    .collect();
                if out.try_send(offers).is_ok() {
                    wake();
                }
            })
        };
        let choice = Self {
            scope,
            input,
            change,
            cancel,
            result,
        };
        choice
            .input
            .add_event_listener_with_callback("change", choice.change.as_ref().unchecked_ref())
            .ok()?;
        choice
            .input
            .add_event_listener_with_callback("cancel", choice.cancel.as_ref().unchecked_ref())
            .ok()?;
        document.body()?.append_child(&choice.input).ok()?;
        choice.input.show_picker().ok()?;
        Some(choice)
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for Choice {
    fn drop(&mut self) {
        let _ = self
            .input
            .remove_event_listener_with_callback("change", self.change.as_ref().unchecked_ref());
        let _ = self
            .input
            .remove_event_listener_with_callback("cancel", self.cancel.as_ref().unchecked_ref());
        self.input.remove();
    }
}
