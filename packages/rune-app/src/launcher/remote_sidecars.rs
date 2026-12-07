//! The SideCars a browsed saved server registered, listed through the local host's relay and
//! shown as that server's preview content.
use super::Launcher;
use crate::{backend::Backend, history::Result};
use codenomad_client::{Receiver, TryRecvError, bounded, sidecars::SideCar};

#[derive(Default)]
pub(crate) struct RemoteSideCars {
    /// The connection generation the list belongs to.
    generation: Option<u64>,
    items: Vec<SideCar>,
    flight: Option<Receiver<Result<Vec<SideCar>>>>,
}

/// The browsed saved server's connection, when its SideCars can be listed.
pub(crate) fn browsed_server(l: &Launcher) -> Option<&Backend> {
    l.saved_server.as_ref()?;
    l.connection
        .as_ref()
        .filter(|backend| !l.authentication_required && backend.client.relayed())
}

/// The browsed saved server's SideCars, read once per connection.
pub(crate) fn items(l: &Launcher) -> &[SideCar] {
    if browsed_server(l).is_some() && l.remote_sidecars.generation == Some(l.connection_generation)
    {
        &l.remote_sidecars.items
    } else {
        &[]
    }
}

pub(super) fn poll(l: &mut Launcher, wake: &codenomad_client::Wake) -> bool {
    let generation = l.connection_generation;
    let Some(backend) = browsed_server(l).cloned() else {
        let list = &mut l.remote_sidecars;
        let changed = !list.items.is_empty();
        *list = RemoteSideCars::default();
        return changed;
    };
    let list = &mut l.remote_sidecars;
    if list.generation != Some(generation) {
        list.generation = Some(generation);
        list.items.clear();
        let (out, rx) = bounded(1);
        list.flight = Some(rx);
        let wake = wake.clone();
        crate::platform::spawn(async move {
            let _ = out
                .send(codenomad_client::sidecars::list(&backend).await)
                .await;
            wake();
        });
        return true;
    }
    match list.flight.as_ref().map(Receiver::try_recv) {
        Some(Ok(result)) => {
            list.flight = None;
            // An unreachable or older server lists none.
            list.items = result.unwrap_or_default();
            true
        }
        Some(Err(TryRecvError::Closed)) => {
            list.flight = None;
            false
        }
        _ => false,
    }
}
