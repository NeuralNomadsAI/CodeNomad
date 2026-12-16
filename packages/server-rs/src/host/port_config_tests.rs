use std::{net::IpAddr, path::Path};

use super::{
    Bind, Launch,
    cli::{Command, open_settings, parse_with_policy},
};

fn boot(root: &Path, native: bool, extra: &[&str]) -> Launch {
    let args: Vec<String> = ["serve", "--config", root.to_str().unwrap(), "--https=true", "--http=true"]
        .into_iter()
        .chain(extra.iter().copied())
        .map(str::to_owned)
        .collect();
    let (mut launch, from_config) = match parse_with_policy(&args, native, None).unwrap() {
        Command::Serve(launch) => (*launch, false),
        Command::ServeFromConfig(launch) => (*launch, true),
        _ => panic!("expected serve"),
    };
    let (settings, from_port) =
        open_settings(launch.settings, &mut launch.https, &mut launch.http, from_config).unwrap();
    launch.settings = settings.location;
    launch.https_port_from_config = from_port;
    launch
}

#[test]
fn configured_https_port_applies_with_fallback_and_yields_to_explicit_flag() {
    let root = crate::shared::test_dir("https-port-config");
    std::fs::write(root.join("config.yaml"), "server:\n  listeningMode: all\n  httpsPort: 8443\n").unwrap();

    let desktop = boot(&root, true, &["--host-from-config"]);
    let https = desktop.https.as_ref().unwrap();
    assert_eq!(https.bind.port, 8443);
    assert!(https.bind.fallback);
    assert!(desktop.https_port_from_config);
    assert!(!desktop.https_port_locked);
    assert_eq!(desktop.http.port, 9899);

    let standalone = boot(&root, false, &[]);
    let standalone_https = standalone.https.as_ref().unwrap();
    assert_eq!(standalone_https.bind.port, 8443);
    assert!(standalone_https.bind.fallback);
    assert!(standalone.https_port_from_config);
    assert!(!standalone.https_port_locked);

    let pinned = boot(&root, true, &["--host-from-config", "--https-port=9443"]);
    let pinned_https = pinned.https.as_ref().unwrap();
    assert_eq!(pinned_https.bind.port, 9443);
    assert!(!pinned_https.bind.fallback);
    assert!(!pinned.https_port_from_config);
    assert!(pinned.https_port_locked);

    let ephemeral = boot(&root, true, &["--host-from-config", "--https-port=0", "--http-port=0"]);
    let ephemeral_https = ephemeral.https.as_ref().unwrap();
    assert_eq!(ephemeral_https.bind.port, 0);
    assert!(!ephemeral_https.bind.fallback);
    assert!(!ephemeral.https_port_from_config);
    assert!(ephemeral.https_port_locked);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn configured_https_port_avoids_default_http_port_collision_and_ignores_invalid_values() {
    let root = crate::shared::test_dir("https-port-collision");
    std::fs::write(root.join("config.yaml"), "server:\n  httpsPort: 9899\n").unwrap();

    let collision = boot(&root, true, &["--host-from-config"]);
    assert_eq!(collision.https.as_ref().unwrap().bind.port, 9899);
    assert!(collision.https.as_ref().unwrap().bind.fallback);
    assert_eq!(collision.http.port, 0);
    assert!(collision.http.fallback);

    let explicit_http = boot(&root, false, &["--http-port=9899"]);
    assert_eq!(explicit_http.http.port, 9899);
    assert!(!explicit_http.http.fallback);
    assert_eq!(explicit_http.https.as_ref().unwrap().bind.port, 9899);
    assert!(explicit_http.https.as_ref().unwrap().bind.fallback);

    for invalid in [
        "server:\n  httpsPort: 443\n",
        "server:\n  httpsPort: 0\n",
        "server:\n  httpsPort: 70000\n",
        "server:\n  httpsPort: \"8443\"\n",
    ] {
        std::fs::write(root.join("config.yaml"), invalid).unwrap();
        let launch = boot(&root, true, &["--host-from-config"]);
        assert_eq!(launch.https.as_ref().unwrap().bind.port, 9898, "invalid yaml: {invalid}");
        assert!(!launch.https_port_from_config);
    }

    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn bind_with_fallback_recovers_when_configured_port_is_busy() {
    let loopback: IpAddr = [127, 0, 0, 1].into();
    let occupied = tokio::net::TcpListener::bind((loopback, 0)).await.unwrap();
    let busy_port = occupied.local_addr().unwrap().port();

    let fallback = Bind { ip: loopback, port: busy_port, fallback: true }.listen().await.unwrap();
    assert_ne!(fallback.local_addr().unwrap().port(), busy_port);

    let pinned = Bind { ip: loopback, port: busy_port, fallback: false }.listen().await;
    assert!(pinned.is_err());
}
