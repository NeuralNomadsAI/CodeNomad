use codenomad_client::backend::Backend;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum PlacementServer {
    Attested(String),
    Address(String),
}

pub(crate) fn placement_server(backend: &Backend) -> PlacementServer {
    // The pinned identity continues to scope restrictions while the stream is down.
    match backend.client.server_identity() {
        Some(id) => PlacementServer::Attested(id.to_owned()),
        None => PlacementServer::Address(backend.base.clone()),
    }
}

pub(crate) fn can_reconcile_placement(backend: &Backend) -> bool {
    !backend.client.server_identity_mismatch()
        && !backend.client.attestation_revoked()
        && !backend.client.needs_capability_recheck()
        && !(backend.client.tracks_server_attestation()
            && backend.client.has_unattested_stream_drop())
}
