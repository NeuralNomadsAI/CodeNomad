use super::super::{CatalogJob, Handle, Result, Ui, bounded};
use codenomad_client::{
    prompt_catalogue::Named,
    transport::{Event, WorkspaceEvent},
};
use rune::{Env, Runtime};

fn agent(id: &str) -> Named {
    Named {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        primary: true,
        model: None,
    }
}

#[test]
fn a_burst_of_agent_updates_reads_the_selector_list_once_and_keeps_the_chosen_agent() {
    let (jobs, _jobs_rx) = bounded(8);
    let (permissions, _permissions_rx) = bounded(8);
    let (forms, _forms_rx) = bounded(8);
    let (catalog, catalog_rx) = bounded(8);
    let (stop, _stop_rx) = bounded(1);
    let (out, results) = bounded(8);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        session_id: "ses_1".into(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms,
        catalog,
        stop,
        results,
    });
    ui.fixture_ready();
    ui.catalog_directory = Some("/repo".into());
    ui.agents_directory = Some("/repo".into());
    ui.agents = vec![agent("build"), agent("writer")];
    ui.current_agent = Some("writer".into());
    while catalog_rx.try_recv().is_ok() {}

    let mut state = crate::init();
    state.phase = crate::Phase::Ready;
    state.agent = Some(ui);
    let (events, incoming) = bounded(16);
    state.incoming = Some(incoming);
    let mut rt = Runtime::new(state, crate::view, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..10 {
        events
            .try_send(Event::Workspace(WorkspaceEvent::AgentsChanged))
            .unwrap();
    }
    for _ in 0..40 {
        rt.frame(0.02);
    }

    let Ok(CatalogJob::Agents(directory, generation)) = catalog_rx.try_recv() else {
        panic!("the selector list was not read again");
    };
    assert_eq!(directory, "/repo");
    assert!(catalog_rx.try_recv().is_err(), "one read for the burst");

    // The chosen agent's extension is disabled: the session keeps it, as at start-up.
    assert!(
        out.try_send(Result::AgentCatalog(
            Some(vec![agent("build")]),
            directory,
            generation,
        ))
        .is_ok()
    );
    rt.frame(0.02);
    let ui = rt.state.agent.as_ref().unwrap();
    assert_eq!(ui.agents, vec![agent("build")]);
    assert_eq!(ui.current_agent.as_deref(), Some("writer"));
}
