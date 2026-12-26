//! Nothing is answered after a reauthentication before it is read again.
use super::{CatalogJob, Handle, Job, Result, Ui};
use crate::agent_api::{FormsSnapshot, Permission};
use codenomad_client::{bounded, prompt_catalogue::Named};

fn permission(sid: &str, id: &str) -> Permission {
    Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec!["ls".into()],
        message: String::new(),
        supported: true,
        save: vec![],
        can_save: false,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    }
}

#[test]
fn a_kept_permission_is_neither_denied_nor_allowed_before_its_read() {
    let mut ui = Ui::new(Handle::test_for_session("own"));
    ui.test_mark_ready();
    let (mine, theirs) = (permission("own", "mine"), permission("sub", "theirs"));
    ui.apply_permissions(Some(vec![mine.clone(), theirs.clone()]));

    ui.reauthenticate(Handle::test_for_session("own"), true);
    ui.online = true;
    for id in ["mine", "theirs"] {
        for decision in ["reject", "once"] {
            assert!(!ui.reply_permission(id.into(), decision), "{id} {decision}");
        }
    }
    assert!(ui.can_write_reason());

    // The conversation's own read does not cover another session's request.
    ui.permissions_lane.known = true;
    assert!(ui.can_reply_permission(&mine, "reject"));
    assert!(!ui.can_reply_permission(&theirs, "reject"));

    let mut listed = FormsSnapshot::complete(vec![]);
    listed.external_permissions_known = true;
    listed.external_permissions_complete = true;
    listed.external_permissions.push(theirs.clone());
    ui.apply_forms(Some(listed), None);
    ui.permissions_lane.known = true;
    assert!(ui.can_reply_permission(&theirs, "reject"));
}

fn named(id: &str) -> Named {
    Named {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        primary: true,
        model: None,
    }
}

/// A conversation whose lists were read for `/repo`, then reattached: the new handle's channels.
fn reattached() -> (
    Ui,
    codenomad_client::Receiver<Job>,
    codenomad_client::Sender<Result>,
    codenomad_client::Receiver<CatalogJob>,
) {
    let (jobs, sent) = bounded(8);
    let (stop, _) = bounded(1);
    let (out, results) = bounded(8);
    let (catalog, reads) = bounded(8);
    let mut ui = Ui::new(Handle::test_for_session("own"));
    ui.agents = vec![named("build"), named("plan")];
    ui.catalog_directory = Some("/repo".into());
    ui.agents_directory = Some("/repo".into());
    let mut handle = Handle::test(jobs, stop, results);
    handle.session_id = "own".into();
    handle.catalog = catalog;
    ui.reauthenticate(handle, true);
    (ui, sent, out, reads)
}

fn read_in(folder: &str) -> Result {
    let snapshot = crate::agent_api::Snapshot {
        models: None,
        current: None,
        agent: Some("build".into()),
        directory: Some(folder.into()),
        is_child: false,
        session_known: true,
        running: false,
        root_directory: None,
        usage: None,
        permissions: None,
        forms: None,
    };
    Result::Session(snapshot, Some(folder.into()), false, 0)
}

/// The generations of the agent reads asked for `/repo`.
fn asked(reads: &codenomad_client::Receiver<CatalogJob>) -> Vec<u64> {
    let jobs = std::iter::from_fn(|| reads.try_recv().ok());
    let agents = jobs.filter_map(|job| match job {
        CatalogJob::Agents(folder, generation) if folder == "/repo" => Some(generation),
        _ => None,
    });
    agents.collect()
}

fn frame(s: &mut crate::State, now: f64) {
    crate::poll(s, now, &mut rune::Tx::default());
}

/// The selector left open is not opened again, which is what reads the list. The conversation is
/// usually read before the event stream opens.
#[test]
fn the_kept_agent_list_is_read_once_the_stream_opens_and_again_when_that_fails() {
    let (ui, _sent, out, reads) = reattached();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.agent = Some(ui);
    assert!(out.try_send(read_in("/repo")).is_ok());
    frame(&mut s, 1.0);
    assert_eq!(
        s.agent.as_ref().unwrap().agents.len(),
        2,
        "the list emptied"
    );
    assert!(asked(&reads).is_empty(), "asked while offline");

    s.agent.as_mut().unwrap().stream_opened();
    frame(&mut s, 2.0);
    let first = asked(&reads);
    assert_eq!(first.len(), 1, "not asked once the stream opened");

    let failed = Result::AgentCatalog(None, "/repo".into(), first[0]);
    assert!(out.try_send(failed).is_ok());
    frame(&mut s, 3.0);
    frame(&mut s, 5.0);
    assert_eq!(
        asked(&reads).len(),
        1,
        "a failed read is not taken up again"
    );
}

#[test]
fn a_kept_agent_is_not_chosen_before_its_list_is_read_again() {
    let (mut ui, sent, out, reads) = reattached();
    ui.online = true;
    assert!(out.try_send(read_in("/repo")).is_ok());
    ui.poll();
    let generation = ui.catalog_generation;
    let models = Result::Catalog(Some(vec![]), "/repo".into(), generation);
    assert!(out.try_send(models).is_ok());
    ui.poll();
    while sent.try_recv().is_ok() {}
    ui.choose_agent_with_model("plan".into(), None);
    assert!(
        sent.try_recv().is_err(),
        "chosen from a list not read again"
    );

    ui.request_agents();
    let generation = asked(&reads).pop().expect("not asked");
    let listed = vec![named("build"), named("plan")];
    let agents = Result::AgentCatalog(Some(listed), "/repo".into(), generation);
    assert!(out.try_send(agents).is_ok());
    ui.poll();
    ui.choose_agent_with_model("plan".into(), None);
    assert!(sent.try_recv().is_ok(), "locked once read");
}

#[test]
fn a_kept_list_is_never_shown_under_another_folder() {
    for folder in [Some("/other".into()), None] {
        let (mut ui, ..) = reattached();
        ui.sync_catalog_scope(true, folder, false);
        assert!(ui.agents.is_empty(), "the list of another folder");
    }
}
