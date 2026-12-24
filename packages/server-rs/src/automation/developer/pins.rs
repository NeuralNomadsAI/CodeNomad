use std::{
    collections::{HashMap, VecDeque},
    sync::{Mutex, MutexGuard},
};

use serde_json::Value;
use uuid::Uuid;

use super::Pin;

pub(super) const SESSIONS: usize = 128;
const PINS: usize = 8;

#[derive(Default)]
pub struct Pins {
    state: Mutex<State>,
    pub(super) windows: super::windows::Windows,
}

#[derive(Default)]
struct State {
    serial: u64,
    evicted: bool,
    sessions: VecDeque<Entry>,
    runs: HashMap<String, (u64, Run)>,
}

struct Entry {
    session: String,
    ticket: u64,
    order: Option<(String, u64)>,
    restart_id: Option<String>,
    current: Option<String>,
    issued: VecDeque<(String, Pin)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    Open,
    Restarting,
    Uncertain,
    Closed,
}

impl State {
    fn next(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    fn run(&self, run: &str) -> (u64, Run) {
        self.runs.get(run).copied().unwrap_or((0, Run::Open))
    }
}

fn order(raw: &str) -> Option<(String, u64)> {
    let (source, sequence) = raw.split_once('/')?;
    if source.len() != 36
        || !source.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
        || !(1..=12).contains(&sequence.len())
        || !sequence.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((source.into(), sequence.parse().ok()?))
}

impl Pins {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn window_seen(&self) -> bool {
        self.windows.seen()
    }

    #[cfg(test)]
    pub(crate) fn attach_window_for_test(&self) {
        self.windows.join(None, None);
    }

    pub fn close_channel(&self) {
        self.windows.close();
    }

    /// Selection starts at arrival, before session/native reads can finish out of order.
    pub(in crate::automation) fn begin(&self, session: &str, raw_order: Option<&str>) -> Option<u64> {
        self.begin_selection(session, raw_order, None)
    }

    pub(super) fn begin_reconnect(&self, session: &str, raw_order: Option<&str>, restart_id: &str) -> Option<u64> {
        self.begin_selection(session, raw_order, Some(restart_id))
    }

    fn begin_selection(&self, session: &str, raw_order: Option<&str>, restart_id: Option<&str>) -> Option<u64> {
        let mut state = self.lock();
        let mut next_order = raw_order.and_then(order);
        let previous = state.sessions.iter().position(|entry| entry.session == session);
        if restart_id.is_some()
            && previous.map_or(state.evicted, |index| state.sessions[index].restart_id.as_deref() != restart_id)
        {
            return None;
        }
        let issued = if let Some(index) = previous {
            if let (Some((source, sequence)), Some((old_source, old_sequence))) =
                (&next_order, &state.sessions[index].order)
                && source == old_source
                && sequence < old_sequence
            {
                return None;
            }
            let previous = state.sessions.remove(index).unwrap();
            next_order = next_order.or(previous.order);
            previous.issued
        } else {
            VecDeque::new()
        };
        let ticket = state.next();
        state.sessions.push_back(Entry {
            session: session.into(),
            ticket,
            order: next_order,
            restart_id: restart_id.map(str::to_owned),
            current: None,
            issued,
        });
        if state.sessions.len() > SESSIONS {
            state.sessions.pop_front();
            state.evicted = true;
        }
        Some(ticket)
    }

    pub(super) fn is_selected(&self, session: &str, ticket: u64) -> bool {
        self.lock().sessions.iter().any(|entry| entry.session == session && entry.ticket == ticket)
    }

    pub(super) fn is_current(&self, session: &str, token: &str) -> bool {
        self.lock().sessions.iter().any(|entry| entry.session == session && entry.current.as_deref() == Some(token))
    }

    pub(super) fn get(&self, session: &str, pin: &Value) -> Option<Pin> {
        let token = pin.as_str()?;
        let state = self.lock();
        let entry = state.sessions.iter().find(|entry| entry.session == session)?;
        entry.issued.iter().find(|(id, _)| id == token).map(|(_, pin)| pin.clone())
    }

