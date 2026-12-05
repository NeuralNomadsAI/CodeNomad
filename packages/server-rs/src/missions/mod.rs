//! Missions: one-time runs, reads, and programmed Mission calendars, each a thin
//! admission in front of the native Missions plugin.
pub mod activity;
mod agent_control;
mod agent_read;
mod agent_settings;
mod bridge;
#[cfg(test)]
mod bridge_m8_tests;
pub mod calendars;
mod calendars_native;
#[cfg(test)]
mod calendars_tests;
mod cleanup;
pub mod configuration;
pub mod creation_admission;
pub mod family;
pub mod human_answer;
mod inputs;
mod prepare;
pub mod reads;
mod recovery;
pub mod run;
mod task_sessions;
pub mod time_zone;
pub(crate) mod wire;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post, put},
};

use crate::Shared;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/workspaces/{id}/missions", get(reads::list).post(run::create))
        .route("/api/missions/playbooks", get(run::playbooks))
        .route("/api/workspaces/{id}/missions/calendars", get(calendars::list))
        .route("/api/workspaces/{id}/missions/calendars/{calendar}", put(calendars::save).delete(calendars::delete))
        .route("/api/workspaces/{id}/missions/calendars/{calendar}/{action}", post(calendars::action))
        .route("/api/workspaces/{id}/missions/creation/{request}", get(run::creation_receipt))
        .route("/api/workspaces/{id}/missions/{mission}/control", post(run::control))
        .route("/api/workspaces/{id}/missions/{mission}/recover", post(run::recover))
        .route("/api/workspaces/{id}/missions/{mission}", get(reads::mission).patch(run::update).delete(run::delete))
        .route("/api/workspaces/{id}/missions/{mission}/admission", get(reads::admission))
        .route("/api/workspaces/{id}/missions/{mission}/content", get(reads::content))
        .route("/api/workspaces/{id}/missions/{mission}/tasks", get(reads::tasks))
        .route("/api/workspaces/{id}/missions/panel-page", post(reads::panel).layer(DefaultBodyLimit::max(16 * 1024)))
}
