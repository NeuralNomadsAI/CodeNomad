use super::{Backend, Error, Value};
use js_sys::{Reflect, Uint8Array};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, Headers, ReadableStreamDefaultReader, Request, RequestCredentials,
    RequestInit, Response,
};

const BODY_LIMIT: usize = 1024 * 1024;
const TIMEOUT_MS: i32 = codenomad_client::http::REQUEST_TIMEOUT.as_millis() as i32;

struct Deadline {
    window: web_sys::Window,
    abort: AbortController,
    timer: i32,
    _cancel: Closure<dyn FnMut()>,
}

impl Drop for Deadline {
    fn drop(&mut self) {
        self.window.clear_timeout_with_handle(self.timer);
        self.abort.abort();
    }
}

pub(super) async fn post(
    _: &Backend,
    url: &str,
    directory: &str,
    payload: &Value,
) -> Result<(u16, Option<Value>), Error> {
    let window = web_sys::window().ok_or(Error::Failed)?;
    let abort = AbortController::new().map_err(|_| Error::Failed)?;
    let cancel = {
        let abort = abort.clone();
        Closure::wrap(Box::new(move || abort.abort()) as Box<dyn FnMut()>)
    };
    let timer = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            cancel.as_ref().unchecked_ref(),
            TIMEOUT_MS,
        )
        .map_err(|_| Error::Failed)?;
    let deadline = Deadline {
        window,
        abort,
        timer,
        _cancel: cancel,
    };

    let url = format!(
        "{url}?directory={}",
        utf8_percent_encode(directory, NON_ALPHANUMERIC)
    );
    let headers = Headers::new().map_err(|_| Error::Failed)?;
    headers
        .set("content-type", "application/json")
        .map_err(|_| Error::Failed)?;
    headers
        .set("cache-control", "no-store")
        .map_err(|_| Error::Failed)?;
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&payload.to_string()));
    init.set_signal(Some(&deadline.abort.signal()));
    Reflect::set(&init, &"redirect".into(), &"error".into()).map_err(|_| Error::Failed)?;
    let request = Request::new_with_str_and_init(&url, &init).map_err(|_| Error::Failed)?;
    let response = JsFuture::from(deadline.window.fetch_with_request(&request))
        .await
        .and_then(JsCast::dyn_into::<Response>)
        .map_err(|_| Error::Failed)?;
    Ok((response.status(), read_receipt(&response).await))
}

async fn read_receipt(response: &Response) -> Option<Value> {
    let reader = response
        .body()?
        .get_reader()
        .dyn_into::<ReadableStreamDefaultReader>()
        .ok()?;
    let mut bytes = Vec::new();
    loop {
        let part = JsFuture::from(reader.read()).await.ok()?;
        if Reflect::get(&part, &"done".into()).ok()?.as_bool() == Some(true) {
            return serde_json::from_slice(&bytes).ok();
        }
        let chunk = Reflect::get(&part, &"value".into())
            .ok()?
            .dyn_into::<Uint8Array>()
            .ok()?;
        if chunk.length() as usize > BODY_LIMIT.saturating_sub(bytes.len()) {
            let _ = reader.cancel();
            return None;
        }
        bytes.extend(chunk.to_vec());
    }
}
