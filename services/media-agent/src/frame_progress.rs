//! P1-5c: vendor-neutral per-pipeline FFmpeg progress registry.
//!
//! The concrete FFmpeg adapter is the only writer (it parses
//! `-progress pipe:1`); protected layers (bootstrap/registry/session
//! supervision) only read the neutral type so the
//! ARCH-PORTABILITY-01 vendor-reference gate stays clean.
//!
//! The counter is the latest `frame=` value of the current child generation.
//! It is reset to 0 before every spawn, so a recovered generation starts from
//! zero; the output-evidence probe re-baselines on `recovery_count` changes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::pipeline::PipelineHandle;

#[derive(Debug, Default)]
pub struct FrameProgressRegistry {
    entries: Mutex<HashMap<PipelineHandle, Arc<AtomicU64>>>,
}

impl FrameProgressRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Per-handle counter, created at instantiate time (backend only).
    pub(crate) fn entry(&self, handle: PipelineHandle) -> Arc<AtomicU64> {
        self.entries
            .lock()
            .unwrap()
            .entry(handle)
            .or_insert_with(|| Arc::new(AtomicU64::new(0)))
            .clone()
    }

    /// Latest `frame=` value of the current child generation (0 when absent).
    pub fn frames(&self, handle: &PipelineHandle) -> u64 {
        self.entries
            .lock()
            .unwrap()
            .get(handle)
            .map(|counter| counter.load(Ordering::SeqCst))
            .unwrap_or(0)
    }

    /// Stop removed the pipeline: drop its counter.
    pub(crate) fn remove(&self, handle: &PipelineHandle) {
        self.entries.lock().unwrap().remove(handle);
    }

    #[cfg(test)]
    pub(crate) fn set_for_test(&self, handle: PipelineHandle, frames: u64) {
        self.entry(handle).store(frames, Ordering::SeqCst);
    }
}
