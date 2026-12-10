//! P1-5b / P0-4 evidence: FFmpeg 生产 HLS 输出证据 → SignalVerified。
//!
//! FFmpeg lane 没有 GStreamer acceptance 探针（首帧 + PTS 单调）；生产命令面
//! 也从未调用 `report_signal_verified`。后果:
//! - Supervisor 预算无法在会话内归零（恢复 5 次后误入 ManualRequired）；
//! - health reducer 没有 SignalVerified 证据，`/health` 无法诚实进入 Capturing。
//!
//! 本探针用**真实落盘产物**作证据：HLS 目录中新增 ≥[`REQUIRED_NEW_SEGMENTS`]
//! 个 ≥[`MIN_SEGMENT_BYTES`] 的分片（编码器只在收到帧且时间戳可被 muxer 接受
//! 时才写分片）。满足后:
//! 1. `RecoveryMonitorHandle::report_signal_verified()`（owner-gated；若
//!    曾有失败尝试则 Supervisor 发 `HealthChanged{recovered}`）；
//! 2. 向事件面 emit `SignalVerified`，供 health reducer 折叠 Capturing。
//!
//! 每次 monitor recovery 成功后（`recovery_count` 变化）重置 baseline 与
//! `emitted`——新一进程必须重新产出新分片才算证据，旧证据不能洗白新一代。
//!
//! 缺口（已知）: RTMP 输出无本地产物，本探针不适用；network/RTMP-only 会话的
//! Capturing 证据仍待 stderr 帧进度等来源（报告已登记）。

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::events::{RuntimeEvent, RuntimeEventSink};
use crate::lease::InMemoryLeaseManager;
use crate::recovery_monitor::RecoveryMonitorHandle;
use crate::session::{SessionId, SessionStopHook};
use crate::source::LeaseKey;
use crate::stop_signal::StopSignal;
use uuid::Uuid;

/// 单个分片至少要有这么多字节才算“已落盘”（防半写文件当证据）。
const MIN_SEGMENT_BYTES: u64 = 64 * 1024;
/// 2 × target-duration(2s) ≈ 4s 真实输出，避免单帧/单分片误判。
const REQUIRED_NEW_SEGMENTS: usize = 2;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

pub(crate) struct HlsEvidenceHandle {
    stop: Arc<StopSignal>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl HlsEvidenceHandle {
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

impl SessionStopHook for HlsEvidenceHandle {
    fn on_session_stopping(&self, _id: &SessionId) -> Result<(), String> {
        self.stop_and_join();
        Ok(())
    }
}

/// Spawn the HLS evidence probe for one session generation.
///
/// `identity` is the input identity carried by the emitted `SignalVerified`
/// (device UUID for device inputs, network source UUID for RTMP listeners).
pub(crate) fn spawn(
    dir: String,
    identity: Uuid,
    lease_key: LeaseKey,
    owner: String,
    leases: Arc<InMemoryLeaseManager>,
    monitor: Arc<RecoveryMonitorHandle>,
    events: Arc<dyn RuntimeEventSink>,
) -> Arc<HlsEvidenceHandle> {
    let stop = Arc::new(StopSignal::new());
    let stop_thread = stop.clone();
    let join = std::thread::Builder::new()
        .name("hls-evidence".into())
        .spawn(move || {
            let mut baseline = segment_snapshot(&dir);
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
                    baseline = segment_snapshot(&dir);
                    emitted = false;
                    continue;
                }
                if emitted {
                    continue;
                }
                if completed_new_segments(&dir, &baseline) >= REQUIRED_NEW_SEGMENTS {
                    monitor.report_signal_verified();
                    events.emit(RuntimeEvent::SignalVerified {
                        device_id: identity,
                        port_id: None,
                    });
                    emitted = true;
                    tracing::info!(
                        dir = %dir,
                        identity = %identity,
                        "HLS output evidence verified (new segments landed)"
                    );
                }
            }
        })
        .expect("spawn hls-evidence probe");
    Arc::new(HlsEvidenceHandle {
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
            "vbmf-hls-evidence-{tag}-{}-{}",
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
        let baseline = segment_snapshot(dir_str);
        assert_eq!(baseline.len(), 1, "只快照分片，不含 playlist");
        assert_eq!(completed_new_segments(dir_str, &baseline), 0);

        // 半写分片（<64KiB）不算证据。
        std::fs::write(dir.join("seg00001.ts"), vec![0u8; 1024]).unwrap();
        assert_eq!(completed_new_segments(dir_str, &baseline), 0, "半写不算");

        // 写完 + 第二个新分片才达到证据阈值。
        std::fs::write(dir.join("seg00001.ts"), vec![0u8; 100 * 1024]).unwrap();
        assert_eq!(completed_new_segments(dir_str, &baseline), 1);
        std::fs::write(dir.join("seg00002.ts"), vec![0u8; 100 * 1024]).unwrap();
        assert_eq!(
            completed_new_segments(dir_str, &baseline),
            REQUIRED_NEW_SEGMENTS
        );
        // 非分片文件永不计数。
        std::fs::write(dir.join("notes.txt"), vec![0u8; 100 * 1024]).unwrap();
        assert_eq!(
            completed_new_segments(dir_str, &baseline),
            REQUIRED_NEW_SEGMENTS
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_is_not_evidence() {
        let baseline = segment_snapshot("/nonexistent/vbmf-hls-evidence");
        assert!(baseline.is_empty());
        assert_eq!(
            completed_new_segments("/nonexistent/vbmf-hls-evidence", &baseline),
            0
        );
    }
}
