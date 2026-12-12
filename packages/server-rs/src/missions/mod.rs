//! Missions: thin workspace-fenced HTTP routes over the headless `codenomad.missions` v3 plugin.
pub mod activity;
mod inventory;
pub mod time_zone;
mod v2_compat;
mod v2_compat_calendars;
mod v2_compat_content;
mod v3_routes;
mod v3_rpc;

use axum::Router;

use crate::Shared;

pub fn routes() -> Router<Shared> {
    v3_routes::routes().merge(v2_compat::routes())
}
