use super::*;

#[test]
fn reattach_project_updates_matching_trees_in_one_transaction_without_bumping_revision() {
    let mut store = Store::in_memory().unwrap();
    let rule = Rule {
        id: "rule_hourly".into(),
        name: "Hourly".into(),
        kind: RuleKind::Mission,
        enabled: true,
        trigger: When::Every {
            every: "1 hour".into(),
            tz: None,
        },
        prompt: None,
        conditions: vec![],
    };
    let root = store
        .create(
            &NewMission {
                project: "old_proj".into(),
                title: "Root".into(),
                directory: "/repo/main".into(),
                calendar: vec![rule],
                ..Default::default()
            },
            10,
        )
        .unwrap();
    store.open_pass(&root.id, &manual(), 20).unwrap().unwrap();
    let child = store
        .create(
            &NewMission {
                project: "old_proj".into(),
                parent: Some(root.id.clone()),
                title: "Child".into(),
                directory: "/repo/main/.codenomad/worktrees/gone".into(),
                ..Default::default()
            },
            25,
        )
        .unwrap();
    let other = store
        .create(
            &NewMission {
                project: "other_proj".into(),
                title: "Other".into(),
                directory: "/repo/other".into(),
                ..Default::default()
            },
            30,
        )
        .unwrap();

    let root_before = store.mission(&root.id).unwrap();
    let child_before = store.mission(&child.id).unwrap();
    let other_before = store.mission(&other.id).unwrap();
    let pass_before = store.current_pass(&root.id).unwrap().unwrap();
    let calendar_before = store.calendar(&root.id).unwrap();
    assert_eq!(root_before.status, Status::Running);
    let _ = store.changes().unwrap();

    let (same, other_dirs) = store.root_directories("new_proj").unwrap();
    assert!(same.is_empty());
    assert_eq!(other_dirs.len(), 2);

    // Only the root directory is matched; the child follows its root so the tree never splits.
    let mut checked = 0usize;
    let moved = store
        .reattach_project("new_proj", |dir| {
            checked += 1;
            dir == "/repo/main"
        })
        .unwrap();
    assert_eq!(moved, 2);
    assert_eq!(checked, 2);
    let (same, other_dirs) = store.root_directories("new_proj").unwrap();
    assert_eq!(same, vec!["/repo/main".to_owned()]);
    assert_eq!(other_dirs, vec!["/repo/other".to_owned()]);

    let root_after = store.mission(&root.id).unwrap();
    let child_after = store.mission(&child.id).unwrap();
    let other_after = store.mission(&other.id).unwrap();
    assert_eq!(root_after.project, "new_proj");
    assert_eq!(child_after.project, "new_proj");
    assert_eq!(other_after.project, "other_proj");
    assert_eq!(
        (root_after.revision, root_after.updated),
        (root_before.revision, root_before.updated)
    );
    assert_eq!(
        (child_after.revision, child_after.updated),
        (child_before.revision, child_before.updated)
    );
    assert_eq!(other_after.revision, other_before.revision);
    assert_eq!(
        store.current_pass(&root.id).unwrap().unwrap().id,
        pass_before.id
    );
    assert_eq!(store.calendar(&root.id).unwrap(), calendar_before);
    assert!(store.changes().unwrap().is_empty());

    // Fast path: nothing left under old_proj for the matching root.
    assert_eq!(
        store
            .reattach_project("new_proj", |dir| dir == "/repo/main")
            .unwrap(),
        0
    );

    // Rollback restores both root and sub-Mission without touching the unrelated project.
    assert_eq!(
        store
            .reattach_project("old_proj", |dir| dir == "/repo/main")
            .unwrap(),
        2
    );
    assert_eq!(store.mission(&root.id).unwrap().project, "old_proj");
    assert_eq!(store.mission(&child.id).unwrap().project, "old_proj");
    assert_eq!(store.mission(&other.id).unwrap().project, "other_proj");

    // Empty project ID is ignored.
    assert_eq!(store.reattach_project("", |_| true).unwrap(), 0);
    assert_eq!(store.mission(&root.id).unwrap().project, "old_proj");
}

#[test]
fn corrupted_parent_cycle_terminates_in_root_and_reattach() {
    let dir = std::env::temp_dir().join(format!(
        "codenomad-missions-cycle-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("missions.sqlite");
    let mut store = Store::open(&db_path).unwrap();
    let a = store
        .create(
            &NewMission {
                project: "old_proj".into(),
                title: "A".into(),
                directory: "/repo/cycle".into(),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    let b = store
        .create(
            &NewMission {
                project: "old_proj".into(),
                title: "B".into(),
                directory: "/repo/cycle".into(),
                ..Default::default()
            },
            11,
        )
        .unwrap();
    let raw = rusqlite::Connection::open(&db_path).unwrap();
    raw.execute(
        "UPDATE mission SET parent = ?2 WHERE id = ?1",
        [&a.id, &b.id],
    )
    .unwrap();
    raw.execute(
        "UPDATE mission SET parent = ?2 WHERE id = ?1",
        [&b.id, &a.id],
    )
    .unwrap();
    drop(raw);

    assert!(store.root(&a.id).is_err());
    let (same, other) = store.root_directories("new_proj").unwrap();
    assert!(same.is_empty());
    assert_eq!(other, vec!["/repo/cycle".to_owned()]);
    assert_eq!(
        store
            .reattach_project("new_proj", |dir| dir == "/repo/cycle")
            .unwrap(),
        2
    );
    assert_eq!(store.mission(&a.id).unwrap().project, "new_proj");
    assert_eq!(store.mission(&b.id).unwrap().project, "new_proj");
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
