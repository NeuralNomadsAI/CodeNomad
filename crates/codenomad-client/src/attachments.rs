use crate::{
    backend::{Backend, read_json_limited},
    content::{Picture, PictureSource, Reference, decode_user_file},
    history::{Result, valid_id},
};
use futures_lite::StreamExt;
use std::sync::Arc;

pub const MAX_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const USER_FILES_REFERENCE: &str = "reference-v1";

impl Backend {
    /// The files of user message `message`, in order, with the pictures OpenCode stored for it,
    /// which may re-encode what was sent. Other files keep their place without a source. It fails
    /// while OpenCode still queues the message.
    pub async fn message_pictures(&self, message: &str) -> Result<Vec<Picture>> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) || !valid_id(message) {
            return Err("invalid message identity".into());
        }
        let response = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/session/{}/message/{message}",
                self.base, self.workspace, self.session
            ))
            .send()
            .await?
            .error_for_status()?;
        // The route returns the message's files inline.
        let body = read_json_limited(response, 2 * crate::prompt::MAX_BODY_BYTES).await?;
        let row = body.get("data").unwrap_or(&body);
        if row["type"] != "user" || row["id"] != message {
            return Err("unexpected message".into());
        }
        let files = row["files"].as_array().into_iter().flatten().enumerate();
        files
            .map(|(index, value)| {
                let file = decode_user_file(message, index, value)?;
                Ok(Picture {
                    name: file.name,
                    mime: file.mime,
                    source: file.picture.unwrap_or(PictureSource::Unavailable),
                })
            })
            .collect()
    }

    pub async fn attachment_bytes(&self, reference: &Reference) -> Result<Arc<Vec<u8>>> {
        if !valid_id(&self.workspace)
            || !valid_id(&self.session)
            || !valid_id(&reference.message)
            || reference.ordinal >= crate::history::MESSAGE_BYTES
            || !crate::content::attachment_digest(&reference.sha256)
        {
            return Err("invalid attachment identity".into());
        }
        let response = self
            .client
            .get(format!(
                "{}api/workspaces/{}/session-attachment/{}/{}/{}/{}",
                self.base,
                self.workspace,
                self.session,
                reference.message,
                reference.ordinal,
                reference.sha256
            ))
            .send()
            .await?
            .error_for_status()?;
        if response.status() != reqwest::StatusCode::OK {
            return Err("unexpected attachment response".into());
        }
        if !response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.split(';').next() == Some("application/octet-stream"))
        {
            return Err("invalid attachment content type".into());
        }
        if response
            .content_length()
            .is_some_and(|size| size > MAX_ATTACHMENT_BYTES as u64)
        {
            return Err("attachment body exceeds its bound".into());
        }
        let mut bytes = Vec::with_capacity(response.content_length().unwrap_or(0) as usize);
        let mut chunks = response.bytes_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            if chunk.len() > MAX_ATTACHMENT_BYTES - bytes.len() {
                return Err("attachment body exceeds its bound".into());
            }
            let needed = bytes.len() + chunk.len();
            if needed > bytes.capacity() {
                let capacity = needed.max(bytes.capacity() * 2).min(MAX_ATTACHMENT_BYTES);
                bytes.reserve_exact(capacity - bytes.len());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Arc::new(bytes))
    }
}
