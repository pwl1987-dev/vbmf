//! P1-5b/c: FFmpeg 生产 lane 的输出证据 → SignalVerified。
//!
//! FFmpeg lane 没有 GStreamer acceptance 探针（首帧 + PTS 单调）；生产命令面
//! 也从未调用 `report_signal_verified`。后果:
//! - Supervisor 预算无法在会话内归零（恢复 5 次后误入 ManualRequired）；
//! - health reducer 没有 SignalVerified 证据，`/health` 无法诚实进入 Capturing。
//!
//! 本模块把「证据来源」与「探针生命周期」分离：
//! - [`SegmentEvidence`]：HLS 目录新增 ≥2 个 ≥64KiB 的 `seg*.ts`（编码器只在
//!   收到帧且时间戳被 muxer 接受时才写分片）；
//! - [`FrameProgressEvidence`]：FFmpeg `-progress pipe:1` 的 `frame=` 计数在
//!   本代进程内增长 ≥ 阈值（无本地输出产物时使用，如 RTMP 输出）。
//!
//! 满足证据后:
//! 1. `RecoveryMonitorHandle::report_signal_verified()`（owner-gated；曾有失败
//!    尝试时 Supervisor 发 `HealthChanged{recovered}`）；
//! 2. 向事件面 emit `SignalVerified`，供 health reducer 折叠 Capturing。
//!
//! 每次 monitor recovery 成功后（`recovery_count` 变化）重置 evidence source
//! 与 emitted——新一进程必须重新产出证据才算数，旧证据不能洗白新一代。

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::adapters::ffmpeg::FrameProgressRegistry;
use crate::events::{RuntimeEvent, RuntimeEventSink};
use crate::lease::InMemoryLeaseManager;
use crate::pipeline::PipelineHandle;
use crate::recovery_monitor::RecoveryMonitorHandle;
use crate::session::{SessionId, SessionStopHook};
use crate::source::LeaseKey;
use crate::stop_signal::StopSignal;
use uuid::Uuid;

/// 单个分片至少要有这么多字节才算“已落盘”（防半写文件当证据）。
const MIN_SEGMENT_BYTES: u64 = 64 * 1024;
/// 2 × target-duration(2s) ≈ 4s 真实输出，避免单帧/单分片误判。
const REQUIRED_NEW_SEGMENTS: usize = 2;
/// `frame=` 阈值：25fps 下 50 帧 ≈ 2s 真实编码输出（RTMP/无产物输出用）。
pub(crate) const FRAME_EVIDENCE_MIN: u64 = 50;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// One evidence source, scoped to the current child generation.
pub(crate) trait EvidenceSource: Send {
    /// New process generation: forget accumulated evidence.
    fn reset(&mut self);
    /// True once this generation produced enough evidence.
    fn ready(&mut self) -> bool;
}

pub(crate) struct SegmentEvidence {
    dir: String,
    baseline: HashSet<String>,
}

impl SegmentEvidence {
    pub(crate) fn new(dir: String) -> Self {
        let baseline = segment_snapshot(&dir);
        Self { dir, baseline }
    }
}

impl EvidenceSource for SegmentEvidence {
    fn reset(&mut self) {
        self.baseline = segment_snapshot(&self.dir);
    }

    fn ready(&mut self) -> bool {
        completed_new_segments(&self.dir, &self.baseline) >= REQUIRED_NEW_SEGMENTS
    }
}

pub(crate) struct FrameProgressEvidence {
    registry: Arc<FrameProgressRegistry>,
    handle: PipelineHandle,
    baseline: u64,
    threshold: u64,
}

impl FrameProgressEvidence {
    pub(crate) fn new(
        registry: Arc<FrameProgressRegistry>,
        handle: PipelineHandle,
        threshold: u64,
    ) -> Self {
        let baseline = registry.frames(&handle);
        Self {
            registry,
            handle,
            baseline,
            threshold,
        }
    }
}

impl EvidenceSource for FrameProgressEvidence {
    fn reset(&mut self) {
        self.baseline = self.registry.frames(&self.handle);
    }

    fn ready(&mut self) -> bool {
        self.registry
            .frames(&self.handle)
            .saturating_sub(self.baseline)
            >= self.threshold
    }
}

