use super::*;
use crate::{
    files::test_http::{Http, Request, wait_woken, wake_channel},
    launcher, shell,
};
use codenomad_client::catalog::{CreationRefused, RefusedOpenCode};
use rune::{Env, Runtime};
use serde_json::{Value, json};
use std::{sync::mpsc, time::Duration};

const STATUS: &str = "GET /api/opencode/update?local=1 ";

/// The status with the recent release installed: the old service still runs ("restart"), nothing
/// runs ("stopped") or the new one does ("ready").
fn status(service: &str) -> Value {
    let daemon = if service == "ready" { "2.6.7" } else { "2.4.2" };
    let state = if service == "restart" {
        "restart_required"
    } else {
        service
    };
    json!({"state": "ready", "serviceState": state, "canRestart": true,
        "currentVersion": "2.6.7", "daemonVersion": daemon, "minimumVersion": "2.6.7"})
}

struct Window {
    http: Http,
    rt: Runtime<State>,
    woken: mpsc::Receiver<()>,
}

impl Window {
    fn new(http: Http) -> Self {
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
        let (wake, woken) = wake_channel();
        s.wake = wake.clone();
        let l = s.screen.launcher_mut().unwrap();
        l.wake = wake;
        l.connection = Some(http.backend.clone());
        let rt = Runtime::new(s, crate::view, (1280.0, 900.0), Env::new(false, 1.0));
        Self { http, rt, woken }
    }

    fn step(&mut self) {
        self.rt.update(|s, tx| {
            let _ = launcher::poll(s, tx);
            let _ = shell::temporary::poll(s, tx);
        });
        self.rt.frame(0.02);
    }

    fn until(&mut self, label: &str, done: impl Fn(&Runtime<State>) -> bool) {
        let woken = std::mem::replace(&mut self.woken, mpsc::channel().1);
        wait_woken(&woken, Duration::from_secs(30), label, || {
            self.step();
            done(&self.rt)
        });
        self.woken = woken;
    }

    async fn expect(&self, start: &str) -> Request {
        let request = self.http.accept().await;
        assert!(request.header.starts_with(start), "{}", request.header);
        request
    }
    /// Answers the next status read. Anything else sent instead fails the test.
    async fn read(&mut self, service: &str) {
        let request = self.expect(STATUS).await;
        while self.woken.try_recv().is_ok() {}
        request.reply(200, status(service)).await;
        let _ = self.woken.recv_timeout(Duration::from_secs(1));
        self.step();
    }

    /// The window comes back in front: the service is read again.
    async fn look(&mut self, service: &str) {
        self.rt
            .update(|s, tx| shell::notifications::focus_changed(s, true, tx));
        self.read(service).await;
    }

    async fn refuse(&self, request: Request) {
        let refusal = json!({"error": "opencode_update_required",
            "actualVersion": "2.4.2", "minimumVersion": "2.6.7"});
        request.reply(426, refusal).await;
    }

    fn refused(&mut self) {
        self.until("the refusal", |rt| {
            let l = rt.state.screen.launcher().unwrap();
            !l.pending && l.error == Some(KEY)
        });
    }

    async fn refuse_folder(&mut self, folder: &str) {
        let request = self.expect("POST /api/workspaces ").await;
        assert_eq!(request.body["path"], folder);
        self.refuse(request).await;
        self.refused();
    }

    async fn open_refused(&mut self, folder: &str) {
        self.rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().folder = rune::TextEdit::new(folder);
            launcher::open(s, tx);
        });
        self.refuse_folder(folder).await;
    }

    async fn refuse_temporary(&mut self, folder: &str) {
        let request = self.expect("POST /api/workspaces/temporary ").await;
        request.reply(200, json!({"path": folder})).await;
        self.until("the temporary folder", |rt| {
            rt.state.screen.launcher().unwrap().pending
        });
        let open = self.expect("POST /api/workspaces ").await;
        self.refuse(open).await;
        // The refused job removes the folder before it answers.
        let abandon = self.expect("POST /api/workspaces/temporary/abandon ").await;
        abandon.reply(200, json!({})).await;
        self.refused();
    }

    fn shows(&mut self, key: &str) -> bool {
        self.rt.find(key).is_some()
    }
}

#[test]
fn a_temporary_tab_is_tried_again_once() {
    let http = Http::attested("update-server", &["temporary-workspaces"]);
    platform::block_on(async {
        let mut w = Window::new(http);
        w.rt.update(|s, tx| assert!(shell::temporary::create(s, tx)));
        w.refuse_temporary("/tmp/cn-1").await;
        w.read("restart").await;
        w.look("ready").await;
        w.refuse_temporary("/tmp/cn-2").await;
        // Refused by a service read as recent enough: no third folder, only Retry.
        w.read("ready").await;
        w.look("ready").await;
        assert!(w.shows("launcher-opencode-retry"));
    });
}

