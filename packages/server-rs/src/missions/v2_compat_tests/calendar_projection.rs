use super::*;

fn profiles_json() -> Value {
    json!({
        "coordinator": { "model": { "providerID": "anthropic", "id": "claude-opus-5-5", "variant": "high" } },
        "roles": { "worker": { "agent": "general", "model": { "providerID": "openai", "id": "gpt-6.2-sol" } } }
    })
}

#[test]
fn calendar_create_and_view_preserve_parent_id_and_match_client_schema() {
    let create_req = json!({
        "configuration": {
            "title": "Sub Sync",
            "objective": "Run nightly sub-mission",
            "template": "custom",
            "taskMode": "native",
            "parentID": "msn_root",
            "profiles": profiles_json(),
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]
            }
        },
        "paused": true
    });
    let rpc_input = build_calendar_create_input(&create_req, Some("cal_client_9")).unwrap();
    assert_eq!(rpc_input["profiles"], profiles_json());
    let save_input = build_calendar_save_input(
        "msn_child",
        "cal_client_9",
        &json!({ "configuration": { "profiles": profiles_json() } }),
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(save_input["profiles"], profiles_json());
    assert_eq!(rpc_input["parentID"], "msn_root");
    assert_eq!(rpc_input["start"], false);
    assert_eq!(rpc_input["schedules"][0]["id"], "cal:cal_client_9");
    assert_eq!(rpc_input["schedules"][0]["kind"], "mission");
    assert_eq!(rpc_input["schedules"][0]["trigger"]["cron"], "0 9 * * *");

    let mut tagged_doc = child_draft_doc();
    tagged_doc["schedules"][0]["id"] = json!("cal:cal_client_9");
    tagged_doc["schedules"][0]["kind"] = json!("mission");
    tagged_doc["profiles"] = profiles_json();
    let view = project_calendar_view(&tagged_doc, &HashMap::new()).unwrap();
    assert_eq!(view["mission"]["profiles"], profiles_json());
    assert_eq!(project_map_header(&tagged_doc, "proj_1", "/repo", "/repo")["root"]["profiles"], profiles_json());
    assert_eq!(view["id"], "cal_client_9");
    assert_eq!(view["paused"], false);
    assert_eq!(view["missionID"], "msn_child");
    assert_eq!(view["mission"]["parentID"], "msn_root");
    assert_eq!(view["rules"][0]["automationID"], "aut_child_0");
    assert_eq!(view["rules"][0]["tz"], "UTC");
    assert_eq!(view["launch"], json!({ "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }] }));
    assert!(view.get("available").is_none());
    assert!(view.get("state").is_none());

    let unsupported_event_req = json!({
        "configuration": {
            "title": "Unsupported Event",
            "objective": "Watch mission completion",
            "launch": {
                "when": [{ "kind": "mission-completed", "missionID": "msn_other" }]
            }
        }
    });
    let err = build_calendar_create_input(&unsupported_event_req, Some("cal_event")).unwrap_err();
    assert_eq!(err.0, Status::UNPROCESSABLE_ENTITY);
    assert_eq!(err.1.0["code"], "calendar-unsupported");
    assert_eq!(err.1.0["reason"], "event");
}

#[test]
fn calendar_create_maps_event_conditions_with_polling_and_cron_triggers() {
    let event_only_req = json!({
        "configuration": {
            "title": "Watch PRs",
            "objective": "Review incoming pull requests",
            "launch": {
                "when": [
                    { "kind": "github-pull-request", "repository": "org/repo", "author": "octocat" },
                    {
                        "kind": "repository-activity",
                        "provider": "github",
                        "host": "github.com",
                        "repository": "org/repo",
                        "event": "pull-request-created",
                        "author": "dependabot[bot]"
                    }
                ]
            }
        }
    });
    let input = build_calendar_create_input(&event_only_req, Some("cal_evt_1")).unwrap();
    let schedules = input["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["id"], "cal:cal_evt_1");
    assert_eq!(schedules[0]["trigger"], json!({ "type": "every", "every": "15 minutes" }));
    assert_eq!(
        schedules[0]["conditions"],
        json!([
            { "kind": "github-pull-request", "repository": "org/repo", "author": "octocat" },
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "org/repo",
                "event": "pull-request-opened",
                "author": "dependabot[bot]"
            }
        ])
    );

    let cron_with_condition_req = json!({
        "configuration": {
            "title": "Morning check",
            "objective": "Run when files changed",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "Europe/Paris" },
                    { "kind": "files-changed", "paths": ["Cargo.toml"] }
                ]
            }
        }
    });
    let gated = build_calendar_create_input(&cron_with_condition_req, Some("cal_evt_2")).unwrap();
    let gated_schedules = gated["schedules"].as_array().unwrap();
    assert_eq!(gated_schedules.len(), 1);
    assert_eq!(gated_schedules[0]["trigger"], json!({ "type": "cron", "cron": "0 9 * * *", "tz": "Europe/Paris" }));
    assert_eq!(gated_schedules[0]["conditions"], json!([{ "kind": "files-changed", "paths": ["Cargo.toml"] }]));

    let mut roundtrip_doc = child_draft_doc();
    roundtrip_doc["schedules"] = Value::Array(schedules.clone());
    let view = project_calendar_view(&roundtrip_doc, &HashMap::new()).unwrap();
    assert_eq!(view["launch"]["when"], event_only_req["configuration"]["launch"]["when"]);
}

