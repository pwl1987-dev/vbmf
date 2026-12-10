//! Production supervision wiring (P0-3, 2026-12-10).
//!
//! The SessionManager owns the lifecycle; these factories are injected by the
//! composition root and translate a just-started `MediaSession` into the
//! backend-specific supervision object:
//!
//! * GStreamer device sessions → one `spawn_ingest_watchdog` (health +
//!   acceptance + SignalVerified evidence + Supervisor recovery);
//! * FFmpeg device sessions → one backend-neutral `recovery_monitor::spawn`;
//! * FFmpeg network (RTMP) sessions → `recovery_monitor::spawn_network`
//!   (typed lease + registry-claim revalidation).
//!
//! Every monitor receives the **exact lease owner** recorded by
//! `SessionManager::create`; before recovery it revalidates `(key, owner)`, so
//! a stale generation can never recover its old handle after another session
//! acquired the device/source.
//!
//! Fail-closed rules:
//! * no lease owner for an input ⇒ start fails (never an unsupervised Running);
//! * GStreamer multi-input production sessions are rejected here until the
//!   group watchdog/program graph is wired in production (diagnostic dual-input
//!   keeps its dedicated composition-root path).

use std::sync::Arc;

#[cfg(any(
    all(feature = "bmd-provider", feature = "gstreamer-backend"),
    feature = "ffmpeg-backend"
))]
use crate::session::{MediaSession, SessionSupervisorFactory};
use crate::session::{SessionId, SessionStopHook};
#[cfg(any(
    all(feature = "bmd-provider", feature = "gstreamer-backend"),
    feature = "ffmpeg-backend"
))]
use crate::source::{LeaseKey, SourceRef};
#[cfg(any(
    all(feature = "bmd-provider", feature = "gstreamer-backend"),
    feature = "ffmpeg-backend"
))]
use uuid::Uuid;

/// Stop hooks are session-scoped; several monitors can belong to one session
/// (e.g. two FFmpeg inputs). One failing hook must not skip the others, but the
/// first error is still reported to the SessionManager log.
pub struct CompositeStopHook {
    hooks: Vec<Arc<dyn SessionStopHook>>,
}

impl CompositeStopHook {
    pub fn new(hooks: Vec<Arc<dyn SessionStopHook>>) -> Self {
        Self { hooks }
    }
}

