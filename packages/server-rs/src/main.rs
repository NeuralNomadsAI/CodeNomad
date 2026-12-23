//! CodeNomad server in Rust: `codenomad-rs serve [options]` as Tauri launches the reference,
//! the bench's positional launch, or `codenomad-rs opencode …` (OpenCode installation). Start-up, then every domain's routes behind the loopback
//! password session and, with HTTPS configured, behind the paired-device admission.
mod agent_tools;
mod app;
mod auth;
mod auth_types;
mod automation;
mod bench;
mod bundled_plugins;
mod config;
mod diagnostics;
mod direct;
mod discord;
mod events;
mod extensions;
mod files;
mod fs_util;
mod git;
mod git_exec;
mod host;
mod integrations;
mod memory;
mod meta;
mod mission_files;
mod native_browser;
#[rustfmt::skip] // Frozen while its contract is redesigned: moved, never reformatted.
mod missions;
mod opencode;
mod opencode_proxy;
mod opencode_settings;
mod opencode_wire;
mod plugin_controls;
mod previews;
mod provider_usage;
mod push;
mod release_sources;
mod remote_control;
mod search;
mod service;
mod session_instructions;
mod sessions;
mod settings;
mod shared;
mod sidecars;
mod slack;
mod speech;
mod storage;
mod subagent_depth;
mod telegram;
mod temporary_workspaces;
mod tool_link;
mod usage;
mod workspace_clone;
mod workspaces;
mod worktrees;

use std::{env, fs, sync::Arc};

use axum::{Router, extract::Request, middleware::from_fn, middleware::from_fn_with_state};
use tokio_util::sync::CancellationToken;

use app::{App, Error, Shared, Workspace, error, error_silent, not_found, now, unavailable};
use shared::{data_owner, panic_guard};

struct RunOutcome {
    complete: bool,
    /// Read at each exit decision, so a stop received until then wins over a restart.
    intent: host::relaunch::ShutdownIntent,
    ports: host::relaunch::BoundPorts,
    data: std::path::PathBuf,
    restart_mode: Option<host::relaunch::RestartMode>,
    runtime_record: Option<host::daemon::RuntimeRecord>,
    server_lock: Option<host::daemon::ServerLock>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    // Capture startup snapshot and strip internal CNRS_RELAUNCH_* / CNRS_SUPERVISED_LAUNCHER
    // variables while the process is strictly single-threaded, before any runtime threads start.
    let startup_wait = host::relaunch::begin_startup(&args);
    diagnostics::install();
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async_main(args, startup_wait))
}

