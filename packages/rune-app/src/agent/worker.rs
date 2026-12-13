use super::{CatalogJob, Job, PendingJob, Result};
#[cfg(test)]
use crate::agent_api::Snapshot;
use crate::{agent_api::Action, backend::Backend};
use codenomad_client::{Receiver, Sender, bounded};

pub struct Handle {
    pub(super) connection: Option<codenomad_client::http::Http>,
    pub(super) workspace_id: Option<String>,
    pub(super) session_id: String,
    pub(super) jobs: Sender<Job>,
    pub(super) permissions: Sender<PendingJob>,
    pub(super) permission_mutations: Option<Sender<PendingJob>>,
    pub(super) forms: Sender<PendingJob>,
    pub(super) session_forms: Option<Sender<u64>>,
    pub(super) form_mutations: Option<Sender<PendingJob>>,
    pub(super) catalog: Sender<CatalogJob>,
    pub(super) stop: Sender<()>,
    pub(super) results: Receiver<Result>,
}
#[cfg(test)]
impl Handle {
    pub(crate) fn test_with_jobs() -> (Self, Receiver<Job>, impl Fn(Snapshot, u64)) {
        Self::test_with_jobs_for("")
    }
    pub(crate) fn test_with_jobs_for(
        session: &str,
    ) -> (Self, Receiver<Job>, impl Fn(Snapshot, u64)) {
        let (jobs_tx, jobs_rx) = bounded(8);
        let (stop_tx, _) = bounded(1);
        let (results_tx, results_rx) = bounded(1);
        let mut handle = Self::test(jobs_tx, stop_tx, results_rx);
        handle.session_id = session.to_owned();
        (handle, jobs_rx, move |snapshot, generation| {
            assert!(
                results_tx
                    .try_send(Result::Act(true, snapshot, None, generation))
                    .is_ok()
            );
        })
    }
    pub(crate) fn test_with_stop() -> (Self, Receiver<()>) {
        let (jobs, _) = bounded(1);
        let (stop, stop_rx) = bounded(2);
        let (_, results) = bounded(1);
        (Self::test(jobs, stop, results), stop_rx)
    }
    #[cfg(test)]
    pub(crate) fn test_connected_for_session(session_id: &str) -> (Self, Box<dyn std::any::Any>) {
        let (jobs, jobs_rx) = bounded(8);
        let (permissions, perms_rx) = bounded(8);
        let (forms, forms_rx) = bounded(8);
        let (session_forms, session_forms_rx) = bounded(8);
        let (catalog, catalog_rx) = bounded(8);
        let (stop, stop_rx) = bounded(1);
        let (results_tx, results) = bounded(4);
        let handle = Self {
            connection: None,
            workspace_id: None,
            session_id: session_id.to_owned(),
            jobs,
            permissions,
            permission_mutations: None,
            forms,
            session_forms: Some(session_forms),
            form_mutations: None,
            catalog,
            stop,
            results,
        };
        (
            handle,
            Box::new((
                jobs_rx,
                perms_rx,
                forms_rx,
                session_forms_rx,
                catalog_rx,
                stop_rx,
                results_tx,
            )),
        )
    }

    #[cfg(test)]
    pub(crate) fn test_for_session(session_id: &str) -> Self {
        let (jobs, _) = bounded(1);
        let (stop, _) = bounded(1);
        let (_, results) = bounded(1);
        let mut handle = Self::test(jobs, stop, results);
        handle.session_id = session_id.to_owned();
        handle
    }
    pub(super) fn test(jobs: Sender<Job>, stop: Sender<()>, results: Receiver<Result>) -> Self {
        let (permissions, _) = bounded(1);
        let (forms, _) = bounded(1);
        let (catalog, _) = bounded(1);
        Self {
            connection: None,
            workspace_id: None,
            session_id: String::new(),
            jobs,
            permissions,
            permission_mutations: None,
            forms,
            session_forms: None,
            form_mutations: None,
            catalog,
            stop,
            results,
        }
    }
}
impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionControls")
    }
}

pub fn start(backend: Backend, wake: rune::Waker) -> Handle {
    start_with_catalog(backend, wake, None)
}

