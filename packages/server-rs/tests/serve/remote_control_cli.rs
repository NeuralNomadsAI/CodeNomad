use super::{Server, client, scratch};
use std::{fs, path::Path, time::Duration};
use tokio::{process::Command, time::timeout};

const EXE: &str = env!("CARGO_BIN_EXE_codenomad-rs");
const LISTEN: &[&str] = &["--host=127.0.0.1", "--http=true", "--http-port=0", "--https=true", "--https-port=0"];

fn command(root: &Path) -> Command {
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
        .env("CLI_CONFIG", root.join("config"))
        .kill_on_drop(true);
    command
}

async fn refused(command: &mut Command, expected: &str) {
    let result = timeout(Duration::from_secs(10), command.output()).await.unwrap().unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success() && stderr.contains(expected), "{stderr}");
}

#[tokio::test]
async fn cli_remote_control_parses_strict_switch_and_pair_config() {
    let root = scratch("rc-cli-parsing");
    fs::create_dir_all(&root).unwrap();
    refused(
        command(&root).args(["serve", "--remote-control=1"]),
        "option '--remote-control' does not take an argument",
    )
    .await;
    refused(
        command(&root).env("CLI_REMOTE_CONTROL", "typo").args(["serve", "--remote-control"]),
        "CLI_REMOTE_CONTROL must be",
    )
    .await;
    refused(
        command(&root).env("CODENOMAD_REMOTE_CONTROL", "DISABLED").args(["serve", "--remote-control"]),
        "Remote Control is disabled by the administrator",
    )
    .await;
    refused(command(&root).args(["pair", "--config"]), "option '--config <value>' argument missing").await;
    refused(command(&root).args(["pair", "--remote-control"]), "unknown option '--remote-control'").await;
    for args in [
        &["pair"][..],
        &["pair", "--invite", "--name", "Ada"],
        &["pair", "--invites"],
        &["pair", "--revoke-invite", "Ada", "--with-devices"],
    ] {
        refused(
            command(&root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").args(args),
            "pair command is unavailable in a bench launch",
        )
        .await;
    }
    for (args, reason) in [
        (&["pair", "--invite"][..], "--invite requires --name"),
        (&["pair", "--invite", "--name", "Ada", "--days", "0"], "--days must be"),
        (&["pair", "--invite", "--name", "Ada", "--days", "31"], "--days must be"),
        (&["pair", "--invites", "--with-devices"], "Use --revoke-invite"),
        (&["pair", "--invites", "--revoke-invite", "Ada"], "Use --revoke-invite"),
    ] {
        refused(command(&root).args(args), reason).await;
    }
    refused(
        command(&root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").env("CLI_REMOTE_CONTROL", "on").arg("serve"),
        "No server password configured",
    )
    .await;
    refused(command(&root).arg("pair"), "No running Remote Control tunnel for this configuration").await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn cli_remote_control_allows_passwordless_start_without_opening_local_ui() {
    let root = scratch("rc-cli-passwordless");
    fs::create_dir_all(&root).unwrap();
    refused(command(&root).arg("serve").args(LISTEN), "No server password configured").await;
    let args = ["serve"].into_iter().chain(LISTEN.iter().copied()).collect::<Vec<_>>();
    let mut server = Server::start_with(root.clone(), Path::new(EXE), &args, |command| {
        command.env("CLI_REMOTE_CONTROL", " YeS ").env("CODENOMAD_REMOTE_CONTROL_API", "invalid-url");
    });
    let ready = server.line().await;
    let local = ready.strip_prefix("Local Connection URL : ").unwrap();
    let remote_ready = server.line().await;
    let remote = remote_ready.strip_prefix("Remote Connection URL : ").unwrap();
    let client = client();
    let auth_status: serde_json::Value =
        client.get(format!("{local}/api/auth/status")).send().await.unwrap().json().await.unwrap();
    assert_eq!(auth_status["authenticated"], false);
    let login = client
        .post(format!("{local}/api/auth/login"))
        .json(&serde_json::json!({"username": "codenomad", "password": "unconfigured"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 401);
    assert_eq!(client.get(format!("{local}/api/workspaces")).send().await.unwrap().status(), 401);
    let ca = reqwest::Certificate::from_pem(&fs::read(server.config.join("tls/ca-cert.pem")).unwrap()).unwrap();
    let https = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    assert_eq!(https.get(format!("{remote}/api/workspaces")).send().await.unwrap().status(), 401);
    assert!(!server.config.join("auth.json").exists());
    let config_file = server.config.join("config.yaml");
    let pair_registration = server.config.join("remote-control-cli.json");
    assert!(!pair_registration.exists());
    refused(
        command(&root).env("CLI_CONFIG", root.join("other")).arg("pair").arg("--config").arg(config_file),
        "No running Remote Control tunnel for this configuration",
    )
    .await;
    server.stop_without_cleanup(b"").await;
    assert!(!pair_registration.exists());
    fs::remove_dir_all(root).unwrap();
}
