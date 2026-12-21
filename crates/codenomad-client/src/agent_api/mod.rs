//! Bounded native control contracts. Credentials and model configuration never enter display models.
use std::time::Duration;

mod actions;
mod control;
mod decode;
mod forms;
mod pending_accumulator;
mod pending_scan;
mod saved_permissions;
mod types;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use crate::agent_permissions::PermissionList;
pub use crate::agent_permissions::review_projection::{
    ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationReview,
    AutomationTrigger, PermissionReviewDetail,
};
pub use decode::{forms, models, models_with_providers, permissions};
pub use saved_permissions::{
    MAX_SAVED_PERMISSIONS_ITEMS, SavedPermission, SavedPermissions, SavedPermissionsError,
};
pub use types::{
    Action, Form, FormKind, FormLocation, FormOwner, FormReplyOutcome, FormsSnapshot, Model,
    ModelLimit, Permission, PermissionDiff, PermissionDiffPath, PermissionReview, Snapshot,
    ToolSource,
};

const CONTROL_READ_BUDGET: Duration = Duration::from_secs(15);
const GLOBAL_FORMS_BUDGET: Duration = Duration::from_secs(35);

pub(crate) fn confirm_control(response: reqwest::Response) -> crate::history::Result<()> {
    // Keep typed HTTP errors (including authentication failures); redirects are unconfirmed.
    if !response.error_for_status()?.status().is_success() {
        return Err("unconfirmed control response".into());
    }
    Ok(())
}
