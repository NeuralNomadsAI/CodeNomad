use std::{path::Path, time::Duration};

use tokio::{net::TcpListener, process::Command, time::timeout};

use super::{Server, client, scratch};

const EXE: &str = env!("CARGO_BIN_EXE_codenomad-rs");
const BASE_ARGS: [&str; 9] =
    ["serve", "--host", "127.0.0.1", "--generate-token", "--http", "true", "--http-port", "0", "--https=false"];

fn isolated_command(root: &Path, config: &Path) -> Command {
    let mut command = Command::new(EXE);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
        .env_clear()
        .envs(std::env::vars_os().filter(|(key, _)| {
            matches!(key.to_string_lossy().to_ascii_uppercase().as_str(), "PATH" | "SYSTEMROOT" | "WINDIR")
        }))
        .current_dir(root)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("CLI_CONFIG", config)
        .kill_on_drop(true);
    command
}

#[tokio::test]
async fn serve_refuses_second_instance_on_same_profile_and_allows_other_profiles_and_restarts() {
    let root_a = scratch("single-server-a");
    let exe = Path::new(EXE);
    let mut first = Server::start(root_a.clone(), exe, &BASE_ARGS);
    let (_, first_url, _) = first.ready().await;
    let config_a = first.config.clone();
    let expected_owner = format!("(PID {}, {first_url})", first.pid);

    // 1. Second start on the same profile folder is refused before binding any port.
    // Pass an explicit already-occupied port: if the server tried to bind before checking
    // the profile lock, it would fail with AddrInUse instead of the profile-lock error.
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let occupied_port = occupied.local_addr().unwrap().port().to_string();
    let duplicate = timeout(
        Duration::from_secs(10),
        isolated_command(&root_a, &config_a)
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--generate-token",
                "--http",
                "true",
                "--http-port",
                &occupied_port,
                "--https=false",
            ])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    drop(occupied);
    let stderr = String::from_utf8_lossy(&duplicate.stderr);
    assert!(!duplicate.status.success(), "second serve must exit non-zero");
    assert!(duplicate.stdout.is_empty(), "refused serve must not emit ready lines: {:?}", duplicate.stdout);
    assert!(
        stderr.contains("already running") && stderr.contains(&expected_owner),
        "expected owner {expected_owner} in stderr, got: {stderr}"
    );

    // A different YAML file inside the same configuration folder shares the profile lock.
    let alt_yaml = timeout(
        Duration::from_secs(10),
        isolated_command(&root_a, &config_a.join("other.yaml")).args(&BASE_ARGS).output(),
    )
    .await
    .unwrap()
    .unwrap();
    let alt_stderr = String::from_utf8_lossy(&alt_yaml.stderr);
    assert!(!alt_yaml.status.success());
    assert!(alt_stderr.contains(&expected_owner), "{alt_stderr}");

    // `pair` is unaffected by the profile lock.
    let pair = timeout(Duration::from_secs(10), isolated_command(&root_a, &config_a).arg("pair").output())
        .await
        .unwrap()
        .unwrap();
    let pair_stderr = String::from_utf8_lossy(&pair.stderr);
    assert!(pair_stderr.contains("No running Remote Control tunnel for this configuration"), "{pair_stderr}");

    // First server stays healthy and keeps serving.
    let http = client();
    assert_eq!(http.get(format!("{first_url}/api/auth/status")).send().await.unwrap().status(), 200);

    // 2. A different profile folder starts concurrently without interference.
    let root_b = scratch("single-server-b");
    let mut other_profile = Server::start(root_b, exe, &BASE_ARGS);
    let (_, other_url, _) = other_profile.ready().await;
    assert_eq!(http.get(format!("{other_url}/api/auth/status")).send().await.unwrap().status(), 200);
    other_profile.stop(b"").await;

    // 3. After the first server exits cleanly, the same profile can start again.
    first.stop_without_cleanup(b"").await;
    assert!(!config_a.join("server.owner").exists(), "clean exit removes server.owner");

    let mut restarted = Server::start(root_a.clone(), exe, &BASE_ARGS);
    let (_, restarted_url, _) = restarted.ready().await;
    assert_eq!(http.get(format!("{restarted_url}/api/auth/status")).send().await.unwrap().status(), 200);

    // 4. After an abrupt crash/kill, the OS releases the lock and a fresh start succeeds
    // even when a stale server.owner remains on disk.
    restarted.child.kill().await.unwrap();
    let _ = timeout(Duration::from_secs(10), restarted.child.wait()).await.unwrap().unwrap();
    assert!(config_a.join("server.owner").exists(), "abrupt kill leaves stale server.owner");

    let mut recovered = Server::start(root_a.clone(), exe, &BASE_ARGS);
    let (_, recovered_url, _) = recovered.ready().await;
    assert_eq!(http.get(format!("{recovered_url}/api/auth/status")).send().await.unwrap().status(), 200);
    recovered.stop(b"").await;
}
