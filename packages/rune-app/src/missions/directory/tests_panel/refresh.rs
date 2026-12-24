use super::super::{
    tests::{page, panel, summary},
    *,
};
use codenomad_client::missions::{DirectoryChanged, Status};

fn ids(panel: &Panel) -> Vec<&str> {
    panel.summaries.iter().map(|row| row.id.as_str()).collect()
}

/// Delivers `page` as the answer of the read in flight.
fn answer(panel: &mut Panel, page: Result<DirectoryPage>) {
    let (cancel, _) = CancelToken::new();
    panel.lane.active = Some((1, cancel));
    panel.out.try_send(Completion { serial: 1, page }).unwrap();
    assert!(panel.poll());
}

#[test]
fn a_list_replaces_the_rows_and_proves_a_selection_gone() {
    let mut panel = panel();
    assert!(panel.accept(page(
        "project",
        vec![summary("a", "Alpha"), summary("b", "Beta")]
    )));
    panel.select("b");
    panel.filter = TextEdit::new("Alpha");
    assert_eq!(
        panel
            .shown_rows()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
    assert_eq!(panel.selected.as_deref(), Some("b"));
    assert!(!panel.accept(page("other", vec![summary("c", "Other")])));
    assert_eq!(ids(&panel), ["a", "b"]);
    assert!(panel.accept(page(
        "project",
        vec![summary("a", "Alpha"), summary("c", "Gamma")]
    )));
    assert!(panel.selected.is_none());
    assert_eq!(ids(&panel), ["a", "c"]);
}

#[test]
fn a_new_parent_keeps_the_selected_child_visible_without_undoing_a_fold() {
    let mut panel = panel();
    let child = || {
        let mut row = summary("child", "Child");
        row.parent_id = Some("parent".into());
        row
    };
    let parent = || summary("parent", "Parent");
    assert!(panel.accept(page("project", vec![child()])));
    panel.select("child");
    assert!(panel.accept(page("project", vec![child(), parent()])));
    assert!(panel.is_mission_expanded("parent"));
    panel.toggle_mission_expanded("parent");
    assert!(panel.accept(page("project", vec![child(), parent()])));
    assert!(!panel.is_mission_expanded("parent"));
}

#[test]
fn only_the_first_list_seeds_the_completions() {
    let mut panel = panel();
    let completed = |id| {
        let mut row = summary(id, id);
        row.status = Status::Completed;
        row
    };
    assert!(panel.accept(page(
        "project",
        vec![completed("old"), summary("new", "New")]
    )));
    assert!(panel.accept(page("project", vec![completed("old"), completed("new")])));
    assert!(panel.seen_completed.contains_key("old"));
    assert!(!panel.seen_completed.contains_key("new"));
    panel.select("new");
    assert!(panel.seen_completed.contains_key("new"));
}

#[test]
fn a_refused_read_keeps_the_list_and_a_changing_one_leaves_no_error() {
    let mut panel = panel();
    panel.visible = true;
    assert!(panel.accept(page("project", vec![summary("a", "Alpha")])));
    answer(&mut panel, Err(DirectoryChanged.into()));
    assert!(!panel.failed());
    assert!(panel.refresh_due.is_some());
    assert_eq!(ids(&panel), ["a"]);
    answer(&mut panel, Err("refused".into()));
    assert!(panel.failed() && panel.loaded() && !panel.covered());
    assert_eq!(ids(&panel), ["a"]);
}

#[test]
fn an_older_codenomad_is_named_and_the_list_is_read_again_until_it_answers() {
    use crate::missions::panel as view;
    use codenomad_client::missions::Held;
    use rune::{Env, Runtime};

    let mut state = panel();
    state.visible = true;
    answer(
        &mut state,
        Err(Held {
            older: true,
            reason: "close it".into(),
        }
        .into()),
    );
    assert!(state.refresh_due.is_some());
    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Close the older CodeNomad still open"));
    assert!(!tree.contains("mission-inventory-retry"));

    rt.update(|s, _| {
        answer(&mut s.0, Ok(page("project", vec![summary("a", "Alpha")])));
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(!tree.contains("Close the older CodeNomad still open"));
    assert!(rt.find("mission-row-a").is_some());
}

#[test]
fn hide_cancels_reads_and_rejects_stale_completions() {
    let mut panel = panel();
    panel.visible = true;
    let (cancel, cancelled) = CancelToken::new();
    panel.lane.active = Some((3, cancel));
    panel.show(false);
    assert!(cancelled.is_cancelled());
    let (cancel, _) = CancelToken::new();
    panel.lane.active = Some((4, cancel));
    panel
        .out
        .try_send(Completion {
            serial: 3,
            page: Ok(page("project", vec![summary("other", "Stale")])),
        })
        .unwrap();
    assert!(!panel.poll());
    assert!(panel.summaries.is_empty());
    assert!(panel.busy());
}