async fn async_main(
    args: Vec<String>,
    startup_wait: host::relaunch::StartupWait,
) -> Result<(), Box<dyn std::error::Error>> {
    bench::panic_on_start();
    if args.first().is_some_and(|a| a == "opencode") {
        std::process::exit(opencode::install::command(&args[1..]).await);
    }
    if args.first().is_some_and(|a| a == "upgrade") {
        let options = match host::upgrade::parse_subcommand(&args[1..]) {
            Ok(opts) => opts,
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1);
            }
        };
        std::process::exit(host::upgrade::command(options).await);
    }
    let (launch, from_config) = if host::cli::serves(&args) {
        match host::cli::parse(&args) {
            Ok(host::cli::Command::Serve(launch)) => (*launch, false),
            Ok(host::cli::Command::ServeFromConfig(launch)) => (*launch, true),
            Ok(host::cli::Command::Pair(location, operation)) => {
                if let Err(message) = remote_control::cli_pair::command(&location, operation).await {
                    eprintln!("error: {message}");
                    std::process::exit(1);
                }
                return Ok(());
            }
            Ok(host::cli::Command::RemoveLoginEntry(folder)) => {
                let removed = opencode::login_start::remove_folder_entry(&folder).await;
                std::process::exit(i32::from(!removed));
            }
            Ok(host::cli::Command::Upgrade(opts)) => std::process::exit(host::upgrade::command(opts).await),
            Ok(host::cli::Command::Print(text)) => return Ok(println!("{text}")),
            Err(message) => {
                eprintln!("error: {message}");
                std::process::exit(1);
            }
        }
    } else {
        (host::cli::positional(&args)?, false)
    };
    let serve = launch.serve;
    host::log_file::init(&launch);
    #[cfg(windows)]
    if let host::relaunch::StartupWait::TimedOut { pid } = startup_wait {
        host::log_file::warn("app", &format!("Timed out waiting for previous server pid={pid} to exit"));
    }
    #[cfg(not(windows))]
    let _ = startup_wait;
    let outcome = match run(launch, from_config).await {
        Ok(outcome) => outcome,
        Err(err) => {
            host::log_file::error("app", &format!("CLI server crashed err={err}"));
            return Err(err);
        }
    };
    if serve {
        if let Some(mode) = outcome.restart_mode.filter(|_| outcome.intent.restart_requested()) {
            host::relaunch::save_ports(&outcome.data, outcome.ports);
            match mode {
                host::relaunch::RestartMode::SelfRelaunch => {
                    host::relaunch::relaunch(
                        &outcome.data,
                        outcome.complete,
                        outcome.runtime_record,
                        outcome.server_lock,
                    );
                }
                host::relaunch::RestartMode::SupervisorExit => {
                    let status = if outcome.complete { "complete" } else { "incomplete" };
                    host::log_file::info(
                        "app",
                        &format!("Restart requested (shutdown {status}); exiting with code 75 for service supervisor"),
                    );
                    host::line(&format!("CODENOMAD_SHUTDOWN_STATUS:{status}"));
                    host::relaunch::release_desktop_handles(outcome.runtime_record, outcome.server_lock);
                    std::process::exit(75);
                }
            }
        }
        host::relaunch::release_desktop_handles(outcome.runtime_record, outcome.server_lock);
        // The supervised Windows launcher restarts any non-zero exit, so a requested stop leaves
        // with 0 even when its drain timed out.
        if !outcome.complete && outcome.intent.shutdown_requested() && host::relaunch::supervised_launcher() {
            host::log_file::error("app", "Shutdown incomplete");
            std::process::exit(0);
        }
        host::finish(outcome.complete);
    }
    host::relaunch::release_desktop_handles(outcome.runtime_record, outcome.server_lock);
    host::log_file::info("app", "Shutdown complete");
    Ok(())
}

