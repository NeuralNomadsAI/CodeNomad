mod closed_authority;
mod closed_projection;
mod deferred_close;
mod delivery;
mod fallback_exact_2d;
mod fallback_packing;
mod probe_catalogue;
mod probe_epochs;
mod recovery;
mod restored_probes;

use super::*;

fn closed(session: &str, text: &str) -> Workspace {
    let mut w = workspace(session, text);
    w.backend_id = Some("external".into());
    w.server_id = Some("trial-server".into());
    w
}

fn reopen(s: &mut State) {
    s.workspace.as_mut().unwrap().entries[0] = entry("tab-0".into(), Tab::Blank);
    opened(
        s,
        &Project {
            id: "reopened".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
}
