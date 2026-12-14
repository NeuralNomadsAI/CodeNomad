//! Status owns catalogue refreshes. Reuse the integration panel's conversation
//! operations against the rows it has already recognised for this checkout.
use super::{Backend, HostOffer, HostState, IntegrationsSnapshot, LoadState, Panel, platform};
use crate::settings::integrations::{RowAction, StateLine, state_line};
use codenomad_client::settings::integrations::IntegrationView;

#[derive(Default)]
pub(crate) struct Conversation(Option<Box<Panel>>);

impl Conversation {
    pub(crate) fn writing(&self) -> bool {
        self.0.as_ref().is_some_and(|p| p.mutation.is_some())
    }

    pub(crate) fn invalidate(&mut self) {
        if let Some(panel) = &mut self.0 {
            if panel.mutation.is_some() {
                // Retain an admitted write as a barrier, never as the new session's result.
                if panel.scope.is_some() {
                    panel.suspend();
                }
            } else {
                self.0 = None;
            }
        }
    }

    pub(crate) fn poll(
        &mut self,
        source: Option<(&Backend, &IntegrationsSnapshot)>,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        refresh: &mut bool,
        error: &mut Option<String>,
    ) -> bool {
        if source.is_none() {
            self.invalidate();
        }
        if let Some(panel) = &mut self.0 {
            let changed = panel.poll_details() | panel.poll_attach_probe();
            let settled = panel.poll_mutation();
            if panel.scope.is_some()
                && let Some(notice) = panel.notice.take()
            {
                *error = Some(notice.text);
            }
            if panel.due.is_some() || (settled && panel.scope.is_none()) {
                self.0 = None;
                *refresh = true;
                return true;
            }
            return changed || settled;
        }
        let Some((backend, snapshot)) = source else {
            return false;
        };
        let integrations = snapshot
            .integrations
            .iter()
            .filter(|entry| {
                super::native_binding(entry)
                    && entry
                        .status
                        .as_ref()
                        .and_then(|s| s.host.as_ref())
                        .is_none_or(|h| !matches!(h.state, HostState::Absent | HostState::Outdated))
            })
            .cloned()
            .collect::<Vec<_>>();
        if integrations.is_empty() {
            return false;
        }
        let mut panel = Box::new(Panel {
            scope: Some((
                backend.base.clone(),
                backend.workspace.clone(),
                Some(backend.session.clone()),
            )),
            backend: Some(backend.clone()),
            workspace: Some(backend.workspace.clone()),
            session: Some(backend.session.clone()),
            directory: Some(snapshot.directory.clone()),
            online: true,
            reads: reads.clone(),
            wake: Some(wake.clone()),
            load: LoadState::Ready(IntegrationsSnapshot {
                directory: snapshot.directory.clone(),
                catalog_state: snapshot.catalog_state,
                fetched_at: None,
                ambiguous_sources: Vec::new(),
                integrations,
            }),
            ..Default::default()
        });
        panel.start_detail_reads(&snapshot.directory);
        self.0 = Some(panel);
        false
    }

    pub(crate) fn line(
        &self,
        entry: &IntegrationView,
        has_session: bool,
        install: bool,
    ) -> StateLine {
        let panel = self.0.as_ref();
        let line = state_line(
            entry,
            panel.and_then(|p| p.bindings.get(&entry.id)),
            panel
                .and_then(|p| p.offers.get(&entry.id))
                .map(Vec::as_slice),
            has_session,
            install,
        );
        if panel.is_some_and(|p| match &line.action {
            Some(RowAction::Attach(_)) => p.attach_unsupported,
            Some(RowAction::Detach) => p.detach_unsupported,
            _ => false,
        }) {
            return StateLine {
                text: crate::strings::t("integrations.line.unsupported").to_owned(),
                warning: false,
                action: None,
            };
        }
        line
    }

    pub(crate) fn ready(&self, id: &str) -> bool {
        self.0
            .as_ref()
            .is_some_and(|p| p.fresh() && !p.busy() && p.bindings.contains_key(id))
    }

    pub(crate) fn act(&mut self, id: &str, action: &RowAction) {
        if let Some(panel) = &mut self.0 {
            match action {
                RowAction::Attach(expected) => panel.request_attach(id, expected.clone()),
                RowAction::Detach => panel.request_detach(id),
                _ => {}
            }
        }
    }

    pub(crate) fn choices(&self, id: &str) -> Option<&[HostOffer]> {
        let chooser = self.0.as_ref()?.chooser.as_ref()?;
        (chooser.id == id).then_some(&chooser.offers)
    }

    pub(crate) fn choose(&mut self, id: &str, offer: Option<&str>) {
        if self.choices(id).is_some()
            && let Some(panel) = &mut self.0
        {
            if let Some(offer) = offer {
                panel.choose_offer(offer);
            } else {
                panel.dismiss_overlay();
            }
        }
    }
}
