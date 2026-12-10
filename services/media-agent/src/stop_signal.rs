//! Interruptible stop signal shared by supervision threads.
//!
//! Watchdog/recovery threads must exit promptly when the owning Session enters
//! `Stopping`: a plain `sleep` can hold the stop hook (and therefore the whole
//! teardown chain) for the full backoff window. This condvar-backed signal is
//! the single wait primitive for both supervision implementations, so "stop
//! means stop" has one implementation instead of two drifting copies.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub(crate) struct StopSignal {
    stopped: Mutex<bool>,
    wake: Condvar,
}

impl StopSignal {
    pub(crate) fn new() -> Self {
        Self {
            stopped: Mutex::new(false),
            wake: Condvar::new(),
        }
    }

    pub(crate) fn request(&self) {
        *self.stopped.lock().unwrap() = true;
        self.wake.notify_all();
    }

    /// Sleep for at most `duration`; returns `true` when a stop was requested
    /// (either before or during the wait).
    pub(crate) fn wait_or_stopped(&self, duration: Duration) -> bool {
        let guard = self.stopped.lock().unwrap();
        if *guard {
            return true;
        }
        let (guard, _) = self
            .wake
            .wait_timeout_while(guard, duration, |stopped| !*stopped)
            .unwrap();
        *guard
    }
}