#[test]
fn only_the_restart_answer_changes_the_notice_and_its_failure_stays() {
    let http = Http::attested("update-server", &[]);
    platform::block_on(async {
        let mut w = Window::new(http);
        w.open_refused("/repo").await;
        w.read("restart").await;
        w.rt.click("launcher-opencode-restart");
        let restart = w.expect("POST /api/opencode/service ").await;
        // Neither the window coming back nor Settings reads a service that is restarting.
        w.rt.update(|s, tx| shell::notifications::focus_changed(s, true, tx));
        w.rt.update(|s, _| s.settings.shared.borrow_mut().opencode_actions += 1);
        w.step();
        w.http.quiet().await;
        assert!(w.shows("launcher-opencode-restart") && !w.shows("launcher-opencode-retry"));
        restart.reply(500, json!({})).await;
        w.until("the failure", |rt| {
            rt.a11y_json().contains("launcher-opencode-failed")
        });
        w.read("stopped").await;
        assert!(w.shows("launcher-opencode-failed") && w.shows("launcher-opencode-retry"));
    });
}

#[test]
fn a_restart_answered_with_a_service_error_is_said() {
    let http = Http::attested("update-server", &[]);
    platform::block_on(async {
        let mut w = Window::new(http);
        w.open_refused("/repo").await;
        w.read("restart").await;
        w.rt.click("launcher-opencode-restart");
        let restart = w.expect("POST /api/opencode/service ").await;
        restart.reply(200, status("error")).await;
        w.until("the failure", |rt| {
            rt.a11y_json().contains("launcher-opencode-failed")
        });
        let shared = w.rt.state.settings.shared.borrow();
        assert!(!shared.refusal_restart_unconfirmed);
    });
}

#[test]
fn a_restart_reopens_a_folder_after_the_service_was_seen_stopped() {
    let http = Http::attested("update-server", &[]);
    platform::block_on(async {
        let mut w = Window::new(http);
        w.open_refused("/repo").await;
        w.read("stopped").await;
        // A stopped service is no success: nothing is tried by itself.
        for _ in 0..6 {
            w.look("stopped").await;
        }
        // An OpenCode action ending in Settings reads the service too.
        w.rt.update(|s, _| s.settings.shared.borrow_mut().opencode_actions += 1);
        w.step();
        w.read("restart").await;
        w.rt.click("launcher-opencode-restart");
        let restart = w.expect("POST /api/opencode/service ").await;
        assert_eq!(restart.body["restart"], true);
        restart.reply(200, status("ready")).await;
        w.until("the retry", |rt| {
            rt.state.screen.launcher().unwrap().pending
        });
        let again = w.expect("POST /api/workspaces ").await;
        assert_eq!(again.body["path"], "/repo");
    });
}

#[test]
fn a_second_folder_has_its_own_retry() {
    let http = Http::attested("update-server", &[]);
    platform::block_on(async {
        let mut w = Window::new(http);
        w.open_refused("/first").await;
        w.read("restart").await;
        w.look("ready").await;
        w.refuse_folder("/first").await;
        w.read("ready").await;
        w.open_refused("/second").await;
        w.read("restart").await;
        w.look("ready").await;
        let again = w.expect("POST /api/workspaces ").await;
        assert_eq!(again.body["path"], "/second");
    });
}

#[test]
fn a_folder_refused_without_opencode_reopens_once_it_is_installed() {
    let http = Http::attested("update-server", &[]);
    platform::block_on(async {
        let mut w = Window::new(http);
        w.rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().folder = rune::TextEdit::new("/repo");
            launcher::open(s, tx);
        });
        let request = w.expect("POST /api/workspaces ").await;
        let refusal = json!({"error": "opencode_update_required", "reason": "missing"});
        request.reply(426, refusal).await;
        w.refused();
        assert!(w.shows("launcher-opencode-update"));
        let request = w.expect(STATUS).await;
        request.reply(200, json!({"state": "missing"})).await;
        w.until("the status", |rt| {
            let l = rt.state.screen.launcher().unwrap();
            l.opencode_update.as_ref().is_some_and(|r| r.read.is_none())
        });
        // The installation of Settings leaves the service stopped: opening the folder starts it.
        w.rt.update(|s, _| s.settings.shared.borrow_mut().opencode_actions += 1);
        w.step();
        w.read("stopped").await;
        let again = w.expect("POST /api/workspaces ").await;
        assert_eq!(again.body["path"], "/repo");
    });
}

#[test]
fn a_retry_that_cannot_start_leaves_the_notice() {
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    let l = s.screen.launcher_mut().unwrap();
    // Without a server, no temporary folder can be asked for.
    l.connection = None;
    let refused = CreationRefused {
        opencode: Some(RefusedOpenCode::Missing),
    };
    record(l, &job_error("rune.open_error", Box::new(refused)), true);
    let mut rt = Runtime::new(s, crate::view, (1280.0, 900.0), Env::new(false, 1.0));
    rt.frame(0.02);
    rt.click("launcher-opencode-retry");
    rt.frame(0.02);
    assert!(rt.find("launcher-opencode-retry").is_some());
}
