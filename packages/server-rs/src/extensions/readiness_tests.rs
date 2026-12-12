use super::*;

fn presence() -> (PathBuf, PathBuf) {
    let dir = crate::shared::test_dir("readiness").join("presence");
    fs::create_dir_all(&dir).unwrap();
    let lease = dir.join(format!("{}.lease", uuid::Uuid::new_v4()));
    fs::write(&lease, "").unwrap();
    (dir, lease)
}

/// A daemon-side follower: answers the first request with `ack(request)` and `scope(incarnation)`.
fn follow(
    lease: PathBuf,
    ack: fn(&mut Value),
    scope: fn(&str, &str) -> Value,
) -> std::thread::JoinHandle<Option<String>> {
    std::thread::spawn(move || {
        let folder = PathBuf::from(format!("{}.prepare", lease.display()));
        for _ in 0..100 {
            // Like the plugin follower, a request still being written is read again on the next pass.
            if let Some(entry) = fs::read_dir(&folder)
                .ok()
                .and_then(|d| d.flatten().find(|e| e.path().extension().is_some_and(|x| x == "json")))
                && let Ok(text) = fs::read_to_string(entry.path())
                && let Ok(mut value) = serde_json::from_str::<Value>(&text)
            {
                let directory = value["directory"].as_str().unwrap().to_owned();
                let incarnation = uuid::Uuid::new_v4().to_string();
                value["incarnation"] = json!(incarnation);
                ack(&mut value);
                fs::write(
                    lease.with_file_name(format!("{incarnation}.scope")),
                    scope(&directory, &incarnation).to_string(),
                )
                .unwrap();
                fs::write(entry.path().with_extension("ack"), value.to_string()).unwrap();
                return Some(text);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    })
}
fn exact(directory: &str, incarnation: &str) -> Value {
    json!({"version":1,"directory":directory,"incarnation":incarnation})
}
const LOCATION: &str = if cfg!(windows) { "C:\\work\\project" } else { "/work/project" };

#[tokio::test]
async fn a_registered_follower_answers_the_exact_challenge() {
    let (dir, lease) = presence();
    let owner = Owner::new(lease.clone());
    let follower = follow(lease.clone(), |_| {}, exact);
    let ack = owner.prepare(LOCATION, tokio::time::Instant::now() + WAIT).await.unwrap();
    let request = follower.join().unwrap().unwrap();
    assert!(request.starts_with("{\"version\":1,\"nonce\":\""), "{request}");
    assert!(request.contains(&format!(
        "\"lease\":{},\"directory\":{},\"expires\":",
        json!(lease.file_name().unwrap().to_str().unwrap()),
        json!(LOCATION)
    )));
    assert_eq!(ack["directory"], LOCATION);
    // The request file is ours and removed; the folder goes on close.
    let folder = PathBuf::from(format!("{}.prepare", lease.display()));
    assert!(fs::read_dir(&folder).unwrap().flatten().all(|e| e.path().extension().is_some_and(|x| x == "ack")));
    for entry in fs::read_dir(&folder).unwrap().flatten() {
        fs::remove_file(entry.path()).unwrap();
    }
    owner.close().await.unwrap();
    assert!(!folder.exists());
    assert!(owner.prepare(LOCATION, tokio::time::Instant::now() + WAIT).await.is_err());
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn foreign_scopes_extra_fields_and_expired_leases_fail_closed() {
    let deadline = || tokio::time::Instant::now() + Duration::from_millis(900);
    let (dir, lease) = presence();
    let owner = Owner::new(lease.clone());
    let other = follow(lease.clone(), |_| {}, |_, i| json!({"version":1,"directory":"/elsewhere","incarnation":i}));
    assert!(owner.prepare(LOCATION, deadline()).await.unwrap_err().contains("timed out"));
    other.join().unwrap();
    let extra = follow(lease.clone(), |v| v["extra"] = json!(1), exact);
    assert!(owner.prepare(LOCATION, deadline()).await.is_err());
    extra.join().unwrap();
    let stale = follow(lease.clone(), |v| v["nonce"] = json!(uuid::Uuid::new_v4().to_string()), exact);
    assert!(owner.prepare(LOCATION, deadline()).await.is_err());
    stale.join().unwrap();
    // A lease older than the fifteen-second expiry proves nothing.
    let old = std::time::SystemTime::now() - Duration::from_secs(20);
    fs::OpenOptions::new().write(true).open(&lease).unwrap().set_modified(old).unwrap();
    assert_eq!(owner.prepare(LOCATION, deadline()).await.unwrap_err(), "Readiness lease expired");
    assert!(owner.prepare("relative/dir", deadline()).await.is_err());
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn readiness_directories_follow_the_reference() {
    assert!(readiness_directory("/a") && readiness_directory("C:\\a") && readiness_directory("\\\\server\\share"));
    assert!(!readiness_directory("") && !readiness_directory("a/b") && !readiness_directory("/a\0"));
    assert!(!readiness_directory(&format!("/{}", "a".repeat(4096))));
    assert!(uuid("0f8fad5b-d9cb-469f-a165-70867728950e") && !uuid("0F8FAD5B-D9CB-469F-A165-70867728950E"));
}

#[tokio::test]
async fn owner_wakes_immediately_on_ack_write_and_releases_watcher_on_close() {
    let (dir, lease) = presence();
    // Set the polling fallback far above the elapsed budget so even a single missed
    // filesystem notification fails the test, while tolerating busy CI scheduling jitter.
    let owner = Owner::new(lease.clone()).with_fallback_delay(Duration::from_secs(3));
    let lease_for_follower = lease.clone();
    let follower = std::thread::spawn(move || {
        let folder = PathBuf::from(format!("{}.prepare", lease_for_follower.display()));
        let incarnation = uuid::Uuid::new_v4().to_string();
        let mut answered = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while answered < 3 && std::time::Instant::now() < deadline {
            if let Ok(entries) = fs::read_dir(&folder) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    let ack_path = path.with_extension("ack");
                    if ack_path.exists() {
                        continue;
                    }
                    if let Ok(text) = fs::read_to_string(&path)
                        && let Ok(mut value) = serde_json::from_str::<Value>(&text)
                    {
                        // Let `prepare_while` enter `tokio::select!` before answering so the
                        // wakeup exercises the watcher rather than the initial read pass.
                        std::thread::sleep(Duration::from_millis(20));
                        let directory = value["directory"].as_str().unwrap().to_owned();
                        value["incarnation"] = json!(incarnation);
                        fs::write(
                            lease_for_follower.with_file_name(format!("{incarnation}.scope")),
                            exact(&directory, &incarnation).to_string(),
                        )
                        .unwrap();
                        fs::write(&ack_path, value.to_string()).unwrap();
                        answered += 1;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        answered
    });
    let started = std::time::Instant::now();
    for _ in 0..3 {
        let ack = owner.prepare(LOCATION, tokio::time::Instant::now() + WAIT).await.unwrap();
        assert_eq!(ack["directory"], LOCATION);
    }
    let elapsed = started.elapsed();
    assert_eq!(follower.join().unwrap(), 3);
    assert!(owner.watcher_active(), "readiness owner must keep an active watcher");
    assert!(
        elapsed < Duration::from_millis(2_500),
        "3 sequential challenges took {elapsed:?} (expected watcher wakeup before 3s fallback)"
    );
    let folder = PathBuf::from(format!("{}.prepare", lease.display()));
    for entry in fs::read_dir(&folder).unwrap().flatten() {
        fs::remove_file(entry.path()).unwrap();
    }
    owner.close().await.unwrap();
    assert!(!owner.watcher_active(), "close must release the readiness watcher");
    assert!(!folder.exists());
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn cached_readiness_hits_same_endpoint_and_invalidates_on_scope_lease_or_endpoint_change() {
    let (dir, lease) = presence();
    let owner = Owner::new(lease.clone());
    let ep_a = Arc::new(crate::opencode::Endpoint {
        url: reqwest::Url::parse("http://127.0.0.1:41001").unwrap(),
        password: "pass".into(),
        version: "2.5.1".into(),
        pid: 101,
    });
    let ep_b = Arc::new(crate::opencode::Endpoint {
        url: reqwest::Url::parse("http://127.0.0.1:41002").unwrap(),
        password: "pass".into(),
        version: "2.5.1".into(),
        pid: 102,
    });

    assert!(!owner.check_cached(&ep_a, LOCATION).await);

    let follower = follow(lease.clone(), |_| {}, exact);
    let ack = owner.prepare_while(Some(&ep_a), LOCATION, tokio::time::Instant::now() + WAIT, || true).await.unwrap();
    follower.join().unwrap().unwrap();
    let incarnation = ack["incarnation"].as_str().unwrap().to_owned();
    let scope_path = lease.with_file_name(format!("{incarnation}.scope"));

    // Same endpoint + intact lease and scope file hits cache; different endpoint or directory misses.
    assert!(owner.check_cached(&ep_a, LOCATION).await);
    assert!(!owner.check_cached(&ep_b, LOCATION).await);
    assert!(!owner.check_cached(&ep_a, "/other/dir").await);

    // Explicit invalidation evicts the cached entry.
    owner.invalidate_cached(&ep_a, LOCATION);
    assert!(!owner.check_cached(&ep_a, LOCATION).await);

    // Re-populate, then verify removing `<incarnation>.scope` misses and evicts.
    let follower2 = follow(lease.clone(), |_| {}, exact);
    let ack2 = owner.prepare_while(Some(&ep_a), LOCATION, tokio::time::Instant::now() + WAIT, || true).await.unwrap();
    follower2.join().unwrap().unwrap();
    let scope2 = lease.with_file_name(format!("{}.scope", ack2["incarnation"].as_str().unwrap()));
    assert!(owner.check_cached(&ep_a, LOCATION).await);
    fs::remove_file(&scope2).unwrap();
    assert!(!owner.check_cached(&ep_a, LOCATION).await);

    // Re-populate, then verify an expired lease misses and evicts.
    let follower3 = follow(lease.clone(), |_| {}, exact);
    let _ack3 = owner.prepare_while(Some(&ep_a), LOCATION, tokio::time::Instant::now() + WAIT, || true).await.unwrap();
    follower3.join().unwrap().unwrap();
    assert!(owner.check_cached(&ep_a, LOCATION).await);
    let old = SystemTime::now() - Duration::from_secs(20);
    fs::OpenOptions::new().write(true).open(&lease).unwrap().set_modified(old).unwrap();
    assert!(!owner.check_cached(&ep_a, LOCATION).await);

    let _ = fs::remove_file(&scope_path);
    let folder = PathBuf::from(format!("{}.prepare", lease.display()));
    for entry in fs::read_dir(&folder).unwrap().flatten() {
        let _ = fs::remove_file(entry.path());
    }
    owner.close().await.unwrap();
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}
