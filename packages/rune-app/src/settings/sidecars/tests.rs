use super::*;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod audit;
mod load_sync;
#[cfg(not(target_arch = "wasm32"))]
mod reconcile;
#[cfg(not(target_arch = "wasm32"))]
mod section_view;
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::bounded;
use codenomad_client::{sidecars::SideCarStatus, transport::WorkspaceEvent};

#[cfg(not(target_arch = "wasm32"))]
fn complete_read(items: Vec<SideCar>) -> LoadOutcome {
    Ok(sidecars::Catalog {
        items,
        complete: true,
    })
}
