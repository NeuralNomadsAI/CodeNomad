use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub enum Error {
    TooLarge,
    Limit,
    Unreadable,
}

pub enum Source {
    #[cfg(not(target_arch = "wasm32"))]
    Document(rune::file_dialog::FileHandle),
    #[cfg(target_arch = "wasm32")]
    File(web_sys::File),
    Png(rune::clipboard::ClipboardImage),
}

pub struct Offer {
    pub name: String,
    pub mime: String,
    pub source: Source,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn document_offer(file: rune::file_dialog::FileHandle) -> Offer {
    Offer {
        name: file.name().into(),
        mime: super::device_file::mime(std::path::Path::new(file.name())).into(),
        source: Source::Document(file),
    }
}

/// The bytes of one file chosen in `pick_file`, refused above `limit`.
pub async fn read_picked(
    file: rune::file_dialog::FileHandle,
    limit: usize,
) -> Result<Arc<[u8]>, Error> {
    #[cfg(target_arch = "wasm32")]
    let source = Source::File(
        file.js_file()
            .and_then(|value| value.dyn_into::<web_sys::File>().ok())
            .ok_or(Error::Unreadable)?,
    );
    #[cfg(not(target_arch = "wasm32"))]
    let source = Source::Document(file);
    read(&source, limit, limit).await
}

pub async fn read(source: &Source, limit: usize, max_file: usize) -> Result<Arc<[u8]>, Error> {
    let limit = limit.min(max_file);
    match source {
        #[cfg(not(target_arch = "wasm32"))]
        Source::Document(file) => super::device_file::read(file.clone(), limit, max_file).await,
        Source::Png(image) if image.png().len() <= limit => Ok(image.png().into()),
        Source::Png(_) => Err(Error::Limit),
        #[cfg(target_arch = "wasm32")]
        Source::File(file) => {
            let over = if limit == max_file {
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

/// The offer of a browser `File`.
#[cfg(target_arch = "wasm32")]
fn file_offer(source: web_sys::File) -> Offer {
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
}

/// The offers of pasted or dropped files, from the `File` behind each of Rune's handles.
#[cfg(target_arch = "wasm32")]
pub fn handle_offers(
    files: impl Iterator<Item = Option<wasm_bindgen::JsValue>>,
) -> impl Iterator<Item = Offer> {
    files
        .filter_map(|file| file?.dyn_into::<web_sys::File>().ok())
        .map(file_offer)
}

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
            runtime.block_on(read(&offer.source, 2, 5 * 1024 * 1024)),
            Err(Error::Limit)
        ));
        assert_eq!(
            &*runtime
                .block_on(read(&offer.source, 3, 5 * 1024 * 1024))
                .unwrap(),
            b"abc"
        );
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
    pub fn open(wake: rune::Waker, scope: std::rc::Rc<()>, max_files: usize) -> Option<Self> {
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
                        (0..files.length().min((max_files + 1) as u32))
                            .filter_map(move |index| files.get(index))
                    })
                    .map(file_offer)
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
