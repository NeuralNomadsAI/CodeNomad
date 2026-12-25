use super::*;
use crate::memory;
use axum::middleware::{from_fn, from_fn_with_state};

#[tokio::test]
async fn paired_browsers_and_computers_use_agent_memory_while_unpaired_callers_do_not() {
    let dir = TempDir(crate::shared::test_dir("remote-m2-memory-gate"));
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for ingress in [false, true] {
        let mode = if ingress { "ingress" } else { "direct" };
        let host = if ingress { "remote.example.test" } else { "192.168.1.41:9898" };
        let origin = format!("https://{host}");
        let mode_dir = dir.0.join(mode);
        std::fs::create_dir_all(&mode_dir).unwrap();
        std::fs::write(mode_dir.join("config.yaml"), "ui:\n  settings:\n    multiBackend: false\n").unwrap();
        let devices = if ingress {
            devices::open_ingress_for_test(&mode_dir, origin.clone())
        } else {
            devices::open_for_test(&mode_dir, origin.clone(), vec![origin.clone()])
        };
        let app = build_app(&mode_dir, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()), devices);
        let router = auth::remote_routes()
            .merge(memory::routes())
            .merge(settings::routes())
            .layer(from_fn_with_state((app.clone(), None), admit))
            .layer(from_fn(per_request_channel(origin.clone(), Arc::from(vec![origin.clone()]), ingress)))
            .with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let browser = pair_browser(&client, &app, &base, host, &origin, ingress).await;
        let server = pair_server_device(&client, &app, &base, host, &origin, ingress).await;
        for (cookie, is_server) in [(&browser, false), (&server, true)] {
            let request = |method: Method, path: &str| {
                let req = client
                    .request(method, format!("{base}{path}"))
                    .header(header::HOST, host)
                    .header(header::COOKIE, cookie);
                if is_server {
                    req.header("x-codenomad-server-request", "1")
                } else {
                    req.header(header::ORIGIN, &origin)
                }
            };
            let updated =
                request(Method::PUT, "/api/memory/settings").json(&json!({"enabled": true})).send().await.unwrap();
            assert_eq!(updated.status(), Status::OK, "{mode} server={is_server}");
            assert_eq!(updated.json::<Value>().await.unwrap(), json!({"enabled": true}));
            let listed = request(Method::POST, "/api/memory")
                .json(&json!({"operation": {"action": "list", "scope": "global"}}))
                .send()
                .await
                .unwrap();
            assert_eq!(listed.status(), Status::OK, "{mode} server={is_server}");
            let patched = request(Method::PATCH, "/api/storage/config/server")
                .json(&json!({"memoryEnabled": true}))
                .send()
                .await
                .unwrap();
            assert_eq!(patched.status(), Status::OK, "{mode} server={is_server}");
            assert_eq!(patched.json::<Value>().await.unwrap()["memoryEnabled"], true);
        }

        let unpaired = client
            .get(format!("{base}/api/memory/settings"))
            .header(header::HOST, host)
            .header(header::ORIGIN, &origin)
            .send()
            .await
            .unwrap();
        assert_eq!(unpaired.status(), Status::UNAUTHORIZED, "{mode}");
        task.abort();
    }
}
