use super::{Backend, PrunePreview, Result};
use crate::Receiver;
use serde_json::json;
use std::collections::HashSet;

/// Pages of history a response is followed back through.
const PAGES: usize = 64;

impl Backend {
    /// What cleaning a response removes, oldest first: the tools and reasoning of the reply
    /// `message` and of the replies before it, back to the last text.
    ///
    /// The replies come from the server without `Message content`'s filter, whose window leaves out
    /// what is hidden. That window also bounds large rows, so it only orders them: each one is read
    /// as stored.
    pub async fn preview_response_prune(
        &self,
        message: &str,
        cancel: &Receiver<()>,
    ) -> Result<Vec<PrunePreview>> {
        let session_url = self.action_session()?;
        let around = json!({"kind":"around","messageID":message});
        let mut page = self.stored_page(around).await?;
        let at = page.rows.iter().position(|row| row.id == message);
        page.rows
            .truncate(at.ok_or("pruning selection changed")? + 1);
        let mut previews = Vec::new();
        let mut seen = HashSet::new();
        let mut pages = 0;
        'response: loop {
            let known = seen.len();
            for row in page.rows.iter().rev() {
                // A page repeats the row it continues from.
                if !seen.insert(row.id.clone()) {
                    continue;
                }
                let own = row.id == message;
                // Instructions added in the middle of a response do not end it.
                if !own && row.role == "system" {
                    continue;
                }
                if !own && (row.role != "assistant" || !row.completed) {
                    break 'response;
                }
                if cancel.is_closed() {
                    return Err("pruning cancelled".into());
                }
                let content = self.stored_content(&session_url, &row.id).await?;
                // An earlier reply's last text ends the response: only what follows it goes.
                let text = content.iter().rposition(|part| {
                    part["type"] == "text"
                        && part["text"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty())
                });
                let text = text.filter(|_| !own);
                let from = text.map_or(0, |at| at + 1);
                if content[from..]
                    .iter()
                    .any(|part| matches!(part["type"].as_str(), Some("tool" | "reasoning")))
                {
                    let preview = self.preview_message_prune(&row.id).await?;
                    previews.push(preview.keep_from(&content, from)?);
                }
                if text.is_some() {
                    break 'response;
                }
            }
            let Some(older) = page.older.take() else {
                break;
            };
            pages += 1;
            if seen.len() == known || pages == PAGES {
                return Err("response too long to clean".into());
            }
            page = self.stored_page(older).await?;
        }
        if previews.is_empty() {
            return Err("pruning selection changed".into());
        }
        previews.reverse();
        Ok(previews)
    }
}