pub(super) fn start_with_catalog(
    backend: Backend,
    wake: rune::Waker,
    catalog: Option<Sender<CatalogJob>>,
) -> Handle {
    let (jobs, rx) = bounded(1);
    let (permissions, prx) = bounded(1);
    let (permission_mutations, mutations) = bounded(1);
    let (forms, frx) = bounded(1);
    let (session_forms, sfrx) = bounded::<u64>(1);
    let (form_mutations, fmrx) = bounded(1);
    let (stop, srx) = bounded(1);
    let (out, results) = bounded(16);
    let connection = Some(backend.client.clone());
    let workspace_id = Some(backend.workspace.clone());
    let session_id = backend.session.clone();
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while srx.recv().await.is_ok() {
            if o.send(Result::Stop(b.interrupt().await.is_ok()))
                .await
                .is_err()
            {
                break;
            }
            w();
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(job) = prx.recv().await {
            match job {
                PendingJob::PermissionDetail(target_session, id, generation) => {
                    let (b, o, w) = (b.clone(), o.clone(), w.clone());
                    crate::platform::spawn(async move {
                        let detail = b
                            .permission_detail_for(target_session.as_deref(), &id)
                            .await
                            .ok();
                        let _ = o
                            .send(Result::PermissionDetail(id, generation, detail))
                            .await;
                        w();
                    });
                }
                PendingJob::Read(generation) => {
                    if o.send(Result::Permissions(
                        b.permissions_snapshot().await,
                        generation,
                    ))
                    .await
                    .is_err()
                    {
                        break;
                    }
                    w();
                }
                PendingJob::ReadSession(target_session, generation) => {
                    let own_snapshot = b.permissions_snapshot().await;
                    let target_snapshot = b.permissions_snapshot_for(&target_session).await;
                    if o.send(Result::ExternalSessionPermissions(
                        target_session,
                        own_snapshot,
                        target_snapshot,
                        generation,
                    ))
                    .await
                    .is_err()
                    {
                        break;
                    }
                    w();
                }
                PendingJob::Act(..) | PendingJob::ReconcileFormOwner(..) => continue,
            }
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(PendingJob::Act(action, generation)) = mutations.recv().await {
            let external_target = match &action {
                Action::Permission(id, _, _, _, Some(target_session)) => {
                    Some((id.clone(), target_session.clone()))
                }
                _ => None,
            };
            let ok = b.agent_action(&action).await.is_ok();
            let own_snapshot = b.permissions_snapshot().await;
            let external = match external_target {
                Some((id, target_session)) => {
                    let target_snapshot = b.permissions_snapshot_for(&target_session).await;
                    Some((id, target_session, target_snapshot))
                }
                None => None,
            };
            if o.send(Result::ActPermission(
                ok,
                external,
                own_snapshot,
                generation,
            ))
            .await
            .is_err()
            {
                break;
            }
            w();
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(generation) = sfrx.recv().await {
            if o.send(Result::SessionForms(
                b.session_forms_snapshot().await,
                generation,
            ))
            .await
            .is_err()
            {
                break;
            }
            w();
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(job) = frx.recv().await {
            match job {
                PendingJob::PermissionDetail(..) | PendingJob::ReadSession(..) => continue,
                PendingJob::Read(generation) => {
                    if o.send(Result::GlobalForms(
                        b.global_forms_only_snapshot().await,
                        generation,
                    ))
                    .await
                    .is_err()
                    {
                        break;
                    }
                    w();
                }
                PendingJob::ReconcileFormOwner(owner, generation) => {
                    if o.send(Result::FormOwnerReconcile(
                        b.reconcile_form_owner(&owner).await,
                        generation,
                    ))
                    .await
                    .is_err()
                    {
                        break;
                    }
                    w();
                }
                PendingJob::Act(action, generation) => {
                    let outcome = b.agent_form_action(&action).await;
                    let ok = matches!(outcome, crate::agent_api::FormReplyOutcome::Ok);
                    if o.send(Result::ActFormOutcome(outcome, generation))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    w();
                    if !ok {
                        let snapshot = b.reconcile_form_owner_snapshot(&action).await;
                        if o.send(Result::ActFormSnapshot(snapshot, generation))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        w();
                    }
                }
            }
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(job) = fmrx.recv().await {
            let PendingJob::Act(action, generation) = job else {
                continue;
            };
            let outcome = b.agent_form_action(&action).await;
            let ok = matches!(outcome, crate::agent_api::FormReplyOutcome::Ok);
            if o.send(Result::ActFormOutcome(outcome, generation))
                .await
                .is_err()
            {
                break;
            }
            w();
            if !ok {
                let snapshot = b.reconcile_form_owner_snapshot(&action).await;
                if o.send(Result::ActFormSnapshot(snapshot, generation))
                    .await
                    .is_err()
                {
                    break;
                }
                w();
            }
        }
    });
    let catalog = catalog.unwrap_or_else(|| {
        let (catalog, crx) = bounded::<CatalogJob>(2);
        let b = backend.clone();
        let w = wake.clone();
        let o = out.clone();
        crate::platform::spawn(async move {
            while let Ok(job) = crx.recv().await {
                let result = match job {
                    CatalogJob::Models(directory, generation) => {
                        Result::Catalog(b.model_catalog(&directory).await, directory, generation)
                    }
                    CatalogJob::Agents(directory, generation) => Result::AgentCatalog(
                        b.prompt_agent_catalog(&directory).await,
                        directory,
                        generation,
                    ),
                    CatalogJob::Providers(directory, generation) => Result::ProviderNames(
                        b.provider_names(&directory).await,
                        directory,
                        generation,
                    ),
                };
                if o.send(result).await.is_err() {
                    break;
                }
                w();
            }
        });
        catalog
    });
    crate::platform::spawn(async move {
        let mut initial = true;
        let mut ancestry_retries = 0;
        while let Ok(job) = rx.recv().await {
            let result = match job {
                Job::Read(catalog, generation) => {
                    if catalog && !initial && ancestry_retries > 0 {
                        initial = true;
                        ancestry_retries = 0;
                    }
                    let (snapshot, catalog_dir) = if initial {
                        let (mut snapshot, complete) = backend.initial_session_snapshot().await;
                        initial = !complete && ancestry_retries < 2;
                        if complete {
                            ancestry_retries = 0;
                        }
                        if !complete && snapshot.0.session_known && ancestry_retries < 2 {
                            // Use the existing control-read backoff before admitting the
                            // first prompt. A permanently absent parent must not strand the child.
                            ancestry_retries += 1;
                            snapshot.0.session_known = false;
                        }
                        snapshot
                    } else {
                        backend.session_snapshot().await
                    };
                    Result::Session(snapshot, catalog_dir, catalog, generation)
                }
                Job::PickModel(reference, generation, receipt) => {
                    let result = apply_model(&backend, &reference, generation).await;
                    if receipt
                        .try_send(matches!(result, Result::Act(true, ..)))
                        .is_ok()
                    {
                        wake();
                    }
                    result
                }
                Job::Act(action, generation) => match action {
                    Action::Model(reference) => apply_model(&backend, &reference, generation).await,
                    Action::Agent(agent) => match backend.apply_agent(&agent).await {
                        Ok((snapshot, catalog_dir)) => {
                            Result::Act(true, snapshot, catalog_dir, generation)
                        }
                        Err(_) => {
                            let (snapshot, catalog_dir) = backend.session_snapshot().await;
                            Result::Act(false, snapshot, catalog_dir, generation)
                        }
                    },
                    Action::AgentModel(agent, reference) => {
                        match backend.apply_agent_and_model(&agent, &reference).await {
                            Ok((snapshot, catalog_dir)) => {
                                Result::Act(true, snapshot, catalog_dir, generation)
                            }
                            Err(_) => {
                                let (snapshot, catalog_dir) = backend.session_snapshot().await;
                                Result::Act(false, snapshot, catalog_dir, generation)
                            }
                        }
                    }
                    other => {
                        let ok = backend.agent_action(&other).await.is_ok();
                        let (snapshot, catalog_dir) = backend.session_snapshot().await;
                        Result::Act(ok, snapshot, catalog_dir, generation)
                    }
                },
                Job::VerifyIdle(id, directory) => {
                    Result::VerifiedIdle(id, backend.session_inactive_at(&directory).await)
                }
            };
            if out.send(result).await.is_err() {
                break;
            }
            wake();
        }
    });
    Handle {
        connection,
        workspace_id,
        session_id,
        jobs,
        permissions,
        permission_mutations: Some(permission_mutations),
        forms,
        session_forms: Some(session_forms),
        form_mutations: Some(form_mutations),
        catalog,
        stop,
        results,
    }
}
async fn apply_model(backend: &Backend, reference: &serde_json::Value, generation: u64) -> Result {
    match backend.apply_model(reference).await {
        Ok((snapshot, directory)) => Result::Act(true, snapshot, directory, generation),
        Err(_) => {
            let (snapshot, directory) = backend.session_snapshot().await;
            Result::Act(false, snapshot, directory, generation)
        }
    }
}
