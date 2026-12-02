//! Bounded native control contracts. Credentials and model configuration never enter display models.
use std::time::Duration;

mod actions;
mod control;
mod decode;
mod forms;
mod pending_accumulator;
mod pending_scan;
mod types;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use decode::{forms, models, models_with_providers, permissions};
pub use types::{
    Action, Form, FormLocation, FormOwner, FormReplyOutcome, FormsSnapshot, Model, ModelLimit,
    Permission, PermissionDiff, PermissionDiffPath, Snapshot, ToolSource,
};

const CONTROL_READ_BUDGET: Duration = Duration::from_secs(15);
const GLOBAL_FORMS_BUDGET: Duration = Duration::from_secs(35);