/// Serves until a stop request; reports whether every listener and task stopped cleanly.
async fn run(mut launch: host::Launch, from_config: bool) -> Result<RunOutcome, Box<dyn std::error::Error>> {
    let allowed_origins = config::allowed_origins()?;
    if launch.serve {
        config::set_serve();
    }
    if launch.desktop_daemon {
        config::set_desktop_daemon();
    }
    let root = fs_util::paths::canonicalize(&launch.root)?;
    if !root.is_dir() {
        return Err("Workspace root must be a directory".into());
    }
    if !root.to_str().is_some_and(fs_util::paths::workspace_absolute) {
        return Err("Workspace root must be a local absolute path".into());
    }
    bench::attest_fixture_daemon().await?;
    let auth = if launch.remote_control {
        auth::Auth::for_remote_control(launch.auth)?
    } else if launch.desktop_daemon {
        auth::Auth::for_desktop_daemon(launch.auth)?
    } else {
        auth::Auth::new(launch.auth)?
    };
    if let Some(token) = auth.bootstrap_token().filter(|_| launch.serve) {
        host::line(&format!("CODENOMAD_BOOTSTRAP_TOKEN:{token}"));
    }
    if !launch.serve && config::service_record_named() {
        return Err("CNRS_OPENCODE_SERVICE_FILE is not supported: run the install again".into());
    }
    let (identity, data) = (launch.identity.as_deref(), launch.data);
    fs::create_dir_all(&data)?;
    data_owner::protect(&data)?;
    let server_lock = if launch.desktop_daemon { Some(host::daemon::ServerLock::acquire(&data)?) } else { None };
    // Read under `server.lock`, so a desktop daemon takes only what its predecessor left.
    let remembered = if launch.serve { host::relaunch::take_remembered_ports(&data) } else { Default::default() };
    let data_dir = data.clone();
    git::empty_hooks(&data.join("git-empty-hooks"))?;
    let identity_ok = match identity {
        Some(path) => match data_owner::foreign(path) {
            Ok(true) => {
                eprintln!(
                    "Stable server identity unavailable; backend compatibility falls back: Identity file is owned by another account"
                );
                false
            }
            Ok(false) => true,
            Err(err) => {
                eprintln!("Stable server identity unavailable; backend compatibility falls back: {err}");
                false
            }
        },
        None => {
            eprintln!(
                "Stable server identity unavailable; backend compatibility falls back: Settings path could not be resolved"
            );
            false
        }
    };
    let settings =
        host::listen_config::open_settings(launch.settings, &mut launch.https, &mut launch.http, from_config)?;
    let requested_http = launch.http.port;
    let requested_https = launch.https.as_ref().map(|tls| tls.bind.port);
    let remembered_https = host::relaunch::apply_remembered_ports(&mut launch.http, &mut launch.https, remembered);
    let host = launch.https.as_ref().map_or(launch.http.ip, |https| https.bind.ip);
    host::log_file::info("app", &format!("Binding server host={host}"));
    // Reserve fixed, remembered, or yielded-against HTTPS ports before an ephemeral bind.
    let https_first = launch
        .https
        .as_ref()
        .is_some_and(|tls| tls.bind.port != 0 && (!tls.bind.fallback || remembered_https || launch.http.port == 0));
    let http = if https_first { None } else { Some(launch.http.listen().await?) };
    let tls = match launch.https {
        Some(settings) => Some(auth::tls::Listener::open(settings, &allowed_origins).await?),
        None => None,
    };
    let listener = match http {
        Some(listener) => listener,
        None => launch.http.listen().await?,
    };
    let port = listener.local_addr()?.port();
    let https_port = tls.as_ref().and_then(|tls| tls.socket.local_addr().ok().map(|addr| addr.port()));
    let devices = Some(auth::devices::open(&data, tls.as_ref())?);
    let server_id = if identity_ok {
        match settings.server_id() {
            Ok(id) => Some(id),
            Err(err) => {
                eprintln!("Stable server identity unavailable; backend compatibility falls back: {err}");
                None
            }
        }
    } else {
        None
    };
    let runtime_server_id = server_id.clone();
    let meta = meta::document(server_id, port, &root, tls.as_ref(), launch.ui.meta(), launch.host_locked)?;
    let positional = launch.binary.to_string_lossy();
    let binary = if !positional.is_empty() {
        opencode::launch::resolve(&positional).await
    } else if launch.serve
        && let Some(configured) = opencode::launch::custom_binary(&settings).await
    {
        configured
    } else {
        opencode::launch::resolve(&opencode::install::plan::resolve_default().await.0).await
    };
    let native = opencode::Native::connect(&binary)?;
    if !positional.is_empty() {
        native.pin_binary();
    }
    let (watch_tx, watch_rx) = tokio::sync::mpsc::channel(512);
    let watches = files::watch::Watches::new(watch_tx);
    let state = Arc::new(App::new(
        auth,
        port,
        data,
        root,
        launch.unrestricted,
        settings,
        meta,
        native,
        binary.into(),
        devices,
        watches,
    ));

    let shutdown = CancellationToken::new();
    let intent = host::relaunch::ShutdownIntent::new();
    let routes = shared_routes(&shutdown, &intent);

    service::stop_on_terminate(shutdown.clone(), intent.clone());
    // One stdin reader serves the stop command and native responses (also under a bench host).
    if launch.serve || host::native_parent::available() {
        let stdin_stop = shutdown.clone();
        let stdin_app = state.clone();
        host::read_stdin(shutdown.clone(), intent.clone(), move |text| {
            auth::managed::handle_control_if(text, &stdin_app.auth, || !stdin_stop.is_cancelled(), host::line);
        });
    } else {
        bench::stop_on_stdin(shutdown.clone());
    }
    let (bridge, bridge_record) = match automation::publish(&state, shutdown.clone()).await {
        Some((task, record)) => (Some(task), Some(record)),
        None => (None, None),
    };
    let plugins_stop = CancellationToken::new();
    bundled_plugins::lifecycle::init_agents(extensions::scripts::agents_lease(&state));
    let plugins = bundled_plugins::lifecycle::start(&state, plugins_stop.clone())?;
    // The extensions' files follow the plugin: a server that provisions none writes none.
    if plugins.is_some() {
        tokio::spawn(extensions::opencode_files::follow(state.clone(), plugins_stop.clone()));
    }
    let previews = tokio::spawn(previews::sweep(state.clone(), shutdown.clone()));
    let telegram = tokio::spawn(telegram::run(state.clone(), shutdown.clone()));
    let discord = tokio::spawn(discord::run(state.clone(), shutdown.clone()));
    let slack = tokio::spawn(slack::run(state.clone(), shutdown.clone()));
    let missions_engine = tokio::spawn(missions::engine::run(state.clone(), shutdown.clone()));
    let agent_tools = tokio::spawn(agent_tools::run(state.clone(), shutdown.clone()));
    let browser_holds = tokio::spawn(native_browser::Holds::run(state.clone(), shutdown.clone()));
    tokio::spawn(files::watch::run(state.clone(), watch_rx, shutdown.clone()));
    tokio::spawn(provider_usage::quota_wait::run(state.clone(), shutdown.clone()));
    let remote_url = tls.as_ref().map(|tls| tls.origin.clone());
    let remote_bundle = launch.ui.remote_bundle();
    let rune_ui = matches!(remote_bundle, Some(host::ui::RemoteBundle::Rune(_)));
    let remote_router = routes
        .clone()
        .merge(auth::remote_routes())
        .merge(sidecars::proxy::routes(Arc::new(host::ui::Source::Absent)))
        .fallback(move |req| async move { host::ui::remote_fallback(rune_ui, req) })
        .layer(from_fn(panic_guard::catch))
        .layer(from_fn_with_state((state.clone(), remote_bundle), auth::remote::admit))
        .layer(from_fn(bench::refusal_trace))
        .with_state(state.clone());
    state.remote_control.attach_router(remote_router.clone());
    tokio::spawn(auth::devices::sweep(state.clone(), shutdown.clone()));
    let remote = tls.map(|tls| {
        if !launch.serve {
            println!("HTTPS {}", tls.origin);
        }
        tokio::spawn(tls.serve(remote_router, shutdown.clone()))
    });
    let cli_pairing = launch.serve && !bench::fixture_requested();
    let ui = Arc::new(launch.ui);
    tokio::spawn(sidecars::probe(state.clone()));
    let local = routes
        .merge(auth::local_routes())
        .merge(sidecars::proxy::routes(ui.clone()))
        .fallback({
            let ui = ui.clone();
            let app = state.clone();
            move |req: Request| {
                let (ui, app) = (ui.clone(), app.clone());
                async move {
                    match previews::fallback(&app, req).await {
                        Ok(response) => response,
                        Err(req) => host::ui::serve(&ui, req).await,
                    }
                }
            }
        })
        .layer(from_fn_with_state(state.clone(), auth::admit));
    let local = if cli_pairing {
        state.remote_control.enable_cli_pairing(&state);
        local.merge(remote_control::cli_pair::routes())
    } else {
        local
    }
    .layer(from_fn_with_state(state.clone(), previews::admit_local))
    .layer(from_fn(panic_guard::catch))
    .with_state(state.clone());
    tokio::spawn(auth::Auth::sweep(state.clone(), shutdown.clone()));
    tokio::spawn(events::bridge_with_boot(state.clone(), shutdown.clone(), launch.start_opencode_on_boot));
    tokio::spawn(meta::releases::run(state.clone(), shutdown.clone()));
    let local_url = format!("http://127.0.0.1:{port}");
    let mut runtime_record = if launch.desktop_daemon {
        let runtime_path = state.data.join(host::daemon::RUNTIME_FILE);
        let attach_token = state.auth.install_attach_token(runtime_path)?;
        let info = host::daemon::RuntimeInfo {
            version: 1,
            pid: std::process::id(),
            start_id: uuid::Uuid::new_v4().to_string(),
            url: local_url.clone(),
            server_id: runtime_server_id.map(|id| id.to_string()),
            server_version: config::VERSION.to_owned(),
            cookie_name: state.auth.cookie_name().to_owned(),
            attach_token,
        };
        Some(host::daemon::RuntimeRecord::publish(&state.data, &info)?)
    } else {
        None
    };
    if launch.serve {
        // The remote listener is HTTPS when enabled, else the (then visible) HTTP one.
        host::announce(&local_url, Some(remote_url.unwrap_or(format!("http://localhost:{port}"))).as_deref());
        if cli_pairing && !launch.remote_control && !host::native_parent::available() && !launch.desktop_daemon {
            remote_control::cli_pair::announce_direct_hint(&state);
        }
    } else {
        println!("{local_url}");
    }
    if launch.desktop_daemon {
        opencode::login_start::refresh(&state);
    }
    if launch.remote_control {
        tokio::spawn(remote_control::cli_pair::start(state.clone(), shutdown.clone()));
    } else {
        let resume_state = state.clone();
        tokio::spawn(async move {
            resume_state.remote_control.resume(&resume_state).await;
        });
    }
    let done = shutdown.clone();
    let local_state = state.clone();
    let rc_state = state.clone();
    let rc_shutdown = shutdown.clone();
    let remote_control_shutdown = tokio::spawn(async move {
        rc_shutdown.cancelled().await;
        rc_state.remote_control.shutdown(&rc_state).await
    });
    let served = shared::serve_local(listener, local, done, move || {
        // Event streams end, as `closeSseClients` does, so the drain can finish.
        local_state.events.shutdown.cancel();
        local_state.auth.clear_attach_token();
        // Fail pending native-parent and HTTP developer calls immediately so handlers don't block shutdown.
        host::native_parent::close();
        local_state.automation_pins.close_channel();
        local_state.wake_lock.clear_all();
    })
    .await;
    shutdown.cancel();
    state.auth.clear_attach_token();
    // On an ordinary stop, remove `runtime.json` right away (no delay). On a restart, keep
    // `runtime.json` and `server.lock` until right before replacement starts so a newly opened
    // desktop window sees the lock held and waits instead of spawning a competing server.
    if !intent.restart_requested()
        && let Some(mut record) = runtime_record.take()
    {
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            tokio::task::spawn_blocking(move || {
                let _ = record.remove();
            }),
        )
        .await;
    }
    host::native_parent::close();
    state.automation_pins.close_channel();
    state.wake_lock.clear_all();
    browser_holds.await?;
    agent_tools.await?;
    // Wait for local HTTP, HTTPS, Remote Control tunnel/ingress, and automation bridge handlers
    // to finish within their own contractual deadlines before tearing down plugin leases and
    // removing the bridge registration (TS `http-server.ts:243-273`, `index.ts:753-768`, `shutdown.ts:130-146`).
    let (remote, remote_control_ok, bridge_ok, previews_ok, telegram_ok, discord_ok, slack_ok, missions_engine_ok) = tokio::join!(
        async {
            match remote {
                Some(task) => task.await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string())),
                None => Ok(()),
            }
        },
        async { matches!(remote_control_shutdown.await, Ok(true)) },
        async {
            match bridge {
                Some(task) => matches!(task.await, Ok(Ok(()))),
                None => true,
            }
        },
        async { matches!(previews.await, Ok(true)) },
        async { matches!(telegram.await, Ok(true)) },
        async { matches!(discord.await, Ok(true)) },
        async { matches!(slack.await, Ok(true)) },
        async { matches!(missions_engine.await, Ok(true)) }
    );
    // Drain local, remote, and automation bridge HTTP listeners before tearing down plugin leases
    // and removing the bridge registration (TS `index.ts:753-767`, `shutdown.ts:130-147`). Each
    // internal lifecycle shutdown step has its own bounded timeout so awaiting completion never
    // abandons lease disposal prematurely.
    plugins_stop.cancel();
    let (plugins_ok, bridge_removed_ok) = tokio::join!(
        async {
            match plugins {
                Some(task) => matches!(task.await, Ok(Ok(()))),
                None => true,
            }
        },
        async {
            const REMOVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
            match bridge_record {
                Some(mut record) => match tokio::time::timeout(
                    REMOVE_TIMEOUT,
                    tokio::task::spawn_blocking(move || {
                        let res = record.remove();
                        (res, record)
                    }),
                )
                .await
                {
                    Ok(Ok((Ok(()), _record))) => true,
                    Ok(Ok((Err(_), mut record))) => {
                        // One more cleanup retry after plugin teardown settles, matching TS
                        // `shutdown.ts:85-103` where the cleanup callback stays reusable.
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        matches!(
                            tokio::time::timeout(REMOVE_TIMEOUT, tokio::task::spawn_blocking(move || record.remove()))
                                .await,
                            Ok(Ok(Ok(())))
                        )
                    }
                    _ => false,
                },
                None => true,
            }
        }
    );
    let bridge_ok = bridge_ok && bridge_removed_ok;
    host::native_parent::close();
    if !launch.serve {
        served?;
        remote?;
        if !remote_control_ok {
            return Err("Remote Control shutdown incomplete".into());
        }
        if !bridge_ok {
            return Err("automation bridge shutdown drain timed out".into());
        }
        if !plugins_ok {
            return Err("plugin lease disposal failed".into());
        }
        if !previews_ok {
            return Err("Saved-server forwards did not close in time".into());
        }
        if !telegram_ok {
            return Err("Telegram bridge worker did not stop cleanly".into());
        }
        if !discord_ok {
            return Err("Discord bridge worker did not stop cleanly".into());
        }
        if !slack_ok {
            return Err("Slack bridge worker did not stop cleanly".into());
        }
        if !missions_engine_ok {
            return Err("Missions engine did not stop cleanly".into());
        }
        let ports = host::relaunch::BoundPorts {
            http: host::relaunch::PortCarryover { requested: requested_http, bound: port },
            https: requested_https
                .zip(https_port)
                .map(|(requested, bound)| host::relaunch::PortCarryover { requested, bound }),
        };
        return Ok(RunOutcome {
            complete: true,
            intent,
            ports,
            data: data_dir,
            restart_mode: None,
            runtime_record,
            server_lock,
        });
    }
    Ok(RunOutcome {
        complete: served.is_ok()
            && remote.is_ok()
            && remote_control_ok
            && bridge_ok
            && plugins_ok
            && previews_ok
            && telegram_ok
            && discord_ok
            && slack_ok
            && missions_engine_ok,
        intent,
        ports: host::relaunch::BoundPorts {
            http: host::relaunch::PortCarryover { requested: requested_http, bound: port },
            https: requested_https
                .zip(https_port)
                .map(|(requested, bound)| host::relaunch::PortCarryover { requested, bound }),
        },
        data: data_dir,
        restart_mode: host::relaunch::drained_restart_mode(),
        runtime_record,
        server_lock,
    })
}

