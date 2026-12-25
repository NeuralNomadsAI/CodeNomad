//! Test-only tallies of form work, so that its bounds do not depend on the clock.
use std::cell::Cell;
use std::thread::LocalKey;

std::thread_local! {
    pub static BUILDS: Cell<usize> = const { Cell::new(0) };
    pub static REGEX_STEPS: Cell<usize> = const { Cell::new(0) };
    pub static DEFAULT_ITEMS: Cell<usize> = const { Cell::new(0) };
    pub static CUSTOM_ENTRIES: Cell<usize> = const { Cell::new(0) };
}

pub fn add(tally: &'static LocalKey<Cell<usize>>, count: usize) {
    tally.set(tally.get() + count);
}