#[test]
fn calendar_view_retains_disabled_cron_and_non_default_event_poll() {
    // A Mission with a disabled cron (even alongside an enabled cron) omits `launch` so the
    // editor retains the stored policy rather than silently re-enabling the disabled rule.
    let mut disabled_cron_doc = child_draft_doc();
    disabled_cron_doc["schedules"] = json!([
        {
            "id": "cal:cal_disabled_set",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        },
        {
            "id": "sch_disabled_eve",
            "name": "Evening",
            "kind": "mission",
            "enabled": false,
            "automationID": "aut_e",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }
        }
    ]);
    let disabled_view = project_calendar_view(&disabled_cron_doc, &HashMap::new()).unwrap();
    assert!(disabled_view.get("launch").is_none(), "disabled cron schedule must stay retained rather than editable");
    assert_eq!(disabled_view["rules"].as_array().unwrap().len(), 2);

    // A two-hour event poll also omits `launch` so changing a repository cannot silently
    // downgrade the cadence to 15 minutes; title-only edits omit `launch` and keep the 2h poll.
    let mut poll_2h_doc = child_draft_doc();
    poll_2h_doc["schedules"] = json!([{
        "id": "cal:cal_poll_2h",
        "name": "Every 2h PR watch",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_2h",
        "trigger": { "type": "every", "every": "2 hours" },
        "conditions": [{ "kind": "github-pull-request", "repository": "org/repo" }]
    }]);
    let poll_2h_view = project_calendar_view(&poll_2h_doc, &HashMap::new()).unwrap();
    assert!(poll_2h_view.get("launch").is_none(), "non-15-minute event poll must stay retained rather than editable");
    let title_only = json!({ "configuration": { "title": "Renamed 2h watch" } });
    let update =
        build_calendar_save_input("msn_child", "cal_poll_2h", &title_only, Some(&poll_2h_doc)).unwrap().unwrap();
    assert_eq!(update["title"], "Renamed 2h watch");
    assert!(update.get("schedules").is_none());
}

