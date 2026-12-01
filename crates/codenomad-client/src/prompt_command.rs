use crate::{backend::Backend, prompt::PromptError};
use serde_json::json;

impl Backend {
    pub async fn prompt_command(&self, name: &str, text: &str) -> Result<(), PromptError> {
        if self.client.server_identity_mismatch()
            || !crate::history::valid_id(&self.workspace)
            || !crate::history::valid_id(&self.session)
            || name.is_empty()
            || name.len() > 1024
            || name.chars().any(char::is_whitespace)
            || text.len() > 128 * 1024
        {
            return Err(PromptError::Rejected);
        }
        let body = json!({"name":name,"text":text,"delivery":"steer"});
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut request = self
                .client
                .post(format!(
                    "{}workspaces/{}/instance/api/session/{}/command",
                    self.base, self.workspace, self.session
                ))
                .json(&body);
            if let Some(directory) = &self.session_directory {
                request = request.query(&[("directory", directory.as_str())]).header(
                    "x-codenomad-session-directory",
                    crate::backend::percent_encode_header(directory),
                );
            }
            let response = request
                .send()
                .await
                .map_err(|error| crate::backend::send_transport_error(&error))?;
            if response.status().is_success() {
                Ok(())
            } else {
                Err(crate::backend::classify_http_error(
                    response.status().as_u16(),
                    crate::backend::before_dispatch(&response),
                ))
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let body = serde_json::to_vec(&body).map_err(|_| PromptError::Rejected)?;
            let receipt = crate::prompt_browser::post(
                self,
                "command",
                &body,
                Some(crate::http::REQUEST_TIMEOUT),
            )
            .await?;
            if receipt.response.ok() {
                Ok(())
            } else {
                Err(crate::backend::classify_http_error(
                    receipt.response.status(),
                    receipt.before_dispatch(),
                ))
            }
        }
    }
}
