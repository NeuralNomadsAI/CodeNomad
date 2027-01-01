use super::{idle, run};
use crate::*;

#[test]
fn quiet_background_jobs_wake_after_timeout_unless_active_or_recent() {
    let base = Observed {
        jobs: 2,
        latest_job_started: Some(0),
        now: STUCK_JOB_WAIT - 1,
        ..idle("s1", false)
    };
    assert_eq!(next_move(None, &run(0), &base), Move::Wait);

    let timed_out = Observed {
        now: STUCK_JOB_WAIT,
        ..base.clone()
    };
    assert_eq!(next_move(None, &run(0), &timed_out), Move::Continue);
    assert_eq!(
        next_move(None, &run(5), &timed_out),
        Move::Pause(PauseReason::Stalled)
    );

    // Inverse: an active subagent/job conversation keeps waiting past the quiet window.
    let active_child = Observed {
        jobs_active: true,
        ..timed_out.clone()
    };
    assert_eq!(next_move(None, &run(0), &active_child), Move::Wait);

    // Inverse: a newer holding job started after stop.at resets the quiet window.
    let recent_job = Observed {
        latest_job_started: Some(1_000),
        now: 1_000 + STUCK_JOB_WAIT - 1,
        ..timed_out.clone()
    };
    assert_eq!(next_move(None, &run(0), &recent_job), Move::Wait);
    let recent_job_past = Observed {
        now: 1_000 + STUCK_JOB_WAIT,
        ..recent_job
    };
    assert_eq!(next_move(None, &run(0), &recent_job_past), Move::Continue);

    let first_prompt = stuck_jobs_text(0, "sh_1 (shell, 20m)");
    assert!(first_prompt.contains("sh_1 (shell, 20m)"), "{first_prompt}");
    assert!(!first_prompt.contains("No step advanced"), "{first_prompt}");
    let stalled_prompt = stuck_jobs_text(2, "sh_1 (shell, 20m)");
    assert!(
        stalled_prompt.contains("No step advanced"),
        "{stalled_prompt}"
    );
}
