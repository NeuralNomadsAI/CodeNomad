use super::super::*;
use super::{target, window};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

fn view(holds: &Holds, workspace: &str) -> Uuid {
    let owners = [workspace.to_owned()];
    holds.windows("s", &owners)[0].id
}

#[tokio::test]
async fn an_asked_window_opens_keeps_its_page_and_is_never_replaced() {
    let holds = Holds::default();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let opened = Arc::new(AtomicBool::new(false));
    // The phone, with the preview in front of the user, is where `tabs.open` goes.
    let log = commands.clone();
    window(&holds, target("phone", "s"), move |method, params| {
        if method == "browser.execute" {
            log.lock().unwrap().push(("phone", params["command"].clone()));
        }
        Ok(json!({"owns":true, "available":true, "activePreview":true, "target":"phone:1", "registration":"phone"}))
    });
    let (log, shown) = (commands.clone(), opened.clone());
    window(&holds, target("pc", "s"), move |method, params| {
        if method == "browser.execute" {
            log.lock().unwrap().push(("pc", params["command"].clone()));
            shown.store(true, Ordering::Release);
            return Ok(json!({"url":"https://example.test/", "registration":"pc"}));
        }
        Ok(match shown.load(Ordering::Acquire) {
            true => json!({"owns":true, "available":true, "target":"pc:1", "registration":"pc"}),
            false => json!({"owns":true, "hasPreview":false, "available":false}),
        })
    });
    let owners = ["phone".to_owned(), "pc".to_owned()];
    let pc = view(&holds, "pc");
    let mut tab = tab::Tab::new("s", &holds);
    tab.refresh(&owners).await;
    let open = json!({"action":{"type":"tabs.open", "focus":false}});

    let first = tab.open_on(pc, &open, &owners).await;
    assert_eq!(first["type"], "success", "{first}");
    let id = first["result"]["value"]["id"].clone();
    let listed = tab.run(&json!({"action":{"type":"tabs.list"}}), &owners).await;
    assert!(listed["result"]["value"]["tabs"].as_array().unwrap().iter().any(|page| page["id"] == id), "{listed}");
    let again = tab.open_on(pc, &open, &owners).await;
    assert_eq!(again["result"]["value"]["id"], id);
    assert_eq!(again["result"]["value"]["generation"], first["result"]["value"]["generation"]);

    holds.release(pc);
    assert_eq!(tab.open_on(pc, &open, &owners).await["type"], "failure");
    // Without an address, each opening only shows the page; none reached the other window.
    assert_eq!(*commands.lock().unwrap(), vec![("pc", json!({"action":"open"})); 2]);
}

#[tokio::test]
async fn targets_list_tabs_of_windows_and_held_views_once() {
    let holds = Holds::default();
    let (window_instance, computer) = (Some("win-1".into()), Some("DESK".into()));
    let desktop = Desktop { window_instance, computer, tab: Some("tab-1".into()) };
    let silent = |_: &str, _: &Value| Err("unused".to_owned());
    window(&holds, Target { desktop, ..target("pc", "s") }, silent);
    window(&holds, Target { local: false, ..target("tablet", "s") }, silent);
    let held = holds.windows("s", &["pc".to_owned(), "tablet".to_owned()]);
    // The PC's second tab shows another conversation: only its window lists it.
    let windows = [json!({"runId":"run", "windowInstance":"win-1", "focused":true, "host":"DESK", "tabs":[
        {"tab":"tab-0", "workspace":"other", "active":true, "hasPreview":false},
        {"tab":"tab-1", "workspace":"pc", "active":false, "hasPreview":false},
    ]})];
    let pc = view(&holds, "pc");
    let pages = json!([[pc, {"tabID":"tab_1"}, {"proxied":false}]]);
    let rows = explicit::rows(&windows, &held, &pages);
    let row = |target: &str| rows.iter().find(|row| row["target"] == target).unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(row("win-1/tab-0/other")["local"], true);
    assert_eq!(row("win-1/tab-0/other")["hasPreview"], false);
    assert_eq!(row("win-1/tab-1/pc")["page"]["tabID"], "tab_1");
    assert_eq!(row("win-1/tab-1/pc")["hasPreview"], true);
    let tablet = view(&holds, "tablet");
    assert_eq!(row(&format!("{tablet}/tablet"))["local"], false);
    assert_eq!(row(&format!("{tablet}/tablet"))["hasPreview"], false);
}

#[tokio::test]
async fn two_tabs_of_a_window_on_one_workspace_are_two_targets() {
    let holds = Holds::default();
    let commands = Arc::new(Mutex::new(Vec::new()));
    for key in ["tab-0", "tab-1"] {
        let desktop = Desktop { window_instance: Some("win-1".into()), computer: None, tab: Some(key.into()) };
        let log = commands.clone();
        window(&holds, Target { desktop, ..target("pc", "s") }, move |method, _| {
            let url = format!("https://{key}.test/");
            if method == "browser.execute" {
                log.lock().unwrap().push(key);
                return Ok(json!({"url":url, "registration":key}));
            }
            let witness = format!("{key}:1");
            Ok(json!({"owns":true, "available":true, "target":witness, "registration":key, "url":url}))
        });
    }
    let owners = ["pc".to_owned()];
    let held = holds.windows("s", &owners);
    let windows = [json!({"runId":"run", "windowInstance":"win-1", "tabs":[
        {"tab":"tab-0", "workspace":"pc"},
        {"tab":"tab-1", "workspace":"pc"},
    ]})];
    let mut tab = tab::Tab::new("s", &holds);
    tab.refresh(&owners).await;
    let pages: Value = tab.pages_by_window().map(|(id, page, capabilities)| json!([id, page, capabilities])).collect();
    let rows = explicit::rows(&windows, &held, &pages);
    assert_eq!(rows.len(), 2, "{rows:?}");
    for key in ["tab-0", "tab-1"] {
        let row = rows.iter().find(|row| row["target"] == format!("win-1/{key}/pc")).unwrap();
        assert_eq!(row["page"]["url"], format!("https://{key}.test/"));
    }

    // The older view, which `tabs.open` would not choose.
    let chosen = "win-1/tab-0/pc";
    assert_eq!(explicit::listed(&windows, chosen).unwrap().2, "tab-0");
    let asked = held.iter().find(|view| explicit::served(view) == chosen).unwrap().id;
    let opened = tab.open_on(asked, &json!({"action":{"type":"tabs.open", "focus":false}}), &owners).await;
    assert_eq!(opened["type"], "success", "{opened}");
    assert_eq!(*commands.lock().unwrap(), ["tab-0"]);
}
