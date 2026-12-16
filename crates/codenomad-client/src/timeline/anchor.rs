use crate::{
    backend::{Backend, WindowMetadata},
    history::{Page, Result, Row, valid_id},
};
use serde_json::json;

/// The transcript owns publication and positioning; locating a target never writes its state.
#[derive(Debug)]
pub enum AnchorWindow {
    Resident,
    Loaded(Page),
}

impl Backend {
    /// Resolve a navigation target with at most one bounded read and no fallback scan.
    pub async fn resolve_anchor(&self, message: &str, resident: &[Row]) -> Result<AnchorWindow> {
        let (window, errors) = self.read_anchor(message, resident).await?;
        errors.publish(self);
        Ok(window)
    }

    pub(super) async fn read_anchor(
        &self,
        message: &str,
        resident: &[Row],
    ) -> Result<(AnchorWindow, WindowMetadata)> {
        if !valid_id(message) || !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err("invalid history anchor scope".into());
        }
        if resident.iter().any(|row| row.id == message) {
            return Ok((AnchorWindow::Resident, WindowMetadata::default()));
        }
        let (page, errors) = self
            .read_window(json!({"kind":"around","messageID":message}))
            .await?;
        if !page.rows.iter().any(|row| row.id == message) {
            return Err("requested history anchor is missing from its window".into());
        }
        Ok((AnchorWindow::Loaded(page), errors))
    }
}