    pub(super) fn access(&self, run: &str, recover: bool) -> Option<u64> {
        let (version, status) = self.lock().run(run);
        (status == Run::Open || recover && status == Run::Uncertain).then_some(version)
    }

    pub(super) fn publish(&self, session: &str, ticket: u64, version: u64, pin: Pin) -> Option<String> {
        let mut state = self.lock();
        let (observed, status) = state.run(&pin.target.run_id);
        if version != observed || !matches!(status, Run::Open | Run::Uncertain) {
            return None;
        }
        let run = (status == Run::Uncertain).then(|| pin.target.run_id.clone());
        let entry = state.sessions.iter_mut().find(|entry| entry.session == session && entry.ticket == ticket)?;
        let id = Uuid::new_v4().to_string();
        entry.current = Some(id.clone());
        entry.issued.push_back((id.clone(), pin));
        if entry.issued.len() > PINS {
            entry.issued.pop_front();
        }
        if let Some(run) = run {
            state.runs.insert(run, (version, Run::Open));
        }
        Some(id)
    }

    pub(super) fn restart<'a>(
        &'a self,
        session: &str,
        token: &str,
        run: &'a str,
        version: u64,
        restart_id: &str,
    ) -> Option<Restart<'a>> {
        let mut state = self.lock();
        if state.run(run) != (version, Run::Open) {
            return None;
        }
        let entry = state
            .sessions
            .iter_mut()
            .find(|entry| entry.session == session && entry.current.as_deref() == Some(token))?;
        entry.current = None;
        // A remote window's restart leaves this server running: it also answers the reconnection.
        entry.restart_id = Some(restart_id.into());
        entry.issued.retain(|(_, pin)| pin.target.run_id != run);
        let version = state.next();
        state.runs.insert(run.into(), (version, Run::Restarting));
        Some(Restart { pins: self, run, version })
    }
}

/// Dropping an in-flight dispatch is also an unconfirmed outcome.
pub(super) struct Restart<'a> {
    pins: &'a Pins,
    run: &'a str,
    version: u64,
}

impl Restart<'_> {
    pub(super) fn finish(&self, acknowledged: bool) {
        self.resolve(if acknowledged { Run::Closed } else { Run::Open });
    }

    fn resolve(&self, outcome: Run) {
        let mut state = self.pins.lock();
        if state.run(self.run) != (self.version, Run::Restarting) {
            return;
        }
        if outcome != Run::Open {
            for entry in &mut state.sessions {
                entry.issued.retain(|(_, pin)| pin.target.run_id != self.run);
                if !entry.issued.iter().any(|(token, _)| Some(token) == entry.current.as_ref()) {
                    entry.current = None;
                }
            }
        }
        state.runs.insert(self.run.into(), (self.version, outcome));
    }
}

