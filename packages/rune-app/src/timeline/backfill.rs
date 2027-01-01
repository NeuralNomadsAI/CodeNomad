//! State owned by `Timeline` for silent viewport-driven `Before` backfill.
use codenomad_client::Sender;
use std::cell::Cell;

pub(crate) const MAX_BACKFILL_PAGES: u8 = 4;

#[derive(Default)]
pub(crate) struct OlderBackfill {
    flight: Option<Sender<()>>,
    pages: u8,
    stopped: bool,
    pending_check: bool,
    needs_render: Cell<bool>,
    last_viewport_h: f32,
    read_armed: bool,
}

impl OlderBackfill {
    pub(crate) fn in_flight(&self) -> bool {
        self.flight.is_some()
    }

    pub(crate) fn note_rendered(&self) {
        self.needs_render.set(false);
    }

    pub(crate) fn needs_render(&self) -> bool {
        self.needs_render.get()
    }

    pub(crate) fn arm(&mut self, reset_cycle: bool) {
        if reset_cycle {
            self.flight = None;
            self.pages = 0;
            self.stopped = false;
            self.read_armed = false;
        }
        self.pending_check = true;
        self.needs_render.set(true);
    }

    pub(crate) fn rearm_on_growth(&mut self) {
        if self.flight.is_some() {
            self.pages = 0;
            self.stopped = false;
            self.pending_check = true;
            self.needs_render.set(true);
        } else {
            self.arm(true);
        }
    }

    pub(crate) fn cancel(&mut self, stop_cycle: bool) {
        self.flight = None;
        self.pending_check = false;
        self.read_armed = false;
        if stop_cycle {
            self.stopped = true;
        }
    }

    pub(crate) fn stop(&mut self) {
        self.stopped = true;
        self.pending_check = false;
        self.read_armed = false;
    }

    pub(crate) fn take_flight(&mut self) -> Option<Sender<()>> {
        self.flight.take()
    }

    pub(crate) fn set_flight(&mut self, signal: Sender<()>) {
        self.flight = Some(signal);
    }

    pub(crate) fn pages(&self) -> u8 {
        self.pages
    }

    pub(crate) fn bump_pages(&mut self) -> u8 {
        self.pages = self.pages.saturating_add(1);
        self.pages
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stopped
    }

    pub(crate) fn pending_check(&self) -> bool {
        self.pending_check
    }

    pub(crate) fn clear_pending_check(&mut self) {
        self.pending_check = false;
    }

    pub(crate) fn read_armed(&self) -> bool {
        self.read_armed
    }

    pub(crate) fn set_read_armed(&mut self, armed: bool) {
        self.read_armed = armed;
    }

    pub(crate) fn last_viewport_h(&self) -> f32 {
        self.last_viewport_h
    }

    pub(crate) fn set_last_viewport_h(&mut self, height: f32) {
        self.last_viewport_h = height;
    }
}
