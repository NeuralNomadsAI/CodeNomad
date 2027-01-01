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

fn model(provider: &str, id: &str, variant: Option<&str>) -> codenomad_client::agent_api::Model {
    let mut reference = serde_json::json!({
        "providerID": provider,
        "id": id,
    });
    if let Some(variant) = variant {
        reference["variant"] = serde_json::json!(variant);
    }
    codenomad_client::agent_api::Model {
        reference,
        label: format!("{provider} · {id}"),
        included: true,
        limit: None,
    }
}

fn english_view(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

#[test]
fn a_burst_of_provider_updates_refreshes_models_once_and_restores_thinking_variants() {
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
    ui.models_directory = Some("/repo".into());
    ui.agents_directory = Some("/repo".into());
    ui.agents = vec![agent("build")];
    ui.current_agent = Some("build".into());
    let base = model("ollama", "qwen4-35b-opencode:latest", None);
    ui.models = vec![base.clone()];
    ui.current = Some(serde_json::json!({
        "providerID": "ollama",
        "id": "qwen4-35b-opencode:latest",
        "variant": "high",
    }));
    while catalog_rx.try_recv().is_ok() {}

    let mut state = crate::init();
    state.show_chat();
    state.phase = crate::Phase::Ready;
    state.agent = Some(ui);
    let (events, incoming) = bounded(16);
    state.incoming = Some(incoming);
    let mut rt = Runtime::new(state, english_view, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    rt.update(|s, tx| crate::composer::view::open_thinking_selector(s, tx));
    rt.frame(0.02);
    let initial_tree = rt.accessibility_json().to_string();
    assert!(initial_tree.contains("Default"), "{initial_tree}");
    assert!(!initial_tree.contains("medium"), "{initial_tree}");

    for _ in 0..10 {
        events
            .try_send(Event::Workspace(WorkspaceEvent::ProvidersChanged {
                workspace_id: "ws".into(),
            }))
            .unwrap();
    }
    for _ in 0..40 {
        rt.frame(0.02);
    }

    let Ok(CatalogJob::Models(directory, generation)) = catalog_rx.try_recv() else {
        panic!("the model catalog was not read again");
    };
    assert_eq!(directory, "/repo");
    assert!(catalog_rx.try_recv().is_err(), "one read for the burst");
    assert_eq!(rt.state.agent.as_ref().unwrap().models.len(), 1);

    let full = vec![
        base,
        model("ollama", "qwen4-35b-opencode:latest", Some("none")),
        model("ollama", "qwen4-35b-opencode:latest", Some("low")),
        model("ollama", "qwen4-35b-opencode:latest", Some("medium")),
        model("ollama", "qwen4-35b-opencode:latest", Some("high")),
    ];
    assert!(
        out.try_send(Result::Catalog(Some(full), directory, generation))
            .is_ok()
    );
    rt.frame(0.02);
    rt.update(|s, tx| crate::composer::view::open_thinking_selector(s, tx));
    rt.frame(0.02);
    let ui = rt.state.agent.as_ref().unwrap();
    assert_eq!(ui.models.len(), 5);
    assert_eq!(
        ui.current
            .as_ref()
            .and_then(|value| value.get("variant"))
            .and_then(serde_json::Value::as_str),
        Some("high")
    );
    let refreshed_tree = rt.accessibility_json().to_string();
    for variant in ["none", "low", "medium", "high"] {
        assert!(
            refreshed_tree.contains(variant),
            "missing variant {variant} in {refreshed_tree}"
        );
    }
}

#[test]
fn failed_catalog_read_retries_with_backoff_and_thinking_selector_recovers_empty_catalog() {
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
    while catalog_rx.try_recv().is_ok() {}

    let initial_gen = ui.catalog_generation;
    assert!(
        out.try_send(Result::Catalog(None, "/repo".into(), initial_gen))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.catalog_error);

    let mut tx = rune::Tx::default();
    ui.poll_recovery_reads(10.0, &mut tx);
    assert!(catalog_rx.try_recv().is_err());

    ui.poll_recovery_reads(11.1, &mut tx);
    let Ok(CatalogJob::Models(directory, retry_gen)) = catalog_rx.try_recv() else {
        panic!("expected catalog retry after backoff");
    };
    assert_eq!(directory, "/repo");
    assert_eq!(ui.catalog_retry_attempts, 1);

    assert!(
        out.try_send(Result::Catalog(
            Some(vec![model("ollama", "qwen4-35b-opencode:latest", None)]),
            directory,
            retry_gen,
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(!ui.catalog_error);
    assert_eq!(ui.catalog_retry_attempts, 0);
    assert_eq!(ui.catalog_retry_at, None);

    ui.models.clear();
    ui.ensure_models_catalog();
    let Ok(CatalogJob::Models(ensured_dir, _)) = catalog_rx.try_recv() else {
        panic!("expected ensure_models_catalog to refresh empty catalog");
    };
    assert_eq!(ensured_dir, "/repo");
}
