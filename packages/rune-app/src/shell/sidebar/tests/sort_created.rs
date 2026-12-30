use super::{click, english, ready_project_state, settle, test_backend};
use crate::{
    State,
    catalog::Session,
    shell::{
        session_actions::{self, SessionSort},
        sidebar::visible_session_ids,
    },
    workspace,
};
use codenomad_client::http::ChildSession;
use rune::{Env, Runtime};

fn choose_option(rt: &mut Runtime<State>, label: &str) {
    let opt = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("missing select option `{label}`"));
    let x = opt.rect[0] + opt.rect[2] * 0.5;
    let y = opt.rect[1] + opt.rect[3] * 0.5;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

#[test]
fn created_sort_persists_applies_closed_and_keeps_priority_order() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "ses_alpha");
    backend.client.record_session_meta_with_times(
        &project.id,
        [
            ("ses_alpha".to_owned(), "/repo".to_owned(), 900, 100),
            ("ses_zulu".to_owned(), "/repo".to_owned(), 300, 200),
            ("ses_bravo".to_owned(), "/repo".to_owned(), 200, 300),
            ("ses_child_a".to_owned(), "/repo".to_owned(), 950, 400),
            ("ses_child_new".to_owned(), "/repo".to_owned(), 500, 500),
        ],
    );
    backend.client.record_session_children(
        &project.id,
        [
            ChildSession {
                id: "ses_child_a".into(),
                title: "Older child".into(),
                parent_id: "ses_zulu".into(),
                updated: 950,
            },
            ChildSession {
                id: "ses_child_new".into(),
                title: "Newer child".into(),
                parent_id: "ses_zulu".into(),
                updated: 500,
            },
        ],
    );
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "ses_alpha".into(),
                title: "Alpha".into(),
            },
            Session {
                id: "ses_zulu".into(),
                title: "Zulu".into(),
            },
            Session {
                id: "ses_bravo".into(),
                title: "Bravo".into(),
            },
        ];
    }
    session_actions::seed_favorites_for_test(&mut s, &[]);
    // Saved global config drives the active sort immediately on load.
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "sessionSort": "created" } }),
    );
    assert_eq!(session_actions::sort_by(&s), SessionSort::Created);

    let mut rt = Runtime::new(s, english, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Closed tree honors Created using each session's own creation time (not child creation time).
    assert_eq!(
        visible_session_ids(&rt.state),
        vec!["ses_bravo", "ses_zulu", "ses_alpha"]
    );
    assert!(rt.find("session-expand-ses_zulu").is_some());

    // Expanded subsessions under `ses_zulu` also sort by Created desc.
    rt.update(|s, _| session_actions::toggle_expanded(s, "ses_zulu".into()));
    settle(&mut rt);
    assert_eq!(
        visible_session_ids(&rt.state),
        vec![
            "ses_bravo",
            "ses_zulu",
            "ses_child_new",
            "ses_child_a",
            "ses_alpha"
        ]
    );

    // Favorites rank ahead of non-favorites, and pending input ranks ahead of favorites.
    rt.update(|s, _| session_actions::seed_favorites_for_test(s, &["ses_alpha"]));
    settle(&mut rt);
    assert_eq!(
        visible_session_ids(&rt.state)[..3],
        ["ses_alpha", "ses_bravo", "ses_zulu"]
    );
    rt.update(|s, _| {
        workspace::fixture_session_marker(
            s,
            "ses_zulu",
            None,
            workspace::SessionRowStatus::NeedsInput,
        );
    });
    settle(&mut rt);
    assert_eq!(
        visible_session_ids(&rt.state)[0],
        "ses_zulu",
        "pending input must rank first under Created sort"
    );
    assert_eq!(visible_session_ids(&rt.state)[3], "ses_alpha");

    // Clear priority overrides, open filter bar, switch to Activity then back to Created.
    rt.update(|s, _| {
        session_actions::seed_favorites_for_test(s, &[]);
        workspace::fixture_confirm_session_absent(s, "ses_zulu");
        s.screen
            .launcher_mut()
            .unwrap()
            .sessions
            .retain(|row| row.id != "ses_zulu");
    });
    settle(&mut rt);
    assert_eq!(visible_session_ids(&rt.state), ["ses_bravo", "ses_alpha"]);

    click(&mut rt, "session-search-toggle");
    click(&mut rt, "session-sort-filter-trigger");
    choose_option(&mut rt, "Activity");
    assert_eq!(crate::settings::session_sort(&rt.state), "activity");
    assert_eq!(visible_session_ids(&rt.state), ["ses_alpha", "ses_bravo"]);

    click(&mut rt, "session-sort-filter-trigger");
    choose_option(&mut rt, "Created");
    assert_eq!(crate::settings::session_sort(&rt.state), "created");
    assert_eq!(visible_session_ids(&rt.state), ["ses_bravo", "ses_alpha"]);

    // Closing the filter bar keeps Created active.
    click(&mut rt, "session-search-toggle");
    assert_eq!(visible_session_ids(&rt.state), ["ses_bravo", "ses_alpha"]);
}
