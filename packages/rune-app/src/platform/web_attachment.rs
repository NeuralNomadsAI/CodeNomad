use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, Blob, BlobPropertyBag, HtmlAnchorElement, RequestInit, Response, Url,
};

pub(crate) type FileCopy = Blob;

struct Fetch(AbortController);

impl Drop for Fetch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// WebKit can save an HTTP error page under the requested name. Check the
/// response first and let the browser hold the bytes outside Wasm memory.
pub(crate) async fn fetch_copy(
    backend: &crate::backend::Backend,
    directory: &str,
    path: &str,
) -> Result<FileCopy, JsValue> {
    let url = backend
        .file_download_url(directory, path)
        .map_err(|_| "invalid file")?;
    let window = web_sys::window().ok_or("window unavailable")?;
    let fetch = Fetch(AbortController::new()?);
    let init = RequestInit::new();
    init.set_signal(Some(&fetch.0.signal()));
    let response: Response = JsFuture::from(window.fetch_with_str_and_init(url.as_str(), &init))
        .await?
        .dyn_into()?;
    if response.status() != 200 {
        return Err("download failed".into());
    }
    JsFuture::from(response.blob()?).await?.dyn_into()
}

pub fn download(name: &str, bytes: &[u8]) -> Result<(), JsValue> {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let options = BlobPropertyBag::new();
    options.set_type("application/octet-stream");
    download_blob(
        name,
        &Blob::new_with_u8_array_sequence_and_options(&parts, &options)?,
    )
}

pub(crate) fn download_blob(name: &str, blob: &Blob) -> Result<(), JsValue> {
    let url = Url::create_object_url_with_blob(blob)?;
    let result = download_url(name, &url);
    crate::platform::spawn(async move {
        crate::platform::sleep(std::time::Duration::ZERO).await;
        let _ = Url::revoke_object_url(&url);
    });
    result
}

fn download_url(name: &str, url: &str) -> Result<(), JsValue> {
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("document unavailable")?;
    let body = document.body().ok_or("document body unavailable")?;
    let link = document
        .create_element("a")?
        .dyn_into::<HtmlAnchorElement>()?;
    link.set_href(url);
    link.set_download(name);
    link.set_hidden(true);
    body.append_child(&link)?;
    link.click();
    link.remove();
    Ok(())
}
