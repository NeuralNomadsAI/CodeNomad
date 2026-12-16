use super::{Backend, Error, Value};
use codenomad_client::settings::integrations::post_web_receipt;

pub(super) async fn post(
    backend: &Backend,
    url: &str,
    directory: &str,
    payload: &Value,
) -> Result<(u16, Option<Value>), Error> {
    post_web_receipt(backend, url, &[("directory", directory)], payload).await
}