impl SessionStopHook for CompositeStopHook {
    fn on_session_stopping(&self, id: &SessionId) -> Result<(), String> {
        let mut first_error = None;
        for hook in &self.hooks {
            if let Err(error) = hook.on_session_stopping(id) {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[cfg(any(
    all(feature = "bmd-provider", feature = "gstreamer-backend"),
    feature = "ffmpeg-backend"
))]
fn device_lease_owner(session: &MediaSession, device_id: Uuid) -> Result<String, String> {
    session
        .leases
        .iter()
        .find(|lease| lease.device_id == device_id)
        .map(|lease| lease.owner.clone())
        .ok_or_else(|| format!("no device lease recorded for {device_id}"))
}

#[cfg(any(
    all(feature = "bmd-provider", feature = "gstreamer-backend"),
    feature = "ffmpeg-backend"
))]
fn network_lease_owner(
    session: &MediaSession,
    source_id: crate::source::NetworkSourceId,
) -> Result<String, String> {
    session
        .runtime_leases
        .iter()
        .find(|lease| lease.key == LeaseKey::Network(source_id))
        .map(|lease| lease.owner.clone())
        .ok_or_else(|| format!("no network lease recorded for {}", source_id.0))
}

// ── GStreamer device plane ───────────────────────────────────────────────────

#[cfg(all(feature = "bmd-provider", feature = "gstreamer-backend"))]
pub struct GstSupervisorFactory {
    backend: Arc<dyn crate::contracts::backend::MediaBackend>,
    supervisor: Arc<std::sync::Mutex<crate::supervisor::Supervisor>>,
    leases: Arc<crate::lease::InMemoryLeaseManager>,
    agent_state: Arc<std::sync::Mutex<crate::health::AgentState>>,
    events: Arc<dyn crate::events::RuntimeEventSink>,
    intake: Arc<std::sync::Mutex<crate::event_intake::InternalEventIntake>>,
}

#[cfg(all(feature = "bmd-provider", feature = "gstreamer-backend"))]
impl GstSupervisorFactory {
    pub fn new(
        backend: Arc<dyn crate::contracts::backend::MediaBackend>,
        supervisor: Arc<std::sync::Mutex<crate::supervisor::Supervisor>>,
        leases: Arc<crate::lease::InMemoryLeaseManager>,
        agent_state: Arc<std::sync::Mutex<crate::health::AgentState>>,
        events: Arc<dyn crate::events::RuntimeEventSink>,
        intake: Arc<std::sync::Mutex<crate::event_intake::InternalEventIntake>>,
    ) -> Self {
        Self {
            backend,
            supervisor,
            leases,
            agent_state,
            events,
            intake,
        }
    }
}

#[cfg(all(feature = "bmd-provider", feature = "gstreamer-backend"))]
impl SessionSupervisorFactory for GstSupervisorFactory {
    fn spawn(
        &self,
        session: &MediaSession,
        _resources: &crate::resource::SharedResourceRegistry,
    ) -> Result<Option<Arc<dyn SessionStopHook>>, String> {
        // The group watchdog + ProgramExecutionRuntime wiring is diagnostic-only
        // today. A production multi-input session would otherwise get two
        // independent watchdog threads sharing one global intake/agent state.
        if session.inputs.len() != 1 {
            return Err(format!(
                "gstreamer production supervision supports exactly one input (session {} has {})",
                session.session_id,
                session.inputs.len()
            ));
        }
        let input = &session.inputs[0];
        match input.source_ref {
            SourceRef::Device(device_id) => {
                let owner = device_lease_owner(session, device_id)?;
                if !self
                    .leases
                    .is_key_valid_for(&LeaseKey::Device(device_id), &owner)
                {
                    return Err(format!(
                        "device lease {device_id} is not held by the session owner {owner}"
                    ));
                }
                let handle = crate::watchdog::spawn_ingest_watchdog(
                    self.backend.clone(),
                    input.handle,
                    device_id,
                    self.supervisor.clone(),
                    self.leases.clone(),
                    self.agent_state.clone(),
                    self.events.clone(),
                    self.intake.clone(),
                    owner,
                );
                Ok(Some(handle as Arc<dyn SessionStopHook>))
            }
            SourceRef::Network(_) => Err(
                "gstreamer build cannot supervise network sources; use the ffmpeg network composition"
                    .into(),
            ),
            // SelfTest is diagnostic-only; production materialization cannot
            // produce it. Keep it unsupervised rather than inventing a monitor.
            SourceRef::SelfTest => Ok(None),
        }
    }
}

// ── FFmpeg device + network planes ───────────────────────────────────────────

#[cfg(feature = "ffmpeg-backend")]
pub struct FfmpegSupervisorFactory {
    backend: Arc<dyn crate::contracts::backend::MediaBackend>,
    supervisor: Arc<std::sync::Mutex<crate::supervisor::Supervisor>>,
    leases: Arc<crate::lease::InMemoryLeaseManager>,
    events: Arc<dyn crate::events::RuntimeEventSink>,
    /// P1-5b: FFmpeg HLS 输出目录（组合根从 PrototypeOutputConfig 传入）。
    /// HLS 输出会话优先用落盘分片作证据。
    hls_evidence_dir: Option<String>,
    /// P1-5c: per-pipeline `-progress` frame counters — RTMP/无产物输出的
    /// 会话用它作 SignalVerified 证据。
    frame_progress: Arc<crate::adapters::ffmpeg::FrameProgressRegistry>,
}

#[cfg(feature = "ffmpeg-backend")]
impl FfmpegSupervisorFactory {
    pub fn new(
        backend: Arc<dyn crate::contracts::backend::MediaBackend>,
        supervisor: Arc<std::sync::Mutex<crate::supervisor::Supervisor>>,
        leases: Arc<crate::lease::InMemoryLeaseManager>,
        events: Arc<dyn crate::events::RuntimeEventSink>,
        hls_evidence_dir: Option<String>,
        frame_progress: Arc<crate::adapters::ffmpeg::FrameProgressRegistry>,
    ) -> Self {
        Self {
            backend,
            supervisor,
            leases,
            events,
            hls_evidence_dir,
            frame_progress,
        }
    }
}

#[cfg(feature = "ffmpeg-backend")]
enum FfmpegTarget {
    Device {
        handle: crate::pipeline::PipelineHandle,
        device_id: Uuid,
        owner: String,
    },
    Network {
        handle: crate::pipeline::PipelineHandle,
        source_id: crate::source::NetworkSourceId,
        owner: String,
    },
}

#[cfg(feature = "ffmpeg-backend")]
impl SessionSupervisorFactory for FfmpegSupervisorFactory {
    fn spawn(
        &self,
        session: &MediaSession,
        resources: &crate::resource::SharedResourceRegistry,
    ) -> Result<Option<Arc<dyn SessionStopHook>>, String> {
        // Validate every input before spawning anything: a failure on input N
        // must not leave inputs 0..N-1 with orphan monitor threads.
        let mut targets = Vec::with_capacity(session.inputs.len());
        for input in &session.inputs {
            match input.source_ref {
                SourceRef::Device(device_id) => {
                    let owner = device_lease_owner(session, device_id)?;
                    if !self
                        .leases
                        .is_key_valid_for(&LeaseKey::Device(device_id), &owner)
                    {
                        return Err(format!(
                            "device lease {device_id} is not held by the session owner {owner}"
                        ));
                    }
                    targets.push(FfmpegTarget::Device {
                        handle: input.handle,
                        device_id,
                        owner,
                    });
                }
                SourceRef::Network(source_id) => {
                    let owner = network_lease_owner(session, source_id)?;
                    if !self
                        .leases
                        .is_key_valid_for(&LeaseKey::Network(source_id), &owner)
                    {
                        return Err(format!(
                            "network lease is not held by the session owner {owner}"
                        ));
                    }
                    targets.push(FfmpegTarget::Network {
                        handle: input.handle,
                        source_id,
                        owner,
                    });
                }
                SourceRef::SelfTest => {}
            }
        }
        if targets.is_empty() {
            return Ok(None);
        }
        let multi_input = targets.len() > 1;
        let mut hooks: Vec<Arc<dyn SessionStopHook>> = Vec::with_capacity(targets.len() + 1);
        // P1-5b: 首个输入的 (monitor, lease key, identity, owner) —— HLS 输出证据
        // 探针挂在它上面（生产为单输入; 多输入无法区分分片归属，显式告警）。
        let mut first_monitor: Option<(
            Arc<crate::recovery_monitor::RecoveryMonitorHandle>,
            LeaseKey,
            Uuid,
            String,
        )> = None;
        let mut first_handle: Option<crate::pipeline::PipelineHandle> = None;
        for (index, target) in targets.into_iter().enumerate() {
            let (monitor, lease_key, identity, owner, handle) = match target {
                FfmpegTarget::Device {
                    handle,
                    device_id,
                    owner,
                } => {
                    let monitor = crate::recovery_monitor::spawn(
                        self.backend.clone(),
                        handle,
                        device_id,
                        self.supervisor.clone(),
                        self.leases.clone(),
                        owner.clone(),
                    );
                    (
                        monitor,
                        LeaseKey::Device(device_id),
                        device_id,
                        owner,
                        handle,
                    )
                }
                FfmpegTarget::Network {
                    handle,
                    source_id,
                    owner,
                } => {
                    let monitor = crate::recovery_monitor::spawn_network(
                        self.backend.clone(),
                        handle,
                        source_id,
                        self.supervisor.clone(),
                        self.leases.clone(),
                        resources.clone(),
                        owner.clone(),
                    );
                    (
                        monitor,
                        LeaseKey::Network(source_id),
                        source_id.0,
                        owner,
                        handle,
                    )
                }
            };
            if index == 0 {
                first_monitor = Some((monitor.clone(), lease_key, identity, owner));
                first_handle = Some(handle);
            }
            hooks.push(monitor as Arc<dyn SessionStopHook>);
        }
        // P1-5b/c: 输出证据 → SignalVerified。HLS 输出优先用落盘分片；
        // 其余（RTMP 输出 / 无本地产物）用 ffmpeg `-progress` 帧计数。
        if let Some((monitor, key, identity, owner)) = first_monitor {
            let hls_output = session.outputs.iter().any(|kind| kind == "hls");
            let use_segments = hls_output && self.hls_evidence_dir.is_some();
            let source: Box<dyn crate::output_evidence::EvidenceSource> = if use_segments {
                Box::new(crate::output_evidence::SegmentEvidence::new(
                    self.hls_evidence_dir
                        .as_ref()
                        .expect("checked above")
                        .clone(),
                ))
            } else {
                if hls_output {
                    tracing::warn!(
                        session = %session.session_id.0,
                        "HLS output materialized but no HLS evidence dir configured; falling back to ffmpeg frame progress"
                    );
                }
                Box::new(crate::output_evidence::FrameProgressEvidence::new(
                    self.frame_progress.clone(),
                    first_handle.expect("first target has a handle"),
                    crate::output_evidence::FRAME_EVIDENCE_MIN,
                ))
            };
            if multi_input {
                tracing::warn!(
                    session = %session.session_id.0,
                    "multi-input session with evidence probe: attached to the first input only (output ownership cannot be attributed)"
                );
            }
            let probe = crate::output_evidence::spawn(
                if use_segments {
                    "hls-segment"
                } else {
                    "ffmpeg-frames"
                },
                identity,
                key,
                owner,
                self.leases.clone(),
                monitor,
                self.events.clone(),
                source,
            );
            // 先停证据探针，再停 monitor/backend。
            hooks.insert(0, probe as Arc<dyn SessionStopHook>);
        }
        Ok(Some(Arc::new(CompositeStopHook::new(hooks))))
    }
}
