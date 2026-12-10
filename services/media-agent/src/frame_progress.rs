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

    /// Deterministic snapshot for the health surface (FFmpeg lane has no
    /// HEALTH_ARCS entries; without this /health shows active_pipelines=0).
    pub fn snapshot(&self) -> Vec<(PipelineHandle, u64)> {
        let mut out: Vec<(PipelineHandle, u64)> = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .map(|(handle, counter)| (*handle, counter.load(Ordering::SeqCst)))
            .collect();
        out.sort_by_key(|(handle, _)| handle.0);
        out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_progress_snapshot_is_sorted_and_tracks_removal() {
        let registry = FrameProgressRegistry::new();
        registry.set_for_test(PipelineHandle(2), 20);
        registry.set_for_test(PipelineHandle(1), 10);
        assert_eq!(
            registry.snapshot(),
            vec![(PipelineHandle(1), 10), (PipelineHandle(2), 20)]
        );
        registry.remove(&PipelineHandle(1));
        assert_eq!(registry.snapshot(), vec![(PipelineHandle(2), 20)]);
        assert_eq!(registry.frames(&PipelineHandle(1)), 0);
    }
}