/// Routes served by both the local listener and the paired-device listeners, behind their own gates.
fn shared_routes(shutdown: &CancellationToken, intent: &host::relaunch::ShutdownIntent) -> Router<Shared> {
    Router::new()
        .merge(meta::routes())
        .merge(auth::routes())
        .merge(temporary_workspaces::routes())
        .merge(workspaces::routes())
        .merge(files::routes())
        .merge(search::routes())
        .merge(git::routes())
        .merge(worktrees::routes())
        .merge(storage::routes())
        .merge(settings::routes())
        .merge(memory::routes())
        .merge(direct::routes())
        .merge(telegram::routes())
        .merge(discord::routes())
        .merge(slack::routes())
        .merge(subagent_depth::routes())
        .merge(opencode_settings::routes())
        .merge(plugin_controls::routes())
        .merge(integrations::routes())
        .merge(sessions::routes(shutdown.clone()))
        .merge(events::routes())
        .merge(extensions::routes())
        .merge(missions::routes())
        .merge(sidecars::routes())
        .merge(speech::routes())
        .merge(usage::routes())
        .merge(provider_usage::routes())
        .merge(previews::routes())
        .merge(push::routes())
        .merge(native_browser::routes())
        .merge(automation::developer_routes())
        .merge(opencode::routes())
        .merge(opencode_proxy::routes())
        .merge(opencode::install::routes())
        .merge(host::upgrade::routes(shutdown.clone(), intent.clone()))
        .merge(service::shutdown_routes(shutdown.clone(), intent.clone()))
}
