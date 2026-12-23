//! Session-scoped `/automation` read and mutation routes:
//! - `GET /api/workspaces/{id}/sessions/{session}/automations`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/pause`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/resume`
//! - `POST /api/workspaces/{id}/sessions/{session}/automations/{automation}/run`
//! - `PATCH /api/workspaces/{id}/sessions/{session}/automations/{automation}`
//! - `DELETE /api/workspaces/{id}/sessions/{session}/automations/{automation}`
//! - `DELETE /api/workspaces/{id}/sessions/{session}/automations/done`
//! Mirrors `packages/server/src/server/routes/session-automations.ts` and
//! `packages/server/src/opencode/automation-contract.ts`.

mod edit;
mod mutations;
mod ownership;
mod projection;
mod read;
#[cfg(test)]
mod tests;
mod upstream;

pub(crate) use edit::edit;
pub(crate) use mutations::{delete, delete_done, pause, resume, run};
pub(crate) use read::list;