pub(crate) struct EvidenceHandle {
    stop: Arc<StopSignal>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl EvidenceHandle {
    fn stop_and_join(&self) {
        self.stop.request();
        let join = self.join.lock().unwrap().take();
        if let Some(join) = join {
            if join.thread().id() != std::thread::current().id() {
                let _ = join.join();
            }
        }
    }
}

impl SessionStopHook for EvidenceHandle {
    fn on_session_stopping(&self, _id: &SessionId) -> Result<(), String> {
        self.stop_and_join();
        Ok(())
    }
}

/// Spawn the evidence probe for one session generation.
///
/// `identity` is the input identity carried by the emitted `SignalVerified`
/// (device UUID for device inputs, network source UUID for RTMP listeners).
/// `label` is a static evidence-kind tag for logs (`hls-segment` /
/// `ffmpeg-frames`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn(
    label: &'static str,
    identity: Uuid,
    lease_key: LeaseKey,
    owner: String,
    leases: Arc<InMemoryLeaseManager>,
    monitor: Arc<RecoveryMonitorHandle>,
    events: Arc<dyn RuntimeEventSink>,
    mut source: Box<dyn EvidenceSource>,
) -> Arc<EvidenceHandle> {
    let stop = Arc::new(StopSignal::new());
    let stop_thread = stop.clone();
    let join = std::thread::Builder::new()
        .name("output-evidence".into())
        .spawn(move || {
            let mut seen_recoveries = monitor.recovery_count();
            let mut emitted = false;
            loop {
                if stop_thread.wait_or_stopped(POLL_INTERVAL) {
                    break;
                }
                // Stale generation: the lease moved to another owner; never
                // emit evidence for (or reset the budget of) the new owner.
                if !leases.is_key_valid_for(&lease_key, &owner) {
                    break;
                }
                let recoveries = monitor.recovery_count();
                if recoveries != seen_recoveries {
                    // New process generation: old evidence must not carry over.
                    seen_recoveries = recoveries;
                    source.reset();
                    emitted = false;
                    continue;
                }
                if emitted {
                    continue;
                }
                if source.ready() {
                    monitor.report_signal_verified();
                    events.emit(RuntimeEvent::SignalVerified {
                        device_id: identity,
                        port_id: None,
                    });
                    emitted = true;
                    tracing::info!(
                        evidence = label,
                        identity = %identity,
                        "output evidence verified (SignalVerified)"
                    );
                }
            }
        })
        .expect("spawn output-evidence probe");
    Arc::new(EvidenceHandle {
        stop,
        join: Mutex::new(Some(join)),
    })
}

fn is_segment_name(name: &str) -> bool {
    name.strip_prefix("seg")
        .and_then(|s| s.strip_suffix(".ts"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn segment_snapshot(dir: &str) -> HashSet<String> {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            is_segment_name(name).then(|| name.to_string())
        })
        .collect()
}

fn completed_new_segments(dir: &str, baseline: &HashSet<String>) -> usize {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return false;
            };
            if baseline.contains(name) || !is_segment_name(name) {
                return false;
            }
            entry.metadata().is_ok_and(|m| m.len() >= MIN_SEGMENT_BYTES)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vbmf-output-evidence-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn only_new_and_completed_segments_count_as_evidence() {
        let dir = temp_dir("count");
        let dir_str = dir.to_str().expect("utf8");
        std::fs::write(dir.join("seg00000.ts"), vec![0u8; 100 * 1024]).unwrap();
        std::fs::write(dir.join("index.m3u8"), b"#EXTM3U").unwrap();
        let mut evidence = SegmentEvidence::new(dir_str.to_string());
        assert_eq!(evidence.baseline.len(), 1, "只快照分片，不含 playlist");
        assert!(!evidence.ready());

        // 半写分片（<64KiB）不算证据。
        std::fs::write(dir.join("seg00001.ts"), vec![0u8; 1024]).unwrap();
        assert!(!evidence.ready(), "半写不算");

        // 写完 + 第二个新分片才达到证据阈值（含 baseline 重置语义）。
        std::fs::write(dir.join("seg00001.ts"), vec![0u8; 100 * 1024]).unwrap();
        assert!(!evidence.ready());
        std::fs::write(dir.join("seg00002.ts"), vec![0u8; 100 * 1024]).unwrap();
        assert!(evidence.ready());

        evidence.reset();
        assert!(!evidence.ready(), "reset 后旧分片不再是证据");
        std::fs::write(dir.join("seg00003.ts"), vec![0u8; 100 * 1024]).unwrap();
        std::fs::write(dir.join("seg00004.ts"), vec![0u8; 100 * 1024]).unwrap();
        assert!(evidence.ready());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_is_not_evidence() {
        let baseline = segment_snapshot("/nonexistent/vbmf-output-evidence");
        assert!(baseline.is_empty());
        assert_eq!(
            completed_new_segments("/nonexistent/vbmf-output-evidence", &baseline),
            0
        );
    }

    #[test]
    fn frame_progress_requires_threshold_since_generation_reset() {
        let registry = Arc::new(FrameProgressRegistry::new());
        let handle = PipelineHandle(42);
        let mut evidence = FrameProgressEvidence::new(registry.clone(), handle, FRAME_EVIDENCE_MIN);
        assert!(!evidence.ready());
        registry.set_for_test(handle, 10);
        assert!(!evidence.ready(), "baseline 之后的增量才计数");
        evidence.reset(); // baseline = 10
        registry.set_for_test(handle, 59);
        assert!(!evidence.ready());
        registry.set_for_test(handle, 60);
        assert!(evidence.ready(), "新代 +50 帧");
    }
}
