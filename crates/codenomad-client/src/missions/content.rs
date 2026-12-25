//! The long texts of a Mission, one whole text per `missions/v3/{mission}/text` read.
mod markdown_pages;
#[cfg(test)]
mod tests;

pub use markdown_pages::{MarkdownPage, READER_PAGE_SIZE, markdown_page, page_count, utf16_len};

use super::directory::panel_id;
use crate::{
    backend::{Backend, read_json_typed_limited},
    history::{Result, valid_id},
    runtime::timeout,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::time::Duration;

/// SHA-256 of the text's UTF-16LE code units, base64url without padding. It names saved per-project state.
pub fn content_digest(text: &str) -> String {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 2048];
    let mut written = 0;
    for unit in text.encode_utf16() {
        buffer[written..written + 2].copy_from_slice(&unit.to_le_bytes());
        written += 2;
        if written == buffer.len() {
            hash.update(buffer);
            written = 0;
        }
    }
    hash.update(&buffer[..written]);
    URL_SAFE_NO_PAD.encode(hash.finalize())
}

const TEXT_MAX_BYTES: usize = 8 * 1024 * 1024;
const TEXT_TIMEOUT: Duration = Duration::from_secs(30);

/// The length, in UTF-16 units, of a text the text read can answer.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
pub struct BodyDescriptor {
    pub characters: u64,
}

/// One result of a step's `reports` history.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullTaskReport {
    pub id: String,
    pub outcome: super::detail::ReportOutcome,
    #[serde(default)]
    pub late: bool,
    pub created_at: u64,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub next: Vec<String>,
    #[serde(default)]
    pub artifact: Option<serde_json::Value>,
}

/// A text of the Mission, of one of its steps or of a result.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ContentSelector {
    Mission { field: String },
    Task { step: String, field: String },
    Report { report_id: String, field: String },
}

impl ContentSelector {
    pub fn mission(field: impl Into<String>) -> Self {
        Self::Mission {
            field: field.into(),
        }
    }

    pub fn task(step: impl Into<String>, field: impl Into<String>) -> Self {
        Self::Task {
            step: step.into(),
            field: field.into(),
        }
    }

    pub fn report(report_id: impl Into<String>, field: impl Into<String>) -> Self {
        Self::Report {
            report_id: report_id.into(),
            field: field.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContentOutcome {
    /// Evidence, next steps, artifacts and a history keep the server's JSON.
    Text {
        revision: u64,
        text: String,
    },
    Missing,
    AuthExpired,
}

#[derive(Deserialize)]
struct Answer {
    revision: u64,
    content: Box<RawValue>,
}

impl Backend {
    pub async fn mission_text(
        &self,
        mission_id: &str,
        selector: &ContentSelector,
    ) -> Result<ContentOutcome> {
        if !valid_id(&self.workspace) || !panel_id(mission_id) {
            return Err("invalid Mission text request".into());
        }
        let (field, owner) = match selector {
            ContentSelector::Mission { field } => (field, None),
            ContentSelector::Task { step, field } => (field, Some(("step", step))),
            ContentSelector::Report { report_id, field } => (field, Some(("result", report_id))),
        };
        let mut url = Url::parse(&self.base)?;
        url.path_segments_mut()
            .map_err(|()| "invalid backend URL")?
            .pop_if_empty()
            .extend([
                "api",
                "workspaces",
                &self.workspace,
                "missions",
                "v3",
                mission_id,
                "text",
            ]);
        url.query_pairs_mut()
            .append_pair("field", field)
            .extend_pairs(owner);
        timeout(TEXT_TIMEOUT, self.read_text(url, field))
            .await
            .ok_or("Mission text request timed out")?
    }

    async fn read_text(&self, url: Url, field: &str) -> Result<ContentOutcome> {
        let response = self.client.get(url).send().await?;
        match response.status().as_u16() {
            401 => return Ok(ContentOutcome::AuthExpired),
            404 => return Ok(ContentOutcome::Missing),
            _ => {}
        }
        let answer: Answer =
            read_json_typed_limited(response.error_for_status()?, TEXT_MAX_BYTES).await?;
        let raw = answer.content.get();
        let text = if matches!(field, "evidence" | "next" | "artifact" | "reports") {
            raw.to_owned()
        } else {
            serde_json::from_str(raw)?
        };
        Ok(ContentOutcome::Text {
            revision: answer.revision,
            text,
        })
    }
}
