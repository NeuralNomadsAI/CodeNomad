use crate::{backend::Backend, prompt::PromptError};
use serde_json::{Value, json};

const MAX_REFUSAL_BYTES: usize = 16 * 1024;

#[derive(Debug)]
pub struct CommandError {
    pub kind: PromptError,
    pub message: Option<String>,
}

impl From<PromptError> for CommandError {
    fn from(kind: PromptError) -> Self {
        Self {
            kind,
            message: None,
        }
    }
}

fn refusal_message(body: &Value) -> Option<String> {
    [
        &body["data"]["message"],
        &body["body"]["message"],
        &body["error"]["message"],
        &body["error"],
        &body["message"],
        body,
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|message| !message.is_empty())
    .map(|message| message.chars().take(4096).collect())
}

impl Backend {
    pub async fn prompt_command(&self, name: &str, text: &str) -> Result<(), PromptError> {
        self.command(name, text, false)
            .await
            .map_err(|error| error.kind)
    }

    pub(crate) async fn command(
        &self,
        name: &str,
        text: &str,
        details: bool,
    ) -> Result<(), CommandError> {
        if self.client.server_identity_mismatch()
            || !crate::history::valid_id(&self.workspace)
            || !crate::history::valid_id(&self.session)
            || name.is_empty()
            || name.len() > 1024
            || name.chars().any(char::is_whitespace)
            || text.len() > 128 * 1024
        {
            return Err(PromptError::Rejected.into());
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
                let kind = crate::backend::classify_http_error(
                    response.status().as_u16(),
                    crate::backend::before_dispatch(&response),
                );
                let message = if details && response.status() != reqwest::StatusCode::UNAUTHORIZED {
                    crate::backend::read_json_limited(response, MAX_REFUSAL_BYTES)
                        .await
                        .ok()
                        .as_ref()
                        .and_then(refusal_message)
                } else {
                    None
                };
                Err(CommandError { kind, message })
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
                let kind = crate::backend::classify_http_error(
                    receipt.response.status(),
                    receipt.before_dispatch(),
                );
                let message = if details && receipt.response.status() != 401 {
                    receipt
                        .read_json_limited(MAX_REFUSAL_BYTES)
                        .await
                        .as_ref()
                        .and_then(refusal_message)
                } else {
                    None
                };
                Err(CommandError { kind, message })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_command_refusal_preserves_the_public_message() {
        assert_eq!(
            refusal_message(
                &json!({"data":{"message":" No active goal to pause. "},"message":"Command failed"})
            )
            .as_deref(),
            Some("No active goal to pause.")
        );
        assert_eq!(refusal_message(&json!({"data":{"stack":"details"}})), None);
    }
}