impl Drop for Restart<'_> {
    fn drop(&mut self) {
        self.resolve(Run::Uncertain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::developer::Target;
    use serde_json::json;

    const RUN: &str = "run";
    const ID: &str = "restart";
    const SOURCE: &str = "11111111-1111-1111-1111-111111111111";

    fn pin(run: &str) -> Pin {
        Pin {
            target: Target::parse(&json!(format!("tauri:test/{run}/window/instance"))).unwrap(),
            document: Some("epoch".into()),
        }
    }

    fn publish(pins: &Pins, session: &str, run: &str) -> Value {
        let ticket = pins.begin(session, None).unwrap();
        let access = pins.access(run, false).unwrap();
        json!(pins.publish(session, ticket, access, pin(run)).unwrap())
    }

    #[test]
    fn order_fences_late_publication_and_receipts_remain_scoped_and_bounded() {
        let pins = Pins::default();
        let old = publish(&pins, "mine", RUN);
        assert!(pins.get("other", &old).is_none());
        let first = pins.begin("mine", Some(&format!("{SOURCE}/000000000010"))).unwrap();
        let second = pins.begin("mine", Some(&format!("{SOURCE}/11"))).unwrap();
        assert!(pins.begin("mine", Some(&format!("{SOURCE}/10"))).is_none());
        assert!(pins.publish("mine", first, 0, pin(RUN)).is_none());
        assert!(pins.publish("mine", second, 0, pin(RUN)).is_some());
        assert_eq!(pins.get("mine", &old).unwrap().document.as_deref(), Some("epoch"));
        let missing_order = pins.begin("mine", Some("malformed")).unwrap();
        assert!(pins.begin("mine", Some(&format!("{SOURCE}/10"))).is_none());
        assert!(pins.publish("mine", missing_order, 0, pin(RUN)).is_some());
        for _ in 0..PINS {
            publish(&pins, "mine", RUN);
        }
        assert!(pins.get("mine", &old).is_none());
        let ticket = pins.begin("mine", None).unwrap();
        for i in 0..SESSIONS {
            pins.begin(&format!("other-{i}"), None).unwrap();
        }
        assert!(pins.publish("mine", ticket, 0, pin(RUN)).is_none());
    }

    #[test]
    fn the_restarted_runs_inspection_immediately_authorizes_the_same_session() {
        let session = "ses_relaunch";
        let old = Pins::default();
        let old_receipt = publish(&old, session, RUN);
        old.restart(session, old_receipt.as_str().unwrap(), RUN, 0, ID).unwrap().finish(true);

        let successor = Pins::default();
        let ticket = successor.begin_reconnect(session, None, "relaunch-id").unwrap();
        let access = successor.access("successor", false).unwrap();
        let receipt = successor.publish(session, ticket, access, pin("successor")).unwrap();
        let issued = successor.get(session, &json!(receipt)).unwrap();
        assert_eq!(issued.target.run_id, "successor");
        assert_eq!(issued.document.as_deref(), Some("epoch"));
        assert!(successor.get("other", &json!(receipt)).is_none());
        assert!(successor.get(session, &old_receipt).is_none());
    }

    #[test]
    fn restart_forgets_issuing_session_pins_on_refusal_and_retires_run_when_unconfirmed() {
        let pins = Pins::default();
        let mine = publish(&pins, "mine", RUN);
        let other = publish(&pins, "other", RUN);
        let other_run = publish(&pins, "mine", "different-run");
        let newer = publish(&pins, "mine", RUN);
        assert!(pins.restart("mine", mine.as_str().unwrap(), RUN, 0, ID).is_none());
        let restart = pins.restart("mine", newer.as_str().unwrap(), RUN, 0, ID).unwrap();
        assert!(pins.access(RUN, true).is_none(), "an in-flight restart cannot be recovered or replayed");
        assert!(pins.restart("other", other.as_str().unwrap(), RUN, 0, ID).is_none());
        restart.finish(false);
        assert!(pins.get("mine", &mine).is_none());
        assert!(pins.get("other", &other).is_some());

        drop(pins.restart("other", other.as_str().unwrap(), RUN, pins.access(RUN, false).unwrap(), ID).unwrap());
        assert!(pins.get("other", &other).is_none());
        assert!(pins.get("mine", &other_run).is_some());
        assert!(pins.access(RUN, false).is_none());
        let ticket = pins.begin("mine", None).unwrap();
        let access = pins.access(RUN, true).unwrap();
        let recovered = pins.publish("mine", ticket, access, pin(RUN)).unwrap();
        assert!(pins.access(RUN, false).is_some());

        pins.restart("mine", &recovered, RUN, access, ID).unwrap().finish(true);
        assert!(pins.access(RUN, true).is_none(), "a confirmed restart cannot recover the old run");
    }

    #[test]
    fn ordinary_selection_supersedes_reconnect_regardless_of_order_source() {
        let pins = Pins::default();
        let reconnect = pins.begin_reconnect("mine", None, "handoff").unwrap();
        assert!(pins.begin_reconnect("mine", None, "other-handoff").is_none());
        assert!(pins.is_selected("mine", reconnect));
        pins.begin("mine", None).unwrap();
        assert!(!pins.is_selected("mine", reconnect));
        assert!(pins.publish("mine", reconnect, 0, pin(RUN)).is_none());
        assert!(pins.begin_reconnect("mine", None, "handoff").is_none());
    }
}