#[test]
fn one_time_launch_maps_to_an_at_trigger_and_projects_back() {
    let once = json!({ "kind": "at", "at": "2026-12-24T09:30", "zone": "Europe/Paris" });
    let input = build_calendar_create_input(
        &json!({ "configuration": { "title": "Once", "objective": "Run once", "launch": { "when": [once.clone()] } } }),
        Some("cal_once"),
    )
    .unwrap();
    assert_eq!(
        input["schedules"][0]["trigger"],
        json!({ "type": "at", "at": "2026-12-24T09:30", "tz": "Europe/Paris" })
    );
    assert!(input["schedules"][0].get("conditions").is_none());

    let mut doc = child_draft_doc();
    doc["schedules"] = input["schedules"].clone();
    let view = project_calendar_view(&doc, &HashMap::new()).unwrap();
    assert_eq!(view["launch"]["when"], json!([once]));

    // A one-time launch carries no event condition.
    let mixed = json!({ "configuration": { "title": "Mixed", "objective": "Mixed", "launch": { "when": [
        once, { "kind": "files-changed", "paths": ["Cargo.toml"] }
    ] } } });
    assert!(build_calendar_create_input(&mixed, Some("cal_mixed_once")).is_err());
}

#[test]
fn calendar_view_round_trip_retains_lossy_schedules_and_projects_exact_ones() {
    // 1. `repository-activity` with `activity: "issues"` would rewrite into `event` on save -> retained.
    let mut activity_doc = child_draft_doc();
    activity_doc["schedules"] = json!([{
        "id": "cal:cal_act_issues",
        "name": "Issues activity",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_act",
        "trigger": { "type": "every", "every": "15 minutes" },
        "conditions": [{
            "kind": "repository-activity",
            "provider": "github",
            "host": "github.com",
            "repository": "org/repo",
            "activity": "issues"
        }]
    }]);
    let activity_view = project_calendar_view(&activity_doc, &HashMap::new()).unwrap();
    assert!(
        activity_view.get("launch").is_none(),
        "activity: issues schedule must stay retained rather than rewriting to event form"
    );

    // 2. Two enabled schedules sharing the same cron would collapse into one row -> retained.
    let mut dup_cron_doc = child_draft_doc();
    dup_cron_doc["schedules"] = json!([
        {
            "id": "cal:cal_dup_cron",
            "name": "Morning A",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_a",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        },
        {
            "id": "sch_dup_b",
            "name": "Morning B",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_b",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        }
    ]);
    let dup_cron_view = project_calendar_view(&dup_cron_doc, &HashMap::new()).unwrap();
    assert!(
        dup_cron_view.get("launch").is_none(),
        "duplicate cron schedules must stay retained rather than collapsing into one"
    );

    // 3. Zoned 15-minute event poll would lose its explicit tz on rebuild -> retained.
    let mut zoned_poll_doc = child_draft_doc();
    zoned_poll_doc["schedules"] = json!([{
        "id": "cal:cal_zoned_poll",
        "name": "Zoned 15m poll",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_zp",
        "trigger": { "type": "every", "every": "15 minutes", "tz": "Europe/Paris" },
        "conditions": [{ "kind": "github-security-alert", "repository": "org/repo" }]
    }]);
    let zoned_poll_view = project_calendar_view(&zoned_poll_doc, &HashMap::new()).unwrap();
    assert!(
        zoned_poll_view.get("launch").is_none(),
        "zoned 15-minute event poll must stay retained rather than dropping tz"
    );

    // 4. Plain enabled mission cron round-trips cleanly -> projects as editable.
    let mut plain_cron_doc = child_draft_doc();
    plain_cron_doc["schedules"] = json!([{
        "id": "cal:cal_plain_cron",
        "name": "Morning",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_plain",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
    }]);
    let plain_view = project_calendar_view(&plain_cron_doc, &HashMap::new()).unwrap();
    assert_eq!(plain_view["launch"]["when"], json!([{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]));

    // 5. Enabled mission cron with a supported condition round-trips cleanly -> projects as editable.
    let mut cron_cond_doc = child_draft_doc();
    cron_cond_doc["schedules"] = json!([{
        "id": "cal:cal_cron_cond",
        "name": "Morning gated",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_gated",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "Europe/Paris" },
        "conditions": [{ "kind": "files-changed", "paths": ["Cargo.toml"] }]
    }]);
    let cron_cond_view = project_calendar_view(&cron_cond_doc, &HashMap::new()).unwrap();
    assert_eq!(
        cron_cond_view["launch"]["when"],
        json!([
            { "kind": "cron", "expression": "0 9 * * *", "zone": "Europe/Paris" },
            { "kind": "files-changed", "paths": ["Cargo.toml"] }
        ])
    );

    // 6. File path with trailing whitespace cannot round-trip literally -> retained.
    let mut trailing_space_doc = child_draft_doc();
    trailing_space_doc["schedules"] = json!([{
        "id": "cal:cal_trail_ws",
        "name": "Trailing space path",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_ws",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
        "conditions": [{ "kind": "files-changed", "paths": ["fixtures/report "] }]
    }]);
    let trailing_view = project_calendar_view(&trailing_space_doc, &HashMap::new()).unwrap();
    assert!(
        trailing_view.get("launch").is_none(),
        "files-changed path with trailing whitespace must stay retained rather than silently trimming"
    );

    // 7. `branch-commits` directory with trailing whitespace cannot round-trip literally -> retained.
    let mut trailing_dir_doc = child_draft_doc();
    trailing_dir_doc["schedules"] = json!([{
        "id": "cal:cal_trail_dir",
        "name": "Trailing space dir",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_dir_ws",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
        "conditions": [{ "kind": "branch-commits", "directory": "/repo/work ", "ref": "refs/heads/main" }]
    }]);
    let trailing_dir_view = project_calendar_view(&trailing_dir_doc, &HashMap::new()).unwrap();
    assert!(
        trailing_dir_view.get("launch").is_none(),
        "branch-commits directory with trailing whitespace must stay retained rather than silently trimming"
    );
}

#[test]
fn calendar_view_omits_launch_for_prompt_and_shell_schedules() {
    let mut prompt_doc = child_draft_doc();
    prompt_doc["schedules"] = json!([{
        "id": "cal:cal_prompt_1",
        "name": "Prompt tick",
        "kind": "prompt",
        "prompt": "Summarize open PRs",
        "enabled": true,
        "automationID": "aut_prompt_1",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
    }]);
    let prompt_view = project_calendar_view(&prompt_doc, &HashMap::new()).unwrap();
    assert!(
        prompt_view.get("launch").is_none(),
        "prompt schedules must not project as editable mission launch criteria"
    );
    assert_eq!(prompt_view["rules"].as_array().unwrap().len(), 1);

    let mut shell_doc = child_draft_doc();
    shell_doc["schedules"] = json!([{
        "id": "cal:cal_shell_1",
        "name": "Shell check",
        "kind": "shell",
        "command": "git status",
        "enabled": true,
        "automationID": "aut_shell_1",
        "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
    }]);
    let shell_view = project_calendar_view(&shell_doc, &HashMap::new()).unwrap();
    assert!(shell_view.get("launch").is_none(), "shell schedules must not project as editable mission launch criteria");

    let mut mixed_doc = child_draft_doc();
    mixed_doc["schedules"] = json!([
        {
            "id": "cal:cal_mixed_1",
            "name": "Mission tick",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m_1",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }
        },
        {
            "id": "sch_prompt_2",
            "name": "Prompt follow-up",
            "kind": "prompt",
            "prompt": "Check status",
            "enabled": true,
            "automationID": "aut_p_2",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }
        }
    ]);
    let mixed_view = project_calendar_view(&mixed_doc, &HashMap::new()).unwrap();
    assert!(
        mixed_view.get("launch").is_none(),
        "mixed mission + prompt schedules must stay retained rather than dropping the prompt schedule"
    );
}

#[test]
fn calendar_view_projects_event_conditions_live_next_due_and_run_history() {
    use super::super::super::v2_compat_calendars::AutomationLive;

    let runs: Vec<Value> = (0..25u64)
        .map(|i| {
            json!({
                "id": format!("run_{i}"),
                "trigger": "schedule",
                "status": if i == 23 { "failed" } else { "completed" },
                "startedAt": 1_700_000_000_000u64 + i * 1_000,
                "endedAt": 1_700_000_000_500u64 + i * 1_000,
            })
        })
        .collect();
    let doc = json!({
        "version": 3,
        "id": "msn_dep",
        "projectID": "proj_1",
        "projectCanonical": "D:\\CodeNomad",
        "parentID": Value::Null,
        "rootID": "msn_dep",
        "title": "Admin sécurité · Dependabot",
        "objective": "Watch security PRs and alerts",
        "template": "custom",
        "status": "idle",
        "sessionID": "ses_coord",
        "revision": 9,
        "createdAt": 1_700_000_000_000u64,
        "updatedAt": 1_796_864_202_889u64,
        "nodes": [],
        "runs": runs,
        "schedules": [{
            "id": "cal:msn_cal_dep",
            "name": "Admin sécurité · Dependabot",
            "kind": "mission",
            "enabled": true,
            "trigger": { "type": "every", "every": "15 minutes" },
            "automationID": "aut_dep",
            "conditions": [
                {
                    "kind": "repository-activity",
                    "provider": "github",
                    "host": "github.com",
                    "repository": "NeuralNomadsAI/CodeNomad",
                    "event": "pull-request-opened",
                    "author": "dependabot[bot]",
                },
                {
                    "kind": "github-security-alert",
                    "repository": "neuralnomadsai/codenomad",
                },
                {
                    "kind": "repository-activity",
                    "provider": "github",
                    "host": "github.com",
                    "repository": "NeuralNomadsAI/CodeNomad",
                    "event": "pull-request-opened",
                    "author": "github-actions[bot]",
                },
            ],
            "lastTickAt": 1_796_864_201_310u64,
            "lastOutcome": "waiting",
        }],
    });
    let mut live = HashMap::new();
    live.insert(
        "aut_dep".to_owned(),
        AutomationLive {
            tz: Some("Europe/Paris".to_owned()),
            next_due_at: Some(1_796_865_101_295),
            last_run_at: Some(1_796_864_201_310),
            last_outcome: Some("fired".to_owned()),
            run_count: 4,
        },
    );

    let view = project_calendar_view(&doc, &live).unwrap();
    assert_eq!(view["id"], "msn_cal_dep");
    assert_eq!(view["paused"], false);
    assert_eq!(view["rules"][0]["nextDueAt"], 1_796_865_101_295u64);
    assert_eq!(view["rules"][0]["runCount"], 4);
    assert_eq!(
        view["launch"]["when"],
        json!([
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "NeuralNomadsAI/CodeNomad",
                "event": "pull-request-created",
                "author": "dependabot[bot]",
            },
            {
                "kind": "github-security-alert",
                "repository": "neuralnomadsai/codenomad",
            },
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "NeuralNomadsAI/CodeNomad",
                "event": "pull-request-created",
                "author": "github-actions[bot]",
            },
        ])
    );
    assert_eq!(view["last"]["outcome"], "waiting");
    assert_eq!(view["last"]["missionID"], "msn_dep");
    assert_eq!(view["last"]["coordinatorSessionID"], "ses_coord");
    assert_eq!(view["last"]["launches"], 25);
    assert_eq!(view["last"]["at"], 1_796_864_201_310u64);
    let history = view["last"]["history"].as_array().unwrap();
    assert_eq!(history.len(), 20);
    assert_eq!(history[0]["at"], 1_700_000_005_500u64);
    assert_eq!(history[19]["at"], 1_700_000_024_500u64);

    let summary = project_summary(&doc);
    assert_eq!(summary["status"], "completed");
    assert_eq!(summary["runState"], "running");

    let mut never_ran = doc.clone();
    never_ran["runs"] = json!([]);
    let prepared = project_summary(&never_ran);
    assert_eq!(prepared["status"], "active");
    assert_eq!(prepared["runState"], "prepared");

    let mut paused = doc.clone();
    paused["status"] = json!("paused");
    let paused_view = project_calendar_view(&paused, &live).unwrap();
    assert_eq!(paused_view["paused"], true);
    assert!(paused_view["rules"][0].get("nextDueAt").is_none());
    let paused_between = project_summary(&paused);
    assert_eq!(paused_between["status"], "completed");
    assert_eq!(paused_between["runState"], "running");

    let mut paused_never_ran = never_ran.clone();
    paused_never_ran["status"] = json!("paused");
    let paused_prepared = project_summary(&paused_never_ran);
    assert_eq!(paused_prepared["status"], "active");
    assert_eq!(paused_prepared["runState"], "prepared");

    let mut paused_mid_run = doc.clone();
    paused_mid_run["status"] = json!("paused");
    paused_mid_run["runs"].as_array_mut().unwrap().push(json!({
        "id": "run_active",
        "trigger": "schedule",
        "status": "running",
        "startedAt": 1_796_864_200_000u64,
    }));
    let paused_active = project_summary(&paused_mid_run);
    assert_eq!(paused_active["status"], "active");
    assert_eq!(paused_active["runState"], "paused");

    let mut stopped = doc.clone();
    stopped["status"] = json!("stopped");
    assert!(project_calendar_view(&stopped, &live).is_none());
    let stopped_summary = project_summary(&stopped);
    assert_eq!(stopped_summary["status"], "stopped");
    assert_eq!(stopped_summary["runState"], "stopped");

    let active_create = json!({
        "configuration": {
            "title": "Morning Sync",
            "objective": "Run daily",
            "launch": { "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }] }
        },
        "paused": false
    });
    assert_eq!(build_calendar_create_input(&active_create, None).unwrap()["start"], false);

    let mut failed_tick = doc.clone();
    failed_tick["schedules"][0]["lastOutcome"] = json!("failed");
    failed_tick["runs"].as_array_mut().unwrap().push(json!({
        "id": "run_skip",
        "trigger": "schedule",
        "status": "skipped",
        "startedAt": 1_796_864_200_000u64,
    }));
    let failed_tick_view = project_calendar_view(&failed_tick, &live).unwrap();
    assert_eq!(failed_tick_view["last"]["outcome"], "unread");
    assert_eq!(failed_tick_view["last"]["launches"], 25);
    assert_eq!(project_summary(&failed_tick)["status"], "completed");

    let mut unmapped = doc;
    unmapped["schedules"][0]["conditions"] = json!([{
        "kind": "repository-activity",
        "provider": "github",
        "host": "github.com",
        "repository": "NeuralNomadsAI/CodeNomad",
        "activity": "all",
    }]);
    let unmapped_view = project_calendar_view(&unmapped, &live).unwrap();
    assert!(unmapped_view.get("launch").is_none());
    assert_eq!(unmapped_view["rules"][0]["nextDueAt"], 1_796_865_101_295u64);

    let mixed_save = json!({
        "configuration": {
            "title": "Cron With Event",
            "objective": "Run only when security alert arrives",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" },
                    { "kind": "github-security-alert", "repository": "org/repo" }
                ]
            }
        }
    });
    let mixed_in = build_calendar_create_input(&mixed_save, Some("cal_mixed")).unwrap();
    let mixed_schedules = mixed_in["schedules"].as_array().unwrap();
    assert_eq!(mixed_schedules.len(), 1);
    assert_eq!(mixed_schedules[0]["trigger"], json!({ "type": "cron", "cron": "0 9 * * *", "tz": "UTC" }));
    assert_eq!(
        mixed_schedules[0]["conditions"],
        json!([{ "kind": "github-security-alert", "repository": "org/repo" }])
    );

    let fallback_cron_save = json!({
        "configuration": {
            "title": "Event Before Cron",
            "objective": "Fallback cron stays unsupported",
            "launch": {
                "when": [
                    { "kind": "github-security-alert", "repository": "org/repo" },
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }
                ]
            }
        }
    });
    let fallback_err = build_calendar_create_input(&fallback_cron_save, Some("cal_fallback")).unwrap_err();
    assert_eq!(fallback_err.0, Status::UNPROCESSABLE_ENTITY);
    assert_eq!(fallback_err.1.0["code"], "calendar-unsupported");
}
