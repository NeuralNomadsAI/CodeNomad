use super::super::model::{Code, Entry};
use super::super::store::{Mutation, Namespace, Store};
use super::super::{lock, yaml};
use super::{entry, temp};
use serde_json::json;
use std::fs;

#[tokio::test]
async fn cleanup_stays_writable_with_a_packed_main_ref() {
    let _git = crate::git::test_git_serial().await;
    let dir = temp("packed-ref-cleanup");
    let store = Store::new(&dir);
    let namespace = Namespace::Global;
    store
        .mutate(&namespace, None, |_| async { Ok(Mutation::Save(entry("example", "Example", "Test memory."), ())) })
        .await
        .unwrap();
    assert!(store.cleanup_writable(&namespace, None).await);
    let repository = dir.join("memory");
    let git = super::super::git::MemoryGit { directory: repository.clone() };
    git.run(&["pack-refs", "--all"], None).await.unwrap();
    assert!(!repository.join(".git/refs/heads/main").exists());
    assert!(store.cleanup_writable(&namespace, None).await);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn real_git_records_creation_replacement_and_deletion() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("store");
    let store = Store::new(&base);
    assert!(store.list(&Namespace::Global, None).await.unwrap().is_empty());
    assert!(!base.join("memory").exists(), "pristine empty reads stay lazy");
    let save = |title: &'static str, text: &'static str| {
        let e = entry("note", title, text);
        move |_: Vec<Entry>| async move { Ok(Mutation::Save(e, ())) }
    };
    store.mutate(&Namespace::Global, None, save("Note", "first")).await.unwrap();
    store.mutate(&Namespace::Global, None, save("Note", "second")).await.unwrap();
    let listed = store.list(&Namespace::Global, None).await.unwrap();
    assert_eq!(listed[0].text, "second");
    store.mutate(&Namespace::Global, None, |_| async { Ok(Mutation::Delete("note".into(), ())) }).await.unwrap();
    assert!(store.list(&Namespace::Global, None).await.unwrap().is_empty());
    let log = std::process::Command::new("git")
        .arg("-C")
        .arg(base.join("memory"))
        .args(["log", "--format=%s%n%b", "--name-status"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&log.stdout).into_owned();
    assert_eq!(log.matches("memory: update entry").count(), 3, "{log}");
    assert_eq!(log.matches("Memory-Transaction: ").count(), 3);
    assert!(!base.join("memory").join(".transaction.json").exists());
    assert!(!base.join("memory.lock").exists());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn journals_recover_before_reads_and_malformed_journals_fail() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("recover");
    let store = Store::new(&base);
    store
        .mutate(&Namespace::Global, None, |_| async { Ok(Mutation::Save(entry("kept", "Kept", "k"), ())) })
        .await
        .unwrap();
    // A journal published before its file operation: the next access rolls it forward.
    let pending = yaml::encode_entry(&entry("pending", "Pending", "p")).unwrap();
    let journal = super::super::store::ordered_json(&[
        ("version", json!(1)),
        ("id", json!(uuid::Uuid::new_v4().to_string())),
        ("file", json!("global/pending.md")),
        ("content", json!(pending)),
    ]);
    fs::write(base.join("memory").join(".transaction.json"), journal).unwrap();
    let ids: Vec<String> = store.list(&Namespace::Global, None).await.unwrap().into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["kept", "pending"]);
    fs::write(base.join("memory").join(".transaction.json"), "{\"version\":2}").unwrap();
    assert_eq!(store.list(&Namespace::Global, None).await.unwrap_err().code, Code::Malformed);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn malformed_and_unexpected_files_keep_the_scope_unavailable() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("malformed");
    let store = Store::new(&base);
    store.mutate(&Namespace::Global, None, |_| async { Ok(Mutation::Save(entry("a", "A", "a"), ())) }).await.unwrap();
    let scope = base.join("memory").join("global");
    fs::write(scope.join(format!("a.md.{}.tmp", uuid::Uuid::new_v4())), "partial").unwrap();
    assert_eq!(store.list(&Namespace::Global, None).await.unwrap().len(), 1);
    fs::write(scope.join("notes.txt"), "x").unwrap();
    assert_eq!(store.list(&Namespace::Global, None).await.unwrap_err().code, Code::Malformed);
    fs::remove_file(scope.join("notes.txt")).unwrap();
    fs::write(scope.join("b.md"), "---\nid: c\n---\n").unwrap();
    assert_eq!(store.list(&Namespace::Global, None).await.unwrap_err().code, Code::Malformed);
    fs::write(scope.join("b.md"), [0xffu8, 0xfe]).unwrap();
    assert_eq!(store.list(&Namespace::Global, None).await.unwrap_err().code, Code::Malformed);
    assert!(
        store.list(&Namespace::Project("0".repeat(64)), None).await.unwrap().is_empty(),
        "other scopes stay readable"
    );
    assert_eq!(store.list(&Namespace::Project("bad".into()), None).await.unwrap_err().code, Code::Invalid);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn a_live_foreign_owner_keeps_the_lock_and_a_dead_one_is_recovered() {
    let base = temp("lock");
    let directory = base.join("memory");
    let lock_dir = base.join("memory.lock");
    fs::create_dir(&lock_dir).unwrap();
    // Another host: never recovered.
    fs::write(
        lock_dir.join("owner"),
        json!({"pid":1,"nonce":uuid::Uuid::new_v4().to_string(),"host":"elsewhere","platform":lock::platform()})
            .to_string(),
    )
    .unwrap();
    assert_eq!(lock::acquire(&directory, None).await.err().unwrap().code, Code::Conflict);
    // A confirmed dead owner on this host: tombstoned, then acquired.
    let dead = {
        let mut child = std::process::Command::new(if cfg!(windows) { "cmd" } else { "true" });
        if cfg!(windows) {
            child.args(["/c", "exit"]);
        }
        let mut c = child.spawn().unwrap();
        let pid = c.id();
        c.wait().unwrap();
        pid
    };
    let nonce = uuid::Uuid::new_v4().to_string();
    fs::write(
        lock_dir.join("owner"),
        json!({"pid":dead,"nonce":nonce,"host":lock::host(),"platform":lock::platform()}).to_string(),
    )
    .unwrap();
    let guard = lock::acquire(&directory, None).await.unwrap();
    assert!(fs::read_to_string(lock_dir.join("owner")).unwrap().contains(&std::process::id().to_string()));
    guard.release().await.unwrap();
    assert!(!lock_dir.exists());
    let _ = fs::remove_dir_all(&base);
}

/// `cancellation.integration.ts`: a cancelled waiter abandons its candidate and never
/// touches the live owner; the lock stays reusable after release.
#[tokio::test]
async fn a_cancelled_waiter_leaves_the_owner_and_no_candidate() {
    let base = temp("cancel");
    let directory = base.join("memory");
    let held = lock::acquire(&directory, None).await.unwrap();
    let owner = fs::read_to_string(base.join("memory.lock").join("owner")).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let waiter = {
        let (directory, cancel) = (directory.clone(), cancel.clone());
        tokio::spawn(async move { lock::acquire(&directory, Some(&cancel)).await.map(|_| ()) })
    };
    let candidate_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let candidate = loop {
        let found = fs::read_dir(&base)
            .unwrap()
            .map(|e| e.unwrap())
            .find(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("memory.lock.")))
            .map(|e| e.path());
        if let Some(path) = found {
            break path;
        }
        assert!(std::time::Instant::now() < candidate_deadline, "waiter must publish its candidate before cancel");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    cancel.cancel();
    let err = waiter.await.unwrap().unwrap_err();
    assert_eq!(err.message, "Memory request cancelled");
    assert!(!candidate.exists(), "cancelled waiter must remove its published candidate");
    assert_eq!(fs::read_to_string(base.join("memory.lock").join("owner")).unwrap(), owner);
    let leftovers: Vec<String> = fs::read_dir(&base)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("memory.lock."))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    held.release().await.unwrap();
    lock::acquire(&directory, None).await.unwrap().release().await.unwrap();
    let _ = fs::remove_dir_all(&base);
}

/// `store.integration.ts`: concurrent decisions in one process are serialized and keep both entries.
#[tokio::test]
async fn concurrent_decisions_are_serialized_without_losing_entries() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("concurrent");
    let store = std::sync::Arc::new(Store::new(&base));
    let mut tasks = Vec::new();
    for i in 0..3 {
        let store = store.clone();
        tasks.push(tokio::spawn(async move {
            store
                .mutate(&Namespace::Global, None, move |entries: Vec<Entry>| async move {
                    let mut e = entry(&format!("n{i}"), &format!("Note {i}"), &format!("seen {}", entries.len()));
                    e.session_id = format!("ses_{i}");
                    Ok(Mutation::Save(e, ()))
                })
                .await
        }));
    }
    for t in tasks {
        t.await.unwrap().unwrap();
    }
    let mut seen: Vec<String> =
        store.list(&Namespace::Global, None).await.unwrap().into_iter().map(|e| e.text).collect();
    seen.sort();
    assert_eq!(seen, ["seen 0", "seen 1", "seen 2"]);
    let _ = fs::remove_dir_all(&base);
}
