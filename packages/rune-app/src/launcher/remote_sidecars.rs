//! The SideCars a browsed saved server registered, listed through the local host's relay and
//! shown as that server's preview content.
use super::Launcher;
use crate::{backend::Backend, history::Result};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    runtime::{Instant, until_closed},
    sidecars::SideCar,
};
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct RemoteSideCars {
    /// The connection generation the list belongs to.
    generation: Option<u64>,
    items: Vec<SideCar>,
    flight: Option<Receiver<Result<Vec<SideCar>>>>,
    next_read: Option<Instant>,
}

impl RemoteSideCars {
    fn finish(&mut self, now: Instant) -> bool {
        let Some(flight) = &self.flight else {
            return false;
        };
        let result = flight.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return false;
        }
        self.flight = None;
        self.next_read = Some(now + REFRESH);
        if let Ok(Ok(items)) = result
            && self.items != items
        {
            self.items = items;
            return true;
        }
        false
    }

    fn due(&self, now: Instant) -> bool {
        self.flight.is_none() && self.next_read.is_none_or(|next| now >= next)
    }
}

/// The browsed saved server's connection, when its SideCars can be listed.
pub(crate) fn browsed_server(l: &Launcher) -> Option<&Backend> {
    l.saved_server.as_ref()?;
    l.connection.as_ref().filter(|backend| {
        !l.authentication_required
            && backend.client.relayed()
            && backend.client.supports("sidecars")
    })
}

/// The browsed saved server's last complete SideCar list.
pub(crate) fn items(l: &Launcher) -> &[SideCar] {
    if browsed_server(l).is_some() && l.remote_sidecars.generation == Some(l.connection_generation)
    {
        &l.remote_sidecars.items
    } else {
        &[]
    }
}

pub(super) fn poll(
    l: &mut Launcher,
    visible: bool,
    wake: &codenomad_client::Wake,
    tx: &mut rune::Tx,
) -> bool {
    let generation = l.connection_generation;
    let backend = browsed_server(l).filter(|_| visible).cloned();
    let list = &mut l.remote_sidecars;
    let scope = backend.as_ref().map(|_| generation);
    let mut changed = false;
    if list.generation != scope {
        changed = !list.items.is_empty();
        *list = RemoteSideCars {
            generation: scope,
            ..Default::default()
        };
    }
    let Some(backend) = backend else {
        return changed;
    };
    let now = Instant::now();
    changed |= list.finish(now);
    if list.due(now) {
        let (out, rx) = bounded(1);
        list.flight = Some(rx);
        let wake = wake.clone();
        crate::platform::spawn(async move {
            if let Some(result) =
                until_closed(&out, codenomad_client::sidecars::list(&backend)).await
            {
                let _ = out.send(result).await;
                wake();
            }
        });
    } else if list.flight.is_none()
        && let Some(next) = list.next_read
    {
        tx.wake_after(next.saturating_duration_since(now));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenomad_client::sidecars::SideCarStatus;

    #[test]
    fn stopped_sidecar_can_run_on_the_same_browse_connection() {
        let mut list = RemoteSideCars {
            generation: Some(12),
            ..Default::default()
        };
        let mut docs = SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 8765,
            insecure: true,
            prefix_mode: Default::default(),
            status: SideCarStatus::Stopped,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let start = Instant::now();
        let publish = |list: &mut RemoteSideCars, now, result| {
            assert!(list.due(now));
            let (out, rx) = bounded(1);
            list.flight = Some(rx);
            assert!(!list.due(now));
            out.try_send(result).unwrap();
            list.finish(now)
        };
        assert!(publish(&mut list, start, Ok(vec![docs.clone()])));
        assert!(!list.items[0].status.is_running());
        assert!(!list.due(start));
        assert!(!publish(
            &mut list,
            start + REFRESH,
            Err("temporary failure".into())
        ));
        assert_eq!(list.items, [docs.clone()]);
        docs.status = SideCarStatus::Running;
        assert!(publish(&mut list, start + REFRESH * 2, Ok(vec![docs])));
        assert!(list.items[0].status.is_running());
        assert_eq!(list.generation, Some(12));
    }
}
