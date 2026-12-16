//! Browser input transport refuses redirects before Fetch can replay a POST.
use crate::{backend::Backend, prompt::PromptError};
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, Headers, Request, RequestCredentials, RequestInit, RequestRedirect, Response,
};

struct AbortOnDrop(AbortController);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct Receipt {
    pub(crate) response: Response,
    _abort: AbortOnDrop,
}

impl Receipt {
    pub(crate) fn before_dispatch(&self) -> bool {
        self.response
            .headers()
            .get(crate::backend::PRE_DISPATCH_HEADER)
            .ok()
            .flatten()
            .as_deref()
            == Some("1")
    }

    pub(crate) async fn read_json_limited(&self, limit: usize) -> Option<serde_json::Value> {
        use js_sys::{Reflect, Uint8Array};
        use web_sys::ReadableStreamDefaultReader;

        let reader = self
            .response
            .body()?
            .get_reader()
            .dyn_into::<ReadableStreamDefaultReader>()
            .ok()?;
        crate::runtime::timeout(Duration::from_secs(2), async {
            let mut out = Vec::new();
            loop {
                let chunk = JsFuture::from(reader.read()).await.ok()?;
                if Reflect::get(&chunk, &"done".into()).ok()?.as_bool()? {
                    return serde_json::from_slice(&out).ok();
                }
                let bytes = Reflect::get(&chunk, &"value".into())
                    .ok()?
                    .dyn_into::<Uint8Array>()
                    .ok()?;
                let len = bytes.length() as usize;
                let start = out.len();
                if len > limit.saturating_sub(start) {
                    return None;
                }
                out.resize(start + len, 0);
                bytes.copy_to(&mut out[start..]);
            }
        })
        .await
        .flatten()
    }
}

pub(crate) async fn post(
    backend: &Backend,
    action: &str,
    body: &[u8],
    timeout: Option<Duration>,
) -> Result<Receipt, PromptError> {
    let mut url = reqwest::Url::parse(&format!(
        "{}workspaces/{}/instance/api/session/{}/{action}",
        backend.base, backend.workspace, backend.session,
    ))
    .map_err(|_| PromptError::Rejected)?;
    let window = web_sys::window().ok_or(PromptError::Rejected)?;
    let abort = AbortOnDrop(AbortController::new().map_err(|_| PromptError::Rejected)?);
    let headers = Headers::new().map_err(|_| PromptError::Rejected)?;
    headers
        .set("Content-Type", "application/json")
        .map_err(|_| PromptError::Rejected)?;
    if let Some(proof) = backend.client.relay_authority(&url) {
        headers
            .set("x-codenomad-backend-authority", proof)
            .map_err(|_| PromptError::Rejected)?;
    }
    if let Some(directory) = &backend.session_directory {
        url.query_pairs_mut().append_pair("directory", directory);
        headers
            .set(
                "x-codenomad-session-directory",
                &crate::backend::percent_encode_header(directory),
            )
            .map_err(|_| PromptError::Rejected)?;
    }
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_headers(&headers);
    init.set_body(&js_sys::Uint8Array::from(body));
    init.set_signal(Some(&abort.0.signal()));
    init.set_redirect(RequestRedirect::Error);
    let request =
        Request::new_with_str_and_init(url.as_str(), &init).map_err(|_| PromptError::Rejected)?;
    let fetch = JsFuture::from(window.fetch_with_request(&request));
    let result = if let Some(timeout) = timeout {
        crate::runtime::timeout(timeout, fetch)
            .await
            .ok_or(PromptError::Unconfirmed)?
    } else {
        fetch.await
    };
    let response = result
        .and_then(JsCast::dyn_into)
        .map_err(|_| PromptError::Unconfirmed)?;
    Ok(Receipt {
        response,
        _abort: abort,
    })
}
