//! Missions: the engine of the server and the workspace-fenced HTTP routes of the application.
pub mod engine;
mod inventory;
pub mod time_zone;
mod v2_compat;
mod v2_compat_calendars;
mod v2_compat_content;
mod v3_reads;
mod v3_routes;
mod v3_rpc;

use axum::Router;

use crate::Shared;

pub fn routes() -> Router<Shared> {
    v3_routes::routes().merge(v2_compat::routes())
}
