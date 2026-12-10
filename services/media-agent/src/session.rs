//! Phase 0.7A: MediaSession + SessionManager — Runtime Ownership 层。
//!
//! 契约锚点 (全部 FROZEN, 实现级对齐):
//! - RUNTIME_SESSION_MODEL §2/§3: Session = canonical 运行时组合单元, **逻辑持有、物理引用**
//!   (绝不包含 concrete Pipeline/GStreamer 对象); 两级状态 (粗态 §3 + 微相位 Addendum §4.3);
//!   RELEASED→RUNNING 必须拒绝 (#114)。
//! - RUNTIME_SESSION_MODEL §4.1: **Runtime Session Manager 是 Session 唯一创建者/销毁者**;
//!   Provider/Backend/Supervisor 均不创建 Session; "Session owns lifecycle / Backend owns
//!   object / Handle links the two"。
//! - RUNTIME_LIFECYCLE_SEQUENCE §1: Intent → Preflight → Reserve → Create Session →
//!   Lease → Binding verify → Backend.instantiate → Allocate → Backend.start → Running;
//!   §2 铁律: 失败分支绝不遗留孤儿 Reservation/Lease/Allocation; **creator = destroyer**。
//! - MEDIA_BACKEND_CONTRACT §1.1 (P0-8): Backend 只消费已授权 Resource, 不得自行寻找设备。
//!
//! 并发: 多会话共享 `SharedResourceRegistry` (原子 acquire) — 后到会话对同资源 `NotAcquirable`
//! (单 agent 多会话仲裁; 无全局 Scheduler, 用户 §十九)。

#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::contracts::backend::MediaBackend;
use crate::device::DeviceInfo;
use crate::events::{RuntimeEvent, RuntimeEventSink};
use crate::graph_intent::GraphRuntimeIntent;
use crate::lease::{DeviceLease, LeaseManager, RuntimeLease};
use crate::pipeline::{MaterializeMode, PipelineError, PipelineHandle, SourcePlan};
use crate::port::PortRegistry;
use crate::preflight::{PreflightInputs, PreflightReport};
use crate::resolver::BindingAuthorization;
use crate::resource::{AcquisitionRequest, SharedResourceRegistry};
use crate::source::{LeaseKey, ResourceOwner, SourceRef};
use crate::supervisor::Supervisor;

/// 会话 ID (canonical; 独立于硬件身份, 模型 §2)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionId(pub Uuid);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session-{}", self.0.simple())
    }
}

/// 粗态 (RUNTIME_SESSION_MODEL §3; 对外投影; 白名单迁移, RELEASED→Running 恒拒绝 #114)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Reserved,
    Running,
    Paused,
    Releasing,
    Released,
}

impl SessionState {
    pub fn can_transition_to(self, to: Self) -> bool {
        use SessionState::*;
        matches!(
            (self, to),
            (Reserved, Running)
                | (Reserved, Releasing)
                | (Reserved, Released)
                | (Running, Paused)
                | (Running, Releasing)
                | (Paused, Running)
                | (Paused, Releasing)
                | (Releasing, Released)
        )
    }
}

/// 微相位 (Addendum §4.3; 对内生命周期引擎步进)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Requested,
    Provisioning,
    Binding,
    Leased,
    Starting,
    Running,
    Stopping,
    Released,
    ProvisioningFailed,
    BindingFailed,
    StartFailed,
    Degraded,
    Recovery,
    Terminated,
}

impl SessionPhase {
    /// 是否处于失败/终态 (保留供诊断, 等 close)。
    pub fn is_terminal_failure(self) -> bool {
        matches!(
            self,
            SessionPhase::ProvisioningFailed
                | SessionPhase::BindingFailed
                | SessionPhase::StartFailed
                | SessionPhase::Terminated
        )
    }
    /// 相位迁移白名单 (P0-2: 引擎所有 set_phase 必须过此守卫; 非法迁移 = 编程错误, 拒绝并 Critical 上报)。
    pub fn can_transition_to(self, to: Self) -> bool {
        use SessionPhase::*;
        matches!(
            (self, to),
            (Requested, Provisioning)
                | (Requested, ProvisioningFailed)
                | (Provisioning, Binding)
                | (Provisioning, Terminated)
                | (Provisioning, ProvisioningFailed)
                | (Binding, Leased)
                | (Binding, Starting)
                | (Binding, Terminated)
                | (Binding, BindingFailed)
                | (Leased, Starting)
                | (Leased, Stopping)
                | (Leased, Terminated)
                | (Starting, Running)
                | (Starting, Stopping)
                | (Starting, StartFailed)
                | (Running, Stopping)
                | (Running, Degraded)
                | (Running, Recovery)
                | (Stopping, Released)
                | (Stopping, Terminated)
                | (Degraded, Recovery)
                | (Degraded, Starting)
                | (Degraded, Terminated)
                | (Recovery, Running)
                | (Recovery, Degraded)
                | (Recovery, Terminated)
                | (ProvisioningFailed, Terminated)
                | (BindingFailed, Terminated)
                | (StartFailed, Terminated)
        )
    }
}

/// 资源占用相位 (与 Resource.state 对齐的会话侧视图)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimPhase {
    Reserved,
    Allocated,
}

/// 会话侧资源占用凭据 (同一锁域内与 Resource.state 一致推进, 见 SessionManager)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceClaim {
    pub resource_id: Uuid,
    pub phase: ClaimPhase,
}

/// 会话健康快照 (watchdog/事件投影消费; 不含具体 vendor 字段)。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionHealthSnapshot {
    pub last_ok_at: Option<i64>,
    pub last_error: Option<String>,
}

/// MediaSession — canonical 运行时组合单元 (模型 §2; 逻辑持有、物理引用)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaSession {
    pub session_id: SessionId,
    pub state: SessionState,
    pub phase: SessionPhase,
    /// canonical 语义图描述 (非 GStreamer 管线)。
    pub graphs: GraphRuntimeIntent,
    pub source_ports: Vec<Uuid>,
    pub output_ports: Vec<Uuid>,
    pub resource_claims: Vec<ResourceClaim>,
    pub leases: Vec<DeviceLease>,
    /// Typed runtime leases for Network sources; Device leases remain in `leases` for wire compatibility.
    pub runtime_leases: Vec<RuntimeLease>,
    /// Backend 所拥有的 pipeline 实例句柄 (Handle 链接 Session↔对象)。
    /// Alpha-1 兼容保留 = 首输入主句柄（= `inputs.first()`）。
    pub pipeline: Option<PipelineHandle>,
    /// P1a: **物化**输出 kind 列表（start() 从 materialize 产物回填; 空 = 纯分析——
    /// 含 kind 声明输出但目标 env 缺失的 fail-soft 降级, 绝不虚报声明态）。
    pub outputs: Vec<String>,
    /// Alpha-1 (D10 激活): 多输入句柄表（每实例化管线一行, 序 = plans 序;
    /// 空 = 未 start。start() 全量回填, stop 逆序全停——creator=destroyer 延续）。
    pub inputs: Vec<SessionInput>,
    pub health: SessionHealthSnapshot,
    pub created_at: i64,
}

/// Alpha-1: 会话输入摘要（D10 每管线句柄表行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInput {
    /// Canonical source identity; this is authoritative for Device/Network/SelfTest.
    pub source_ref: SourceRef,
    /// Legacy hardware projection; Network/SelfTest use nil and never use it for ownership.
    pub device_id: Uuid,
    pub handle: PipelineHandle,
}

/// 会话错误。
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("preflight FAIL: {0:?}")]
    PreflightFailed(PreflightReport),
    #[error("resource conflict: {0}")]
    ResourceConflict(String),
    #[error("resource state error: {0}")]
    ResourceState(#[from] crate::resource::ResourceStateError),
    #[error("lease error: {0}")]
    Lease(#[from] crate::lease::LeaseError),
    #[error("unknown session {0}")]
    UnknownSession(SessionId),
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    #[error("pipeline error: {0}")]
    Pipeline(#[from] crate::pipeline::PipelineError),
    #[error("backend unavailable: {0}")]
    BackendUnavailable(String),
    /// W2-LIFECYCLE-01: stop was requested while backend.start is in flight.
    /// The cancellation intent is recorded and bounded-waited, but the media
    /// process is not confirmed stopped yet — resources remain held.
    #[error("stop pending: start cancellation recorded but backend stop is not confirmed")]
    StopPending,
    /// W2-LIFECYCLE-01: start exceeded the bounded wait. Cancellation was
    /// recorded; a late backend.start result is fenced and cleaned by tick/stop.
    #[error("start timed out after {0}; cancellation requested; resources remain held")]
    StartTimedOut(String),
    /// W2-LIFECYCLE-01: cancellation won the race; the late start was rolled
    /// back after confirmed child/pipeline teardown.
    #[error("start canceled before Running")]
    StartCancelled,
}

/// 会话运行参数 (接线 Config 既有旋钮)。
#[derive(Debug, Clone)]
pub struct SessionTuning {
    pub default_lease_ttl: Duration,
    pub lease_renew_window: Duration,
    /// 每个 Resource claim 的 Reservation TTL（ms）。保留既有配置字段名，
    /// RH-RES-01A 起语义由 Resource Registry per-claim TTL 持有，不再用 Session 创建时间近似。
    pub reservation_window_ms: u64,
    /// W2-LIFECYCLE-01: bounded wait for backend.start. A hung backend start
    /// must not block the command surface forever; cancellation is recorded and
    /// a late completion is fenced/cleaned by tick or stop.
    pub start_timeout: Duration,
    /// W2-LIFECYCLE-01: bounded wait for `stop()` while a start is in flight.
    pub start_cancel_wait: Duration,
}

impl Default for SessionTuning {
    fn default() -> Self {
        Self {
            default_lease_ttl: Duration::from_secs(60),
            lease_renew_window: Duration::from_secs(15),
            reservation_window_ms: 30_000,
            start_timeout: Duration::from_secs(30),
            start_cancel_wait: Duration::from_secs(5),
        }
    }
}

/// 运行时私有槽 (不进 MediaSession 语义结构)。
#[derive(Debug, Clone)]
struct SessionInner {
    session: MediaSession,
    /// 资源/租约 holder (= session_id.0)。
    holder: Uuid,
    /// P1-2: backend.stop 已**确认死亡**的句柄。fail-closed 重试时跳过这些
    /// 句柄（重复 stop 会被 backend 视为未知句柄，且绝不能再执行一次释放链）。
    stopped_inputs: Vec<PipelineHandle>,
    /// P1-2: stop hooks 已执行（at-most-once；重试不重复调用外部 hook）。
    stop_hooks_ran: bool,
    /// stop 链在途标记：区分“并发 stop”与“上次失败后的显式重试”。
    stop_in_flight: bool,
    /// Start-rollback fail-closed: handles whose teardown was not confirmed.
    /// `stop()` retries these on the next call (phase stays Stopping).
    pending_stop_inputs: Vec<PipelineHandle>,
    /// Output targets claimed for this session (HLS dir / RTMP URL).
    output_claims: Vec<String>,
    /// Health projection: a `released` event was already emitted. Makes
    /// stop/close/terminal-failure release accounting idempotent per session
    /// (the reducer decrements active_sessions on every `released` event).
    released_emitted: bool,
    /// W2-LIFECYCLE-01: start attempt generation. A late backend.start result
    /// may only clean up the attempt it belongs to.
    start_generation: u64,
    /// True while backend.start is in flight. `stop()` cannot tear down while
    /// this is true (the backend call may still produce a live process).
    start_in_flight: bool,
    /// Operator cancellation intent. Checked before every publish; a late
    /// start success must never reactivate a canceled session.
    start_cancel_requested: bool,
}

/// W2-LIFECYCLE-01: a start whose bounded wait expired. The backend.start
/// worker still owns the result channel; tick or stop drains it, then runs the
/// normal fail-closed rollback (never releases resources before teardown).
#[derive(Debug)]
struct PendingStart {
    generation: u64,
    journal: Vec<CompletedStep>,
    receiver: Receiver<Result<(), crate::pipeline::PipelineError>>,
    abandoned: bool,
}

/// Canonical output-target key: kind + normalized target. Trailing slashes on
/// directory targets are not semantically distinct; RTMP URLs are kept as-is.
fn output_claim_key(out: &crate::pipeline::OutputPlan) -> String {
    let target = out.target.trim_end_matches('/');
    let target = if target.is_empty() {
        out.target.as_str()
    } else {
        target
    };
    format!("{}:{target}", out.kind.as_str())
}

/// W2-LIFECYCLE-01: disposition of a start rollback. A canceled start must end
/// Released (operator intent) and must not emit SessionFailed; a failed start
/// keeps the existing StartFailed diagnostic terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartRollback {
    Failed,
    Canceled,
}

/// D1 (RH-LC-01): start() CompletedStep 日志 — 每完成一步即追加;
/// 任一失败点统一交 [`SessionManager::rollback_start_journal`]
/// 按记录逆序撤销 (替代原手写分段 rollback)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompletedStep {
    /// create() 已持有的 lease+reservation (start 任一步失败都必须归还)。
    LeasesHeld,
    /// Backend.instantiate 已产出的句柄 (已启动句柄同途; 撤销 = 逆序 stop)。
    Instantiated(PipelineHandle),
    /// 至少一个 claim 已成功推进 Allocated。journal 只记录**已完成**副作用；
    /// undo = release_allocation(holder)，holder 级回收天然覆盖其余成功子集。
    AllocationAcquired,
}

/// A2-8-02-E: Session 停止生命周期接线缝（第七轮终裁 §12.4）。
///
/// SessionManager 只见**抽象 hook**, 不理解 Program/GStreamer（禁
/// `Session{program_graph}`/直调 stop_program）。hook 在 Input 停止**之前**
/// 触发（停止序: Program Stop→Tap Detach→Input Stop→Resource Release）;
/// **hook 失败不截断停止/释放链**（沿既有"backend.stop 失败不截断"原则）。
pub trait SessionStopHook: Send + Sync {
    /// 会话进入 Stopping 时的执行资源收尾；Err 只记录，停止链继续。
    fn on_session_stopping(&self, id: &SessionId) -> Result<(), String>;

    /// 会话**成功**停止 (Released) 后调用；失败/fail-closed 不调用。
    /// 默认 no-op：只有需要发布健康态的 hook（GStreamer watchdog）覆盖。
    fn on_session_stopped(&self, _id: &SessionId) -> Result<(), String> {
        Ok(())
    }
}

/// P0 生产监督接线缝（2026-12-10 复核）: SessionManager 仍是唯一生命周期
/// owner，但不理解 GStreamer/FFmpeg。组合根注入本工厂后，`start()` 在管线
/// 已 start、会话仍处 `Starting`（此阶段 `stop()` 尚不能并发进入）时创建
/// 监督体（ingest watchdog / recovery monitor），并把返回的 stop hook 与
/// 会话绑定。
///
/// 契约:
/// - **每个成功 start 恰好调用一次**；失败 = start 失败并走既有逆序回滚
///   （绝不允许“管线在跑、无人监督”的会话进入 Running）；
/// - 监督体必须在返回前完成自检；返回的 hook 在 `SessionManager::stop`
///   中先于 `backend.stop` 调用（先停监督，再拆管线/释放租约）；
/// - `resources` 是 manager 的同一实例，仅供网络源 claim 重校验只读使用。
pub trait SessionSupervisorFactory: Send + Sync {
    fn spawn(
        &self,
        session: &MediaSession,
        resources: &SharedResourceRegistry,
    ) -> Result<Option<Arc<dyn SessionStopHook>>, String>;
}

/// Runtime Session Manager — **Session 唯一创建者/销毁者** (模型 §4.1)。
///
/// **0.7C-6 D8 解耦**: 事件经注入的 `RuntimeEventSink` 直连组合根唯一
/// `RuntimeEventLog` (单表单锁全局 FIFO), **不再穿越 Supervisor** —
/// `sup` 只剩恢复决策职责 (watchdog tick 调用面零变更)。
pub struct SessionManager {
    resources: SharedResourceRegistry,
    leases: Arc<dyn LeaseManager>,
    /// A2-8-02-E（第八轮终裁 P0 修复）: **Session-scoped** 停止生命周期
    /// 回调关联表——多 Session 各自注册互不覆盖（原单槽 Option 会被第二
    /// Session 覆盖, 使首 Session 的 Program 资源永不 teardown=G1 多
    /// Session 复现）。stop 完成后条目移除（防 Runtime 引用残留）。
    /// 这是 Session 生命周期回调关联表, **非 Device/execution identity
    /// registry**。
    stop_hooks: Mutex<HashMap<SessionId, std::sync::Arc<dyn SessionStopHook>>>,
    sup: Arc<Mutex<Supervisor>>,
    backend: Arc<dyn MediaBackend>,
    devices: Arc<Vec<DeviceInfo>>,
    authorizations: Arc<HashMap<Uuid, BindingAuthorization>>,
    /// RF-SRC-RTMP-02 (plan D11): 生产 RTMP 准入唯一授权真值（startup-only，
    /// 由组合根加载后注入；Network source 绝不进入上面的 device
    /// `authorizations` map）。None = 本 manager 无网络授权（Production RTMP
    /// fail-closed；Diagnostic 保持 loopback fixture 语义）。
    network_binding: Option<Arc<crate::network_binding::NetworkSourceBinding>>,
    registry: Option<PortRegistry>,
    mode: MaterializeMode,
    tuning: SessionTuning,
    sessions: Mutex<HashMap<SessionId, SessionInner>>,
    events: Arc<dyn RuntimeEventSink>,
    /// P0 生产监督工厂（组合根注入; None = 诊断/自测路径保持既有手工接线）。
    supervision_factory: Mutex<Option<Arc<dyn SessionSupervisorFactory>>>,
    /// D14: 观察序号起点 1（0 = absent 保留给 serde default）; 每次 runtime_state() 递增。
    observation_revision: std::sync::atomic::AtomicU64,
    /// D14: 观察谱系（构造一次 UUIDv4; 重启换新 → (lineage, revision) 进程内全序）。
    observation_lineage: uuid::Uuid,
    /// W1 audit: exclusive output-target ownership (HLS dir / RTMP URL).
    /// Two concurrent sessions writing the same playlist/URL corrupt each
    /// other and cross-contaminate segment evidence; claim at start, release
    /// only after confirmed stop/rollback.
    output_owners: Mutex<HashMap<String, SessionId>>,
    /// W2-LIFECYCLE-01: timed-out starts awaiting their late backend result.
    /// Kept out of SessionInner so the semantic session copy stays clean.
    pending_starts: Mutex<HashMap<SessionId, PendingStart>>,
}

impl SessionManager {
    /// 构造 (依赖注入; Backend 由调用方按 AdapterRegistry 规则提供 — mock 世界注 MockBackend,
    /// 真机注 `AdapterRegistry::build_media_backend()` 结果)。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        resources: SharedResourceRegistry,
        leases: Arc<dyn LeaseManager>,
        sup: Arc<Mutex<Supervisor>>,
        backend: Arc<dyn MediaBackend>,
        devices: Arc<Vec<DeviceInfo>>,
        authorizations: Arc<HashMap<Uuid, BindingAuthorization>>,
        network_binding: Option<Arc<crate::network_binding::NetworkSourceBinding>>,
        registry: Option<PortRegistry>,
        mode: MaterializeMode,
        tuning: SessionTuning,
        events: Arc<dyn RuntimeEventSink>,
    ) -> Self {
        Self {
            resources,
            leases,
            stop_hooks: Mutex::new(HashMap::new()),
            sup,
            backend,
            devices,
            authorizations,
            network_binding,
            registry,
            mode,
            tuning,
            sessions: Mutex::new(HashMap::new()),
            events,
            supervision_factory: Mutex::new(None),
            observation_revision: std::sync::atomic::AtomicU64::new(1),
            observation_lineage: uuid::Uuid::new_v4(),
            output_owners: Mutex::new(HashMap::new()),
            pending_starts: Mutex::new(HashMap::new()),
        }
    }

    fn emit(&self, ev: RuntimeEvent) {
        self.events.emit(ev);
    }

    /// Claim every output target of `plans` for `id`. Same-session re-claim is
    /// idempotent; a different owner fails before any backend action.
    fn claim_output_targets(
        &self,
        id: &SessionId,
        plans: &[crate::pipeline::PipelinePlan],
    ) -> Result<Vec<String>, SessionError> {
        let mut owners = self.output_owners.lock().unwrap();
        let mut claimed: Vec<String> = Vec::new();
        for plan in plans {
            for out in &plan.outputs {
                let key = output_claim_key(out);
                match owners.get(&key) {
                    Some(owner) if owner != id => {
                        for k in &claimed {
                            if owners.get(k) == Some(id) {
                                owners.remove(k);
                            }
                        }
                        return Err(SessionError::ResourceConflict(format!(
                            "output target already owned by another session: {key}"
                        )));
                    }
                    Some(_) => {
                        // Same session already owns this target; idempotent.
                    }
                    None => {
                        owners.insert(key.clone(), *id);
                        claimed.push(key);
                    }
                }
            }
        }
        Ok(claimed)
    }

    /// Release this session's output claims (idempotent; owner-checked).
    fn release_output_claims(&self, id: &SessionId) {
        let claims = {
            let mut guard = self.sessions.lock().unwrap();
            guard
                .get_mut(id)
                .map(|inner| std::mem::take(&mut inner.output_claims))
                .unwrap_or_default()
        };
        let mut owners = self.output_owners.lock().unwrap();
        for key in claims {
            if owners.get(&key) == Some(id) {
                owners.remove(&key);
            }
        }
    }

    /// A2-8-02-E: 注册**本 Session** 的停止生命周期 hook（Session-scoped
    /// 关联表; 同 Session 重复注册=覆盖, 他 Session 条目不受影响——
    /// 第八轮终裁 E-4）。组合根在 program 装配后接线。
    pub fn register_stop_hook(&self, id: &SessionId, hook: std::sync::Arc<dyn SessionStopHook>) {
        self.stop_hooks.lock().unwrap().insert(*id, hook);
    }

    /// 组合根注入生产监督工厂（诊断路径不注入 = 既有手工接线零变化）。
    /// 必须在控制面开始接单前调用；重复注入以后者为准。
    pub fn set_supervisor_factory(&self, factory: Arc<dyn SessionSupervisorFactory>) {
        *self.supervision_factory.lock().unwrap() = Some(factory);
    }

    /// 回归测试锚（E-5: Released 后条目移除的可观测性）。
    #[cfg(test)]
    pub(crate) fn stop_hooks_len(&self) -> usize {
        self.stop_hooks.lock().unwrap().len()
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    /// 由 intent + 资源注册表推导目标资源占用请求 (每个设备 1 个 `-input` 资源;
    /// registry=None 时为空 → Preflight WARN legacy 路径)。
    fn derive_claims(&self, intent: &GraphRuntimeIntent) -> Vec<AcquisitionRequest> {
        // holder 占位 (preflight 判定阶段不写任何状态; 真实 holder = session_id 在 create 时填入)。
        let holder = Uuid::nil();
        let mut claims = Vec::new();
        self.resources.with_inner(|reg| {
            for d in &intent.devices {
                let owner = match &d.pipeline.source {
                    crate::graph_intent::SourceIntent::Rtmp { source_id, .. } => {
                        ResourceOwner::Network(*source_id)
                    }
                    crate::graph_intent::SourceIntent::Decklink { .. } => {
                        let Ok(device_id) = Uuid::parse_str(&d.device_id) else {
                            continue;
                        };
                        ResourceOwner::Device(device_id)
                    }
                    crate::graph_intent::SourceIntent::SelfTest => continue,
                };
                if let Some(res) = reg.resources.iter().find(|r| {
                    let legacy_device_match = match owner {
                        ResourceOwner::Device(device_id) => r.device_id == device_id,
                        ResourceOwner::Network(_) => false,
                    };
                    (r.owner == owner || legacy_device_match) && r.capability.ends_with("-input")
                }) {
                    claims.push(AcquisitionRequest {
                        holder,
                        resource_id: res.id,
                        expected_capability: res.capability.clone(),
                    });
                }
            }
        });
        claims
    }

    /// 创建会话: Preflight → Reserve → 建档 → Lease → Binding verify (冻结顺序;
    /// 任一步失败 → 逆序回滚 → 零孤儿 → `Err`)。成功后会话处于粗态 Reserved / 相位 Leased。
    pub fn create(&self, intent: GraphRuntimeIntent) -> Result<SessionId, SessionError> {
        let session_id = SessionId(Uuid::new_v4());
        let holder = session_id.0;

        // 步 0: Requested 登记 (供诊断; 失败即移除)。
        self.sessions.lock().unwrap().insert(
            session_id,
            SessionInner {
                session: MediaSession {
                    session_id,
                    state: SessionState::Reserved,
                    phase: SessionPhase::Requested,
                    graphs: intent.clone(),
                    source_ports: Vec::new(),
                    output_ports: Vec::new(),
                    resource_claims: Vec::new(),
                    leases: Vec::new(),
                    runtime_leases: Vec::new(),
                    pipeline: None,
                    outputs: Vec::new(),
                    inputs: Vec::new(),
                    health: SessionHealthSnapshot::default(),
                    created_at: Self::now_ms() as i64,
                },
                holder,
                stopped_inputs: Vec::new(),
                stop_hooks_ran: false,
                stop_in_flight: false,
                pending_stop_inputs: Vec::new(),
                output_claims: Vec::new(),
                released_emitted: false,
                start_generation: 0,
                start_in_flight: false,
                start_cancel_requested: false,
            },
        );

        let cleanup = |mgr: &Self, sid: SessionId, holder: Uuid| {
            // create 阶段 Abort: 撤销 holder 名下仍处 Reserved 的 claims，再释放租约并移除表项。
            mgr.resources.abort_reservations_of(holder);
            if let Some(inner) = mgr.sessions.lock().unwrap().remove(&sid) {
                for l in &inner.session.leases {
                    let _ = mgr.leases.release(l);
                }
                for l in &inner.session.runtime_leases {
                    let _ = mgr.leases.release_key(l);
                }
            }
        };

        let result = self.create_inner(&session_id, &holder, &intent);
        if let Err(e) = &result {
            // SessionCreated is emitted after Provisioning; only then must the
            // failed creation be matched by a released projection. Preflight/
            // Reserve failures never incremented active_sessions.
            let released_from = self
                .sessions
                .lock()
                .unwrap()
                .get(&session_id)
                .map(|i| i.session.phase)
                .filter(|phase| {
                    !matches!(
                        phase,
                        SessionPhase::Requested | SessionPhase::ProvisioningFailed
                    )
                });
            cleanup(self, session_id, holder);
            self.emit(RuntimeEvent::SessionFailed {
                session_id: session_id.0,
                reason: format!("create: {e}"),
            });
            if let Some(from) = released_from {
                self.emit(RuntimeEvent::SessionStateChanged {
                    session_id: session_id.0,
                    from: format!("{from:?}").to_lowercase(),
                    to: "released".into(),
                });
            }
        }
        result.map(|_| session_id)
    }

    fn create_inner(
        &self,
        session_id: &SessionId,
        holder: &Uuid,
        intent: &GraphRuntimeIntent,
    ) -> Result<(), SessionError> {
        // 步 1: Preflight (只判断; FAIL ⇒ 零预留零回滚)。
        let claims = self.derive_claims(intent);
        {
            let report = self.run_preflight(intent, &claims);
            if !report.is_ok() {
                let _ = self.set_phase(session_id, SessionPhase::ProvisioningFailed);
                return Err(SessionError::PreflightFailed(report));
            }
        }

        // 步 2: Reserve (原子 acquire; 后到会话同资源 → ResourceConflict)。
        {
            let mut reserved: Vec<AcquisitionRequest> = Vec::new();
            for claim in &claims {
                let req = AcquisitionRequest {
                    holder: *holder,
                    ..claim.clone()
                };
                self.resources
                    .acquire(&req, Self::now_ms(), self.tuning.reservation_window_ms)
                    .map_err(|e| {
                        SessionError::ResourceConflict(format!("{}: {e}", claim.resource_id))
                    })?;
                reserved.push(req);
            }
            let mut guard = self.sessions.lock().unwrap();
            let inner = guard.get_mut(session_id).expect("session registered");
            inner.session.resource_claims = reserved
                .into_iter()
                .map(|r| ResourceClaim {
                    resource_id: r.resource_id,
                    phase: ClaimPhase::Reserved,
                })
                .collect();
            inner.session.source_ports = claims.iter().map(|c| c.resource_id).collect();
        }
        self.set_phase(session_id, SessionPhase::Provisioning)?;

        // 步 3: 建档完成 (粗态 Reserved), SessionCreated。
        self.emit(RuntimeEvent::SessionCreated {
            session_id: session_id.0,
        });

        // 步 4: Lease (owner = session id 字符串)。**事务式** (P0-1):
        // 多设备逐台 acquire, 任一台失败 → 逆序释放已获取的全部租约 (绝不留部分成功孤儿)。
        let mut leases: Vec<DeviceLease> = Vec::new();
        let mut runtime_leases: Vec<RuntimeLease> = Vec::new();
        for d in &intent.devices {
            let result = match &d.pipeline.source {
                crate::graph_intent::SourceIntent::Rtmp { source_id, .. } => self
                    .leases
                    .acquire_key(
                        &LeaseKey::Network(*source_id),
                        &session_id.to_string(),
                        self.tuning.default_lease_ttl,
                    )
                    .map(|lease| {
                        runtime_leases.push(lease);
                    }),
                crate::graph_intent::SourceIntent::Decklink { .. } => {
                    let Ok(u) = Uuid::parse_str(&d.device_id) else {
                        return Err(SessionError::InvalidTransition("device_id 解析失败".into()));
                    };
                    self.leases
                        .acquire(&u, &session_id.to_string(), self.tuning.default_lease_ttl)
                        .map(|lease| leases.push(lease))
                }
                crate::graph_intent::SourceIntent::SelfTest => Ok(()),
            };
            if let Err(e) = result {
                for l in &leases {
                    let _ = self.leases.release(l);
                }
                for l in &runtime_leases {
                    let _ = self.leases.release_key(l);
                }
                return Err(e.into());
            }
        }
        {
            let mut guard = self.sessions.lock().unwrap();
            let inner = guard.get_mut(session_id).expect("session registered");
            inner.session.leases = leases.clone();
            inner.session.runtime_leases = runtime_leases.clone();
            for l in &leases {
                self.emit(RuntimeEvent::LeaseGranted {
                    device_id: l.device_id,
                    lease_id: Uuid::new_v5(&Uuid::nil(), l.owner.as_bytes()),
                });
            }
        }

        // 步 5: Binding authorization verify（backend-neutral；不读取 concrete runtime address）。
        // 相位序 (Addendum §4.3): Provisioning → Binding → Leased (租约已持 + 绑定已验 = 就绪可 start)。
        if !self.authorizations.is_empty() {
            // D5: 实查强度 (key-existence ≠ verified)。
            let missing: Vec<Uuid> = intent
                .devices
                .iter()
                .filter_map(|d| Uuid::parse_str(&d.device_id).ok())
                .filter(|u| {
                    !self
                        .authorizations
                        .get(u)
                        .is_some_and(|a| a.is_production_grade())
                })
                .collect();
            if !missing.is_empty() {
                let _ = self.set_phase(session_id, SessionPhase::BindingFailed);
                return Err(SessionError::InvalidTransition(format!(
                    "目标设备缺少生产绑定: {missing:?}"
                )));
            }
            // P0-7D: 绑定验证通过 = 身份解析收敛语义时刻, 逐设备点亮
            // IdentityResolved (词表在册, 原零生产; confidence 用绑定时达到的
            // Confidence+ResolverMatch canonical 描述)。
            for u in intent
                .devices
                .iter()
                .filter_map(|d| Uuid::parse_str(&d.device_id).ok())
            {
                let confidence = self
                    .authorizations
                    .get(&u)
                    .map(|a| format!("{:?}/{:?}", a.confidence, a.match_kind).to_lowercase())
                    .unwrap_or_else(|| "unverified".to_string());
                self.events.emit(RuntimeEvent::IdentityResolved {
                    device_id: u,
                    confidence,
                });
            }
        }

        // RF-SRC-RTMP-02 TG-2 (plan D11): Production 网络准入第二道闸 —
        // 五元组 (source_id, protocol, canonical ip, port, exact path) 必须
        // 对 startup binding 精确授权，fail-closed 发生在任何 spawn 之前
        // (步 1 Preflight 已判一次; 此处 lease/reservation 建立后再核一次)。
        // 错误经 NetworkBindingError 的 redaction-safe Display 呈现。
        let has_rtmp_source = intent.devices.iter().any(|d| {
            matches!(
                d.pipeline.source,
                crate::graph_intent::SourceIntent::Rtmp { .. }
            )
        });
        if has_rtmp_source {
            match &self.network_binding {
                Some(binding) => {
                    for d in &intent.devices {
                        if let crate::graph_intent::SourceIntent::Rtmp {
                            source_id,
                            endpoint,
                        } = &d.pipeline.source
                        {
                            if let Err(e) = binding.authorize(source_id, endpoint) {
                                let _ = self.set_phase(session_id, SessionPhase::BindingFailed);
                                return Err(SessionError::InvalidTransition(format!(
                                    "network source admission rejected: {e}"
                                )));
                            }
                        }
                    }
                }
                None if matches!(self.mode, MaterializeMode::Production) => {
                    let _ = self.set_phase(session_id, SessionPhase::BindingFailed);
                    return Err(SessionError::InvalidTransition(
                        "Production RTMP source requires NetworkSourceBinding admission (fail-closed)"
                            .into(),
                    ));
                }
                None => {}
            }
        }
        self.set_phase(session_id, SessionPhase::Binding)?;

        // RH-RES-01A Renew: Binding 验证完成是一次真实进度点；在进入 Leased 前
        // 原子续期本 Session 的全部 Reserved claims。若任一 claim 已不再由本 holder
        // 持有，fail-closed，由 create() 外层 cleanup 执行 Abort + lease 回收。
        let claim_ids: Vec<Uuid> = self
            .sessions
            .lock()
            .unwrap()
            .get(session_id)
            .map(|i| {
                i.session
                    .resource_claims
                    .iter()
                    .map(|c| c.resource_id)
                    .collect()
            })
            .unwrap_or_default();
        if !self.resources.renew_claims(
            *holder,
            &claim_ids,
            Self::now_ms(),
            self.tuning.reservation_window_ms,
        ) {
            return Err(SessionError::ResourceConflict(
                "reservation renew rejected (missing/wrong-holder/expired claim)".into(),
            ));
        }

        // 2026-12-10（租约 owner 代际）：新 owner 拿到租约 = 新监督代际。
        // 清掉同设备/同源上一代残留的 attempts/ManualRequired——上一代的监督
        // 线程由 stop hook 先 join（owner 校验保证它不会清掉本代预算）。
        // 不清预算会让新会话继承旧的 Escalate 状态（watchdog 永不 recover）。
        {
            let mut sup = self.sup.lock().unwrap();
            for l in &leases {
                sup.register(l.device_id);
            }
            for l in &runtime_leases {
                match l.key {
                    LeaseKey::Device(device_id) => sup.register(device_id),
                    LeaseKey::Network(source_id) => sup.register(source_id.0),
                }
            }
        }

        self.set_phase(session_id, SessionPhase::Leased)?;
        Ok(())
    }

    /// 启动会话: materialize → Backend.instantiate → Allocate → Backend.start → Running
    /// (冻结顺序; 失败统一走 D1 LifecycleJournal 逆序回滚:
    /// stop 全部句柄(逆序) → release allocation → release lease → release reservation)。
    pub fn start(&self, id: &SessionId) -> Result<(), SessionError> {
        let backend = Arc::clone(&self.backend);

        // Reservation ownership is protected without an eager renew: tick()
        // excludes active-phase holders from expiry, and allocate_for fails
        // closed if a concurrent expiry won before Starting. Renewing here
        // would hide that failure behind an early error and skip the
        // zero-orphan rollback path.

        let (intent, holder, mode, from_phase, generation) = {
            let mut guard = self.sessions.lock().unwrap();
            let inner = guard.get_mut(id).ok_or(SessionError::UnknownSession(*id))?;
            let from = inner.session.phase;
            if from != SessionPhase::Leased && from != SessionPhase::Binding {
                return Err(SessionError::InvalidTransition(format!(
                    "start 需要相位 Leased/Binding, 实际 {from:?} (double-start 防护)"
                )));
            }
            if inner.session.pipeline.is_some() || inner.start_in_flight {
                return Err(SessionError::InvalidTransition(
                    "pipeline/start 已存在 (double-start 防护)".into(),
                ));
            }
            // 2026-12-10 复核（并发 double-start）：检查与 Starting 迁移必须同锁
            // 完成。原实现先放锁再 set_phase，而 set_phase(from==to) 对第二个
            // start 静默成功 → 双 materialize/allocate，第二个 rollback 会释放
            // 第一个的租约/资源，留下孤儿管线。
            inner.start_generation = inner.start_generation.wrapping_add(1);
            inner.start_in_flight = true;
            inner.start_cancel_requested = false;
            inner.session.phase = SessionPhase::Starting;
            (
                inner.session.graphs.clone(),
                inner.holder,
                self.mode,
                from,
                inner.start_generation,
            )
        };
        self.emit(RuntimeEvent::SessionStateChanged {
            session_id: id.0,
            from: format!("{from_phase:?}").to_lowercase(),
            to: "starting".into(),
        });

        // D1 (RH-LC-01): CompletedStep journal — 首条 = create() 已持有的
        // lease/reservation; 之后每完成一步追加, 失败点统一逆序撤销。
        let mut journal = vec![CompletedStep::LeasesHeld];

        // 步 1: materialize (纯函数)。**P0 (Round 3)**: 此时本会话已持有 lease/reservation —
        // materialize 失败 (identity/binding/runtime address/设备消失) 必须回滚,
        // Starting 相位绝不遗留 (RUNTIME_LIFECYCLE_SEQUENCE §2 零孤儿)。
        let plans = match crate::pipeline::materialize(
            &intent,
            &self.devices,
            mode,
            &self.authorizations,
            self.registry.as_ref(),
        ) {
            Ok(p) => p,
            Err(e) => {
                let reason = format!("materialize: {e}");
                self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
                return Err(e.into());
            }
        };
        // P1a: 物化输出回填会话（运行时可见性 = **物化事实**而非声明——kind=hls/rtmp 但
        // 目标 env 缺失的 fail-soft 降级在这里自然体现为 outputs 空, 绝不虚报）。
        {
            let materialized: Vec<String> = plans
                .iter()
                .flat_map(|p| p.outputs.iter().map(|o| o.kind.as_str().to_string()))
                .collect();
            if let Some(inner) = self.sessions.lock().unwrap().get_mut(id) {
                inner.session.outputs = materialized;
            }
        }
        let plan = match plans.first() {
            Some(p) => p,
            None => {
                let reason = "materialize 产出空计划".to_string();
                self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
                return Err(SessionError::InvalidTransition(reason));
            }
        };
        // W1 audit: output targets are exclusive session resources. Claim them
        // before any backend action; a second session targeting the same HLS
        // directory / RTMP URL would overwrite playlists/segments and poison
        // segment evidence. Claims are released only after confirmed stop.
        let output_claims = match self.claim_output_targets(id, &plans) {
            Ok(claims) => claims,
            Err(e) => {
                let reason = format!("output target: {e}");
                self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
                return Err(e);
            }
        };
        {
            let mut guard = self.sessions.lock().unwrap();
            if let Some(inner) = guard.get_mut(id) {
                inner.output_claims = output_claims;
            }
        }
        self.emit(RuntimeEvent::SourceMaterialized {
            device_id: intent
                .devices
                .first()
                .and_then(|d| Uuid::parse_str(&d.device_id).ok())
                .unwrap_or(Uuid::nil()),
            // RF-SRC-RTMP-02 TG-5 (plan D9): identity hash input is the
            // endpoint-free rendering — the derived `Debug` of a Network
            // plan would put endpoint text into the hash (endpoint-dependent
            // identity leakage).
            pipeline: Uuid::new_v5(&Uuid::nil(), plan.redacted_debug().as_bytes()),
        });

        // 步 2 (Alpha-1 / D10 激活): Backend.instantiate **全部** plans（逐个; 多输入会话
        // 不再只物化首计划）。任一失败 → journal 逆序回滚: 已建句柄全 stop +
        // lease/reservation 归还 (零孤儿延续)。
        let mut inputs: Vec<SessionInput> = Vec::with_capacity(plans.len());
        for plan in &plans {
            match backend.instantiate(plan) {
                Ok(h) => {
                    journal.push(CompletedStep::Instantiated(h));
                    let source_ref = match &plan.source {
                        SourcePlan::Device { device_id, .. } => SourceRef::Device(
                            Uuid::parse_str(device_id).unwrap_or_else(|_| Uuid::nil()),
                        ),
                        SourcePlan::Network { source_id, .. } => SourceRef::Network(*source_id),
                        SourcePlan::SelfTest => SourceRef::SelfTest,
                    };
                    let device_id = match source_ref {
                        SourceRef::Device(device_id) => device_id,
                        SourceRef::Network(_) | SourceRef::SelfTest => Uuid::nil(),
                    };
                    inputs.push(SessionInput {
                        source_ref,
                        device_id,
                        handle: h,
                    });
                }
                Err(e) => {
                    let reason = format!("backend.instantiate: {e}");
                    self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
                    return Err(e.into());
                }
            }
        }
        let handle = inputs
            .first()
            .map(|i| i.handle)
            .expect("plans 非空已保证 inputs 非空");

        // 步 3: Allocate (Reserved → Allocated)。journal 只在首个 claim **成功**后
        // 记录 AllocationAcquired；若后续 claim 失败，holder 级 release_allocation
        // 覆盖此前全部成功子集（P0-1 Allocated orphan 防护）。
        let mut allocation_recorded = false;
        let alloc_result: Result<(), crate::resource::ResourceStateError> = (|| {
            let claims: Vec<Uuid> = self
                .sessions
                .lock()
                .unwrap()
                .get(id)
                .map(|i| {
                    i.session
                        .resource_claims
                        .iter()
                        .map(|c| c.resource_id)
                        .collect()
                })
                .unwrap_or_default();
            for rid in claims {
                self.resources.allocate_for(&rid, holder)?;
                if !allocation_recorded {
                    journal.push(CompletedStep::AllocationAcquired);
                    allocation_recorded = true;
                }
                // claim 相位同步 (会话侧视图)。
                let mut guard = self.sessions.lock().unwrap();
                if let Some(inner) = guard.get_mut(id) {
                    for c in inner.session.resource_claims.iter_mut() {
                        if c.resource_id == rid {
                            c.phase = ClaimPhase::Allocated;
                        }
                    }
                }
                self.emit(RuntimeEvent::ResourceAllocated { resource_id: rid });
            }
            Ok(())
        })();
        if let Err(e) = alloc_result {
            // Alpha-1 (review Critical#1): 已建句柄**全部**逆序 stop——allocate 失败与
            // 实例化/启动失败同属零孤儿不变量（单停首句柄会泄漏 1..N-1 管线
            // + bus-watch GLib 线程; review 实证抓出）。
            let reason = format!("allocate: {e}");
            self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
            return Err(e.into());
        }

        // W2-LIFECYCLE-01: cancellation may have arrived during materialize/
        // instantiate/allocate. Do not start any process after stop intent.
        if self.start_cancel_requested(id) {
            self.rollback_canceled_start(
                id,
                &holder,
                &backend,
                &journal,
                "start canceled before backend.start",
            )?;
            return Err(SessionError::StartCancelled);
        }

        // 步 4 (Alpha-1): Backend.start **全部**句柄, run on a worker so a hung
        // backend cannot hold the command surface forever. The worker owns no
        // session state; it only returns the backend result. A timed-out result
        // is fenced by generation and cleaned by tick/stop.
        let start_handles: Vec<PipelineHandle> = inputs.iter().map(|i| i.handle).collect();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let start_backend = Arc::clone(&backend);
        let worker = std::thread::Builder::new()
            .name("vbmf-session-start".into())
            .spawn(move || {
                let mut result = Ok(());
                for handle in &start_handles {
                    if let Err(e) = start_backend.start(handle) {
                        result = Err(e);
                        break;
                    }
                }
                let _ = tx.send(result);
            });
        if let Err(e) = worker {
            let reason = format!("backend.start worker spawn: {e}");
            self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
            return Err(SessionError::BackendUnavailable(reason));
        }

        let backend_result = match rx.recv_timeout(self.tuning.start_timeout) {
            Ok(result) => {
                self.pending_starts.lock().unwrap().remove(id);
                result
            }
            Err(RecvTimeoutError::Timeout) => {
                let timed_out = {
                    let mut guard = self.sessions.lock().unwrap();
                    match guard.get_mut(id) {
                        Some(inner) if inner.session.phase == SessionPhase::Starting => {
                            inner.start_cancel_requested = true;
                            inner.session.health.last_error = Some(format!(
                                "start exceeded bounded wait {:?}; cancellation requested",
                                self.tuning.start_timeout
                            ));
                            true
                        }
                        _ => false,
                    }
                };
                if !timed_out {
                    // Only this thread publishes Running, so a non-Starting
                    // phase here means the session was removed concurrently.
                    let reason = "会话在 start 超时前消失".to_string();
                    self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
                    return Err(SessionError::UnknownSession(*id));
                }
                self.pending_starts.lock().unwrap().insert(
                    *id,
                    PendingStart {
                        generation,
                        journal: journal.clone(),
                        receiver: rx,
                        abandoned: true,
                    },
                );
                // Immediate drain closes the common race where the backend
                // result is already queued; otherwise tick/stop completes it.
                self.drain_abandoned_starts();
                return Err(SessionError::StartTimedOut(format!(
                    "{:?}",
                    self.tuning.start_timeout
                )));
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.pending_starts.lock().unwrap().remove(id);
                Err(crate::pipeline::PipelineError::StartFailed(
                    "backend.start worker exited without a result".into(),
                ))
            }
        };

        if let Err(e) = backend_result {
            let reason = format!("backend.start: {e}");
            self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
            return Err(e.into());
        }

        // Cancellation may have won while backend.start was running.
        if self.start_cancel_requested(id) {
            self.rollback_canceled_start(
                id,
                &holder,
                &backend,
                &journal,
                "start canceled before Running",
            )?;
            return Err(SessionError::StartCancelled);
        }

        // Install handles while still Starting: stop() can observe them, but
        // start_in_flight keeps destructive teardown serialized until Running
        // is published (or the cancellation rollback runs).
        {
            let mut guard = self.sessions.lock().unwrap();
            let Some(inner) = guard.get_mut(id) else {
                drop(guard);
                let reason = "会话在 start 完成前消失".to_string();
                self.rollback_start_journal(id, &holder, &backend, &journal, &reason)?;
                return Err(SessionError::UnknownSession(*id));
            };
            if inner.start_cancel_requested {
                drop(guard);
                self.rollback_canceled_start(
                    id,
                    &holder,
                    &backend,
                    &journal,
                    "start canceled before handle install",
                )?;
                return Err(SessionError::StartCancelled);
            }
            inner.session.pipeline = Some(handle);
            inner.session.inputs = inputs;
            inner.session.health.last_ok_at = Some(Self::now_ms() as i64);
        }

        // 2026-12-10 (P0-3 生产监督接线): 管线已 start、相位仍 Starting——
        // 组合根注入工厂时在此创建监督体并绑定 stop hook；工厂失败 = start
        // 失败（绝不发布“管线在跑、无人监督”的 Running；沿用同一逆序回滚）。
        let factory = self.supervision_factory.lock().unwrap().clone();
        let supervision = match factory {
            Some(factory) => {
                let Some(snapshot) = self.status(id) else {
                    let reason = "会话在 supervision spawn 前消失".to_string();
                    return match self
                        .rollback_start_journal(id, &holder, &backend, &journal, &reason)
                    {
                        Ok(()) => Err(SessionError::UnknownSession(*id)),
                        Err(rollback) => Err(rollback),
                    };
                };
                match factory.spawn(&snapshot, &self.resources) {
                    Ok(hook) => hook,
                    Err(reason) => {
                        let reason = format!("supervision spawn: {reason}");
                        return match self
                            .rollback_start_journal(id, &holder, &backend, &journal, &reason)
                        {
                            Ok(()) => Err(SessionError::BackendUnavailable(reason)),
                            Err(rollback) => Err(rollback),
                        };
                    }
                }
            }
            None => None,
        };
        if let Some(hook) = &supervision {
            self.stop_hooks.lock().unwrap().insert(*id, hook.clone());
        }

        // Atomic cancel-vs-Running decision: stop() sets the flag under the
        // same sessions lock, so either cancellation wins (rollback) or the
        // Running publish wins (a later stop follows the normal path).
        let published = {
            let mut guard = self.sessions.lock().unwrap();
            let Some(inner) = guard.get_mut(id) else {
                drop(guard);
                if let Some(hook) = &supervision {
                    let _ = hook.on_session_stopping(id);
                }
                self.stop_hooks.lock().unwrap().remove(id);
                let reason = "会话在 publish Running 前消失".to_string();
                return match self.rollback_start_journal(id, &holder, &backend, &journal, &reason) {
                    Ok(()) => Err(SessionError::UnknownSession(*id)),
                    Err(rollback) => Err(rollback),
                };
            };
            if inner.start_cancel_requested {
                false
            } else {
                let from = inner.session.phase;
                if from != SessionPhase::Starting || !from.can_transition_to(SessionPhase::Running)
                {
                    drop(guard);
                    if let Some(hook) = &supervision {
                        let _ = hook.on_session_stopping(id);
                    }
                    self.stop_hooks.lock().unwrap().remove(id);
                    let reason = format!("publish running: 非法相位 {from:?}");
                    return match self
                        .rollback_start_journal(id, &holder, &backend, &journal, &reason)
                    {
                        Ok(()) => Err(SessionError::InvalidTransition(reason)),
                        Err(rollback) => Err(rollback),
                    };
                }
                inner.session.phase = SessionPhase::Running;
                inner.start_in_flight = false;
                true
            }
        };
        if !published {
            if let Some(hook) = &supervision {
                let _ = hook.on_session_stopping(id);
            }
            self.stop_hooks.lock().unwrap().remove(id);
            self.rollback_canceled_start(
                id,
                &holder,
                &backend,
                &journal,
                "start canceled before publish",
            )?;
            return Err(SessionError::StartCancelled);
        }
        self.emit(RuntimeEvent::SessionStateChanged {
            session_id: id.0,
            from: "starting".into(),
            to: "running".into(),
        });
        {
            let mut guard = self.sessions.lock().unwrap();
            let Some(inner) = guard.get_mut(id) else {
                return Err(SessionError::UnknownSession(*id));
            };
            Self::transition_state(&mut inner.session.state, SessionState::Running)?;
        }
        Ok(())
    }

    /// W2-LIFECYCLE-01: finish timed-out starts whose backend result has arrived.
    /// Runs from tick() and stop(); it never initiates teardown while
    /// `backend.start` is still in flight (the receiver has no result then).
    fn drain_abandoned_starts(&self) {
        let mut ready: Vec<(
            SessionId,
            PendingStart,
            Option<crate::pipeline::PipelineError>,
        )> = Vec::new();
        {
            let mut waits = self.pending_starts.lock().unwrap();
            let ids: Vec<SessionId> = waits
                .iter()
                .filter(|(_, wait)| wait.abandoned)
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                let Some(wait) = waits.get(&id) else {
                    continue;
                };
                match wait.receiver.try_recv() {
                    Ok(result) => {
                        let wait = waits.remove(&id).expect("entry checked above");
                        ready.push((id, wait, result.err()));
                    }
                    Err(TryRecvError::Disconnected) => {
                        let wait = waits.remove(&id).expect("entry checked above");
                        ready.push((
                            id,
                            wait,
                            Some(crate::pipeline::PipelineError::StartFailed(
                                "backend.start worker exited without a result".into(),
                            )),
                        ));
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        for (id, wait, result) in ready {
            let state = {
                let guard = self.sessions.lock().unwrap();
                guard.get(&id).map(|inner| {
                    (
                        inner.session.phase,
                        inner.start_generation,
                        inner.start_cancel_requested,
                        inner.holder,
                    )
                })
            };
            let Some((phase, generation, canceled, holder)) = state else {
                continue;
            };
            if phase != SessionPhase::Starting || generation != wait.generation || !canceled {
                tracing::warn!(
                    session = %id.0,
                    ?phase,
                    generation,
                    wait_generation = wait.generation,
                    canceled,
                    "timed-out start result ignored (phase/generation/cancel fence)"
                );
                continue;
            }
            let reason = match result {
                Some(e) => format!("timed-out start completed with error: {e}"),
                None => "start exceeded bounded wait; late success canceled".to_string(),
            };
            if let Err(e) =
                self.rollback_canceled_start(&id, &holder, &self.backend, &wait.journal, &reason)
            {
                tracing::error!(
                    session = %id.0,
                    error = %e,
                    "timed-out start teardown not confirmed; resources remain held for stop retry"
                );
            }
        }
    }

    fn start_cancel_requested(&self, id: &SessionId) -> bool {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|inner| inner.start_cancel_requested)
    }

    /// 停止会话: Backend.stop → release allocation → release lease → release reservation
    /// → Releasing→Released (精确逆序)。double-stop 返回 InvalidTransition (close 幂等)。
    pub fn stop(&self, id: &SessionId) -> Result<(), SessionError> {
        let (handles, holder, from_phase, retry, run_hooks) = {
            let mut guard = self.sessions.lock().unwrap();
            let inner = guard.get_mut(id).ok_or(SessionError::UnknownSession(*id))?;
            let from = inner.session.phase;
            // W2-LIFECYCLE-01: Starting accepts a stop/cancel intent, but the
            // backend call may still produce a live process. Record intent,
            // wait a bounded time for the start to settle, and never release
            // resources before confirmed teardown.
            if from == SessionPhase::Starting {
                let already_requested = inner.start_cancel_requested;
                inner.start_cancel_requested = true;
                inner.session.health.last_error = Some(
                    "stop requested while starting; awaiting confirmed backend.start settlement"
                        .into(),
                );
                drop(guard);
                if !already_requested {
                    tracing::warn!(
                        session = %id.0,
                        wait = ?self.tuning.start_cancel_wait,
                        "stop requested during Starting; cancellation recorded (not yet stopped)"
                    );
                }
                let deadline = Instant::now() + self.tuning.start_cancel_wait;
                loop {
                    // Complete a timed-out/late start if its result is ready.
                    self.drain_abandoned_starts();
                    let phase = self
                        .sessions
                        .lock()
                        .unwrap()
                        .get(id)
                        .map(|inner| inner.session.phase);
                    match phase {
                        Some(SessionPhase::Released)
                        | Some(SessionPhase::StartFailed)
                        | Some(SessionPhase::Terminated)
                        | Some(SessionPhase::ProvisioningFailed)
                        | Some(SessionPhase::BindingFailed) => return Ok(()),
                        Some(SessionPhase::Running)
                        | Some(SessionPhase::Stopping)
                        | Some(SessionPhase::Degraded) => return self.stop(id),
                        Some(SessionPhase::Starting) => {
                            if Instant::now() >= deadline {
                                return Err(SessionError::StopPending);
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Some(_) => return Err(SessionError::StopPending),
                        None => return Err(SessionError::UnknownSession(*id)),
                    }
                }
            }
            if from == SessionPhase::Released {
                return Err(SessionError::InvalidTransition(format!(
                    "stop 需要活动相位, 实际 {from:?} (double-stop 防护)"
                )));
            }
            let retry = from == SessionPhase::Stopping;
            if retry {
                // P1-2: 上一次 backend.stop 未确认进程死亡 → 资源保持占用
                // (fail-closed)，允许显式重试；但并发 stop 仍在途时必须拒绝，
                // 否则两条释放链会同时推进。
                if inner.stop_in_flight {
                    return Err(SessionError::InvalidTransition(
                        "stop 已在进行中 (并发 stop 防护)".into(),
                    ));
                }
            } else if !from.can_transition_to(SessionPhase::Stopping) {
                // 与 set_phase 同语义：非法迁移经 SessionFailed 上报后拒绝（锁外 emit）。
                let reason = format!("非法相位迁移 {from:?} → Stopping");
                drop(guard);
                self.emit(RuntimeEvent::SessionFailed {
                    session_id: id.0,
                    reason: format!("{reason} (白名单拒绝)"),
                });
                return Err(SessionError::InvalidTransition(reason));
            } else {
                // 2026-12-10 复核（phase TOCTOU / 双 released）：检查与 Stopping
                // 迁移必须在同一临界区完成——两个并发 stop 都能通过检查会重复
                // 执行整条释放链并各发一次 released 事件。
                inner.session.phase = SessionPhase::Stopping;
            }
            inner.stop_in_flight = true;
            let run_hooks = !inner.stop_hooks_ran;
            // Alpha-1: 全句柄逆序停止（多输入句柄表; 兼容回退单 pipeline 字段）。
            // P1-2 重试: 只停尚未确认死亡的句柄。
            let stopped = &inner.stopped_inputs;
            let mut hs: Vec<PipelineHandle> = inner
                .session
                .inputs
                .iter()
                .map(|i| i.handle)
                .filter(|h| !stopped.contains(h))
                .collect();
            // Start-rollback fail-closed leaves unconfirmed handles here; the
            // session is in Stopping with resources still held, so a retry
            // must include them even though `session.inputs` was cleared.
            for h in &inner.pending_stop_inputs {
                if !stopped.contains(h) && !hs.contains(h) {
                    hs.push(*h);
                }
            }
            if hs.is_empty() {
                if let Some(h) = inner.session.pipeline {
                    if !stopped.contains(&h) {
                        hs.push(h);
                    }
                }
            }
            (hs, inner.holder, from, retry, run_hooks)
        };
        // 与 set_phase 的发射语义保持一致（Stopping 迁移已在上方原子完成；
        // fail-closed 重试不重复发相位事件）。
        if !retry {
            self.emit(RuntimeEvent::SessionStateChanged {
                session_id: id.0,
                from: format!("{from_phase:?}").to_lowercase(),
                to: "stopping".into(),
            });
        }

        // A2-8-02-E: 停止序首步——**本 Session** 的执行资源经抽象 hook 收尾
        // （Program Stop→Tap Detach **先于** Input Stop; SessionManager 不
        // 理解 hook 背后的资源形态）。**Session-scoped 关联表**（第八轮
        // P0: 只调用本 Session 注册的 hook——他 Session 的 program 资源
        // 不受牵连）。hook 失败只记录, 绝不截断后续停止/释放链。
        // P1-2: hook 只执行一次（fail-closed 重试不再重复调用）。
        if run_hooks {
            {
                let hook = self.stop_hooks.lock().unwrap().get(id).cloned();
                if let Some(hook) = hook {
                    if let Err(e) = hook.on_session_stopping(id) {
                        tracing::warn!(
                            session = %id.0,
                            error = %e,
                            "stop hook 失败; 仍继续输入停止与资源释放（不截断停止链）"
                        );
                    }
                }
            }
            if let Some(inner) = self.sessions.lock().unwrap().get_mut(id) {
                inner.stop_hooks_ran = true;
            }
        }

        // 逆序 1: Backend.stop。**P1-2 fail-closed**: 只有 backend 确认
        // 进程/设备死亡，才允许释放 Session 层资源。任一失败 ⇒ 保持
        // Stopping + allocation/lease/reservation，等下一次 stop() 重试
        // （绝不在旧进程可能仍拉流时放行下一次 Start —— 双采）。
        let mut failures: Vec<(PipelineHandle, crate::pipeline::PipelineError)> = Vec::new();
        let mut confirmed: Vec<PipelineHandle> = Vec::new();
        for h in handles.iter().rev() {
            match self.backend.stop(h) {
                Ok(()) => confirmed.push(*h),
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        "backend.stop 未确认进程/设备死亡; 资源保持占用 (fail-closed)"
                    );
                    failures.push((*h, e));
                }
            }
        }
        {
            let mut guard = self.sessions.lock().unwrap();
            if let Some(inner) = guard.get_mut(id) {
                for h in confirmed {
                    if !inner.stopped_inputs.contains(&h) {
                        inner.stopped_inputs.push(h);
                    }
                }
                if let Some((_, e)) = failures.first() {
                    inner.session.health.last_error = Some(format!("backend.stop: {e}"));
                }
            }
        }

        if !failures.is_empty() {
            // fail-closed 收尾：不释放 allocation/lease/reservation、不迁移
            // Released、不清 inputs；保持 Stopping，并允许后续 stop() 重试。
            if let Some(inner) = self.sessions.lock().unwrap().get_mut(id) {
                inner.stop_in_flight = false;
            }
            let detail = failures
                .iter()
                .map(|(h, e)| format!("{h:?}: {e}"))
                .collect::<Vec<_>>()
                .join("; ");
            self.emit(RuntimeEvent::SessionFailed {
                session_id: id.0,
                reason: format!(
                    "backend.stop 未确认 {} 个句柄死亡; allocation/lease/reservation 保持占用 (fail-closed, 可重试 stop): {detail}",
                    failures.len()
                ),
            });
            return Err(SessionError::Pipeline(failures.remove(0).1));
        }

        // 逆序 2: release allocation（全部句柄确认死亡后才执行）。
        self.resources.release_allocation(holder);
        // 逆序 3+4: lease + reservation 兜底。
        self.rollback_lease_and_reservation(id, &holder);

        // P0-2: 粗态两步经白名单守卫 (Running/Reserved → Releasing → Released)。
        {
            let mut guard = self.sessions.lock().unwrap();
            let inner = guard.get_mut(id).expect("session registered");
            inner.session.pipeline = None;
            // Alpha-1: 句柄表同步清空（released 投影诚实——无活动输入）。
            inner.session.inputs = Vec::new();
            inner.stopped_inputs.clear();
            inner.pending_stop_inputs.clear();
            if let Err(e) =
                Self::transition_state(&mut inner.session.state, SessionState::Releasing)
            {
                inner.stop_in_flight = false;
                return Err(e);
            }
        }
        if let Err(e) = self.set_phase(id, SessionPhase::Released) {
            if let Some(inner) = self.sessions.lock().unwrap().get_mut(id) {
                inner.stop_in_flight = false;
            }
            return Err(e);
        }
        // Backend death is confirmed: the output target is free again.
        self.release_output_claims(id);
        {
            let mut guard = self.sessions.lock().unwrap();
            // 2026-12-10 复核（stop/close 竞态）：set_phase 放锁后并发 close 可移除
            // 已 Released 的会话；此处不得 expect panic（会让工作线程崩溃+锁中毒）。
            // 相位终态已达成，粗态迁移对已移除会话无观察面——幂等跳过。
            if let Some(inner) = guard.get_mut(id) {
                Self::transition_state(&mut inner.session.state, SessionState::Released)?;
                inner.stop_in_flight = false;
            }
        }
        // `set_phase(Stopping → Released)` emitted the single Released event;
        // the old manual `running → released` emit double-decremented
        // active_sessions (2026-12-10 audit).
        // A2-8-02-E（第八轮 E-5）: 停止完成——先通知 hook（健康态只在此刻
        // 发布，失败停止绝不谎报 Ready），再移除 hook 条目。
        {
            let hook = self.stop_hooks.lock().unwrap().get(id).cloned();
            if let Some(hook) = hook {
                if let Err(e) = hook.on_session_stopped(id) {
                    tracing::warn!(
                        session = %id.0,
                        error = %e,
                        "stop hook on_session_stopped 失败; health may lag but stop result is released"
                    );
                }
            }
        }
        self.stop_hooks.lock().unwrap().remove(id);
        Ok(())
    }

    /// 关闭并移除会话。**P0-3**: 仅接受终态 (Released/Terminated/失败终态) —
    /// Running/其他活动相位必须先 `stop`, 绝不允许 close 绕过 pipeline 停止
    /// 造成 runtime orphan pipeline。终态移除时兜底回收 allocation/租约/预留 (零孤儿)。
    pub fn close(&self, id: &SessionId) -> Result<(), SessionError> {
        let (phase, _snapshot) = {
            let guard = self.sessions.lock().unwrap();
            let inner = guard.get(id).ok_or(SessionError::UnknownSession(*id))?;
            (inner.session.phase, inner.clone())
        };
        match phase {
            SessionPhase::Released
            | SessionPhase::Terminated
            | SessionPhase::ProvisioningFailed
            | SessionPhase::BindingFailed
            | SessionPhase::StartFailed => {}
            _ => {
                return Err(SessionError::InvalidTransition(format!(
                    "close 仅接受 Released/Terminated/失败终态, 实际 {phase:?} (活动会话请先 stop, 防 pipeline 孤儿)"
                )))
            }
        }
        // Terminal close (Terminated/ProvisioningFailed/BindingFailed/StartFailed)
        // must decrement the health fold exactly once. Released sessions already
        // emitted it via set_phase; the per-session flag makes this idempotent.
        self.emit_released_projection_once(id);
        self.release_output_claims(id);
        if let Some(inner) = self.sessions.lock().unwrap().remove(id) {
            // 兜底零孤儿 (终态正常已释放; 防御性回收)。
            self.resources.release_allocation(inner.holder);
            self.resources.abort_reservations_of(inner.holder);
            for l in &inner.session.leases {
                let _ = self.leases.release(l);
            }
            for l in &inner.session.runtime_leases {
                let _ = self.leases.release_key(l);
            }
        }
        // A2-8-02-E E-6（第九轮终裁）: close 是独立终态路径（Released 之外
        // 还有 Terminated/ProvisioningFailed/BindingFailed/StartFailed）——
        // 本 Session 的 stop hook 条目必须不存在（防异常终态下 Runtime
        // 引用残留; 正常 stop 路径已在 Released 后移除, 此行为兜底不变量:
        // **任何 close(id) ⇒ hook 条目不存在**）。
        self.stop_hooks.lock().unwrap().remove(id);
        Ok(())
    }

    /// 会话快照。
    pub fn status(&self, id: &SessionId) -> Option<MediaSession> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .map(|i| i.session.clone())
    }

    /// **P0.7C Foundation: 第一条 Canonical→Runtime 生产聚合边**——从 SessionManager
    /// 持有的运行事实 (devices/bindings/registry/resources/sessions) 装配
    /// `CanonicalRuntimeState`（组合 canonical descriptor, 绝不平铺; 见 runtime_state.rs）。
    pub fn runtime_state(&self) -> crate::runtime_state::CanonicalRuntimeState {
        // D14: 先取序号（观测开始锚点）, 再采集各源 —— swept, start-ordered（Design Doc §4.1）。
        // Relaxed 充分: fetch_add 原子读改写在任何 ordering 下不重号不空洞（Design Doc §3.2）。
        let rev = self
            .observation_revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let resources = self.resources.with_inner(|r| r.clone());
        let registry = self.registry.clone().unwrap_or_default();
        let sessions = self.list();
        crate::runtime_state::CanonicalRuntimeState::assemble(
            &self.devices,
            &registry,
            &resources,
            &self.authorizations,
            &sessions,
            &crate::runtime_state::SnapshotObservation {
                revision: rev,
                lineage: self.observation_lineage,
                observed_at_ms: Self::now_ms(),
            },
        )
    }

    /// 全部会话快照。
    pub fn list(&self) -> Vec<MediaSession> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .map(|i| i.session.clone())
            .collect()
    }

    /// 周期维护 (health 端点/watchdog tick 借用驱动; 无后台线程):
    /// (a) per-claim Reservation TTL 到期 → Registry Expire + Session crash-cleanup；
    /// (b) lease 续期 (剩余 < renew_window → renew); (c) 过期租约清扫 (leases.health())。
    pub fn tick(&self) {
        // W2-LIFECYCLE-01: finish timed-out starts whose backend result has
        // arrived. Cleanup goes through the same confirmed-teardown rollback as
        // any other start failure; tick never invents a second lifecycle owner.
        self.drain_abandoned_starts();
        let now = Self::now_ms();

        // Active-phase holders are excluded from reservation expiry: a slow
        // start or in-flight stop still owns its device/output claims. The race
        // with start's own renew is closed inside start() (renew before
        // Starting); this snapshot closes the slow-start side.
        let active_holders: HashSet<Uuid> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|i| {
                matches!(
                    i.session.phase,
                    SessionPhase::Binding
                        | SessionPhase::Starting
                        | SessionPhase::Running
                        | SessionPhase::Stopping
                        | SessionPhase::Degraded
                        | SessionPhase::Recovery
                )
            })
            .map(|i| i.holder)
            .collect();

        // (a) Resource Registry 是 Reservation TTL truth owner。先全局扫描各 claim 自己的
        // expires_at，再按 holder 收敛 Session；任一 claim 到期都会 Abort 同 holder
        // 其余 Reserved claims，避免多资源 Session 留下半套预留。
        let expired = self.resources.expire_due_excluding(now, &active_holders);
        let mut expired_by_holder: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for item in expired {
            expired_by_holder
                .entry(item.holder)
                .or_default()
                .push(item.resource_id);
        }
        for (holder, expired_ids) in expired_by_holder {
            // 余下未到期 Reserved claims 属同一 Session transaction，统一 Abort。
            let _ = self.resources.abort_reservations_of(holder);
            for rid in &expired_ids {
                self.events
                    .emit(RuntimeEvent::ResourceReservationExpired { resource_id: *rid });
            }

            let sid = self
                .sessions
                .lock()
                .unwrap()
                .values()
                .find(|i| i.holder == holder)
                .map(|i| i.session.session_id);
            let Some(sid) = sid else {
                continue;
            };
            let phase = self
                .sessions
                .lock()
                .unwrap()
                .get(&sid)
                .map(|i| i.session.phase);
            if !matches!(
                phase,
                Some(SessionPhase::Provisioning | SessionPhase::Binding | SessionPhase::Leased)
            ) {
                continue;
            }

            let (leases, runtime_leases) = self
                .sessions
                .lock()
                .unwrap()
                .get(&sid)
                .map(|i| (i.session.leases.clone(), i.session.runtime_leases.clone()))
                .unwrap_or_default();
            for l in &leases {
                let _ = self.leases.release(l);
            }
            for l in &runtime_leases {
                let _ = self.leases.release_key(l);
            }
            {
                let mut guard = self.sessions.lock().unwrap();
                if let Some(inner) = guard.get_mut(&sid) {
                    inner.session.leases.clear();
                    inner.session.runtime_leases.clear();
                }
            }
            let _ = self.set_phase(&sid, SessionPhase::Terminated);
            self.emit(RuntimeEvent::SessionFailed {
                session_id: sid.0,
                reason: format!(
                    "reservation claim TTL expired (crash-cleanup): {:?}",
                    expired_ids
                ),
            });
            // Terminal cleanup must decrement the health fold exactly once.
            self.emit_released_projection_once(&sid);
        }

        let holders: Vec<(SessionId, Uuid, SessionPhase)> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|i| (i.session.session_id, i.holder, i.session.phase))
            .collect();
        for (sid, _holder, phase) in holders {
            // (a) 续期: 锁内判定窗口, 锁外 renew, 成功后回写会话副本 (快照与租约表一致)。
            // 2026-12-10 复核：Starting/Stopping 也必须在册。start 可合法超过 TTL
            // （GStreamer device 争用/状态切换），stop 可能在 hook/backend.stop 上
            // 阻塞；这两个窗口都不续租 = tick 停顿或慢启动时租约先过期，另一端
            // acquire 成功后与仍在运行的管线双采。租约只在 Released 前有效。
            if matches!(
                phase,
                SessionPhase::Leased
                    | SessionPhase::Binding
                    | SessionPhase::Starting
                    | SessionPhase::Running
                    | SessionPhase::Stopping
            ) {
                // P0-1: 多设备会话 — 逐台租约判定续期窗口并回写会话副本。
                let targets: Vec<(Uuid, String)> = self
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&sid)
                    .map(|inner| {
                        inner
                            .session
                            .leases
                            .iter()
                            .filter_map(|l| {
                                let remaining = l
                                    .acquired_at
                                    .timestamp_millis()
                                    .checked_add_unsigned(l.ttl.as_millis() as u64)
                                    .unwrap_or(i64::MAX)
                                    - Self::now_ms() as i64;
                                (remaining < self.tuning.lease_renew_window.as_millis() as i64)
                                    .then(|| (l.device_id, l.owner.clone()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                for (device_id, owner) in targets {
                    if let Ok(updated) =
                        self.leases
                            .renew(&device_id, &owner, self.tuning.default_lease_ttl)
                    {
                        let mut guard = self.sessions.lock().unwrap();
                        if let Some(inner) = guard.get_mut(&sid) {
                            if let Some(l) = inner
                                .session
                                .leases
                                .iter_mut()
                                .find(|l| l.device_id == device_id)
                            {
                                *l = updated;
                            }
                        }
                    }
                }

                // Network sources use the same watchdog cadence, but renew
                // through the typed key API so Device and Network ownership
                // cannot be conflated.
                let network_targets: Vec<(LeaseKey, String)> = self
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&sid)
                    .map(|inner| {
                        inner
                            .session
                            .runtime_leases
                            .iter()
                            .filter_map(|lease| {
                                let remaining = lease
                                    .acquired_at
                                    .timestamp_millis()
                                    .checked_add_unsigned(lease.ttl.as_millis() as u64)
                                    .unwrap_or(i64::MAX)
                                    - Self::now_ms() as i64;
                                (remaining < self.tuning.lease_renew_window.as_millis() as i64)
                                    .then(|| (lease.key, lease.owner.clone()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                for (key, owner) in network_targets {
                    if let Ok(updated) =
                        self.leases
                            .renew_key(&key, &owner, self.tuning.default_lease_ttl)
                    {
                        let mut guard = self.sessions.lock().unwrap();
                        if let Some(inner) = guard.get_mut(&sid) {
                            if let Some(lease) = inner
                                .session
                                .runtime_leases
                                .iter_mut()
                                .find(|lease| lease.key == key)
                            {
                                *lease = updated;
                            }
                        }
                    }
                }
            }
        }
        // (c) 过期租约清扫：放在续期之后。续期先复活活跃会话（Leased/Binding/
        // Running）的租约，再清扫无人认领的过期租约——避免「先扫地→续期找不到」
        // → 活跃会话丢租约 → 他人 acquire 同设备 → 双采（P0-2 / 2026-12-09 复核）。
        let _ = self.leases.health();
    }

    // ── 内部工具 ────────────────────────────────────────────────────────────────

    fn run_preflight(
        &self,
        intent: &GraphRuntimeIntent,
        claims: &[AcquisitionRequest],
    ) -> PreflightReport {
        let empty: HashMap<Uuid, BindingAuthorization> = HashMap::new();
        let authorizations: &HashMap<Uuid, BindingAuthorization> = if self.authorizations.is_empty()
        {
            &empty
        } else {
            &self.authorizations
        };
        let caps: Vec<crate::contracts::provider::CapabilityReport> = Vec::new();
        // 判定输入取资源表快照 (judge-only; ResourceRegistry: Clone, 规模为端口数级)。
        let snapshot = self.resources.with_inner(|r| r.clone());
        let inputs = PreflightInputs {
            intent,
            devices: &self.devices,
            resources: &snapshot,
            claims,
            leases: self.leases.as_ref(),
            authorizations,
            network_binding: self.network_binding.as_deref(),
            require_authorization: matches!(self.mode, MaterializeMode::Production),
            capabilities: &caps,
            registry: self.registry.as_ref(),
        };
        crate::preflight::run(&inputs)
    }

    /// 相位迁移 (**P0-2 强制白名单**): 非法迁移拒绝并 Critical 上报, 绝不静默写入。
    fn set_phase(&self, id: &SessionId, to: SessionPhase) -> Result<(), SessionError> {
        let mut guard = self.sessions.lock().unwrap();
        let Some(inner) = guard.get_mut(id) else {
            return Err(SessionError::UnknownSession(*id));
        };
        let from = inner.session.phase;
        if from == to {
            return Ok(());
        }
        // Health release accounting is per-session idempotent: stop(), close()
        // and terminal-failure projections may race/overlap; the reducer must
        // see exactly one `released` per created session.
        if to == SessionPhase::Released && inner.released_emitted {
            return Ok(());
        }
        if !from.can_transition_to(to) {
            drop(guard);
            self.emit(RuntimeEvent::SessionFailed {
                session_id: id.0,
                reason: format!("非法相位迁移 {from:?} → {to:?} (白名单拒绝)"),
            });
            return Err(SessionError::InvalidTransition(format!(
                "非法相位迁移 {from:?} → {to:?}"
            )));
        }
        if to == SessionPhase::Released {
            inner.released_emitted = true;
        }
        inner.session.phase = to;
        drop(guard);
        self.emit(RuntimeEvent::SessionStateChanged {
            session_id: id.0,
            from: format!("{from:?}").to_lowercase(),
            to: format!("{to:?}").to_lowercase(),
        });
        Ok(())
    }

    /// Emit the single health-projection `released` event for terminal-failure
    /// and close paths that do not transition through `SessionPhase::Released`
    /// (StartFailed/Terminated/ProvisioningFailed/BindingFailed). The actual
    /// phase stays as-is (diagnostic truth); only the health fold is notified.
    fn emit_released_projection_once(&self, id: &SessionId) {
        let from = {
            let mut guard = self.sessions.lock().unwrap();
            let Some(inner) = guard.get_mut(id) else {
                return;
            };
            if inner.released_emitted {
                return;
            }
            inner.released_emitted = true;
            inner.session.phase
        };
        self.emit(RuntimeEvent::SessionStateChanged {
            session_id: id.0,
            from: format!("{from:?}").to_lowercase(),
            to: "released".into(),
        });
    }

    /// 粗态迁移守卫 (P0-2): 白名单外拒绝。
    fn transition_state(state: &mut SessionState, to: SessionState) -> Result<(), SessionError> {
        let from = *state;
        if from == to {
            return Ok(());
        }
        if !from.can_transition_to(to) {
            return Err(SessionError::InvalidTransition(format!(
                "非法粗态迁移 {from:?} → {to:?}"
            )));
        }
        *state = to;
        Ok(())
    }

    /// D1 (RH-LC-01): start 失败**统一**逆序回滚引擎 (单一入口, 替代原
    /// materialize/instantiate/allocate/start 各失败点的手写分段 rollback)。
    ///
    /// 冻结安全序 (RUNTIME_LIFECYCLE_SEQUENCE §2; 不得调整):
    /// 1. journal 内**全部**句柄按记录逆序 `backend.stop` (已实例化/已启动
    ///    同途) — 且**先于**任何 Session 层资源释放;
    /// 2. allocation 释放 (journal 含 AllocationAcquired 时恰一次);
    /// 3. lease + reservation 归还 (journal 含 LeasesHeld 时恰一次)。
    ///
    /// **P1-2 fail-closed（2026-12-10 审计）**: 任一 `backend.stop` 未确认
    /// 死亡 ⇒ 不释放 allocation/lease/reservation、不标 StartFailed，而是保持
    /// `Stopping` + `pending_stop_inputs`，返回 Pipeline 错误，允许 `stop()`
    /// 重试。旧实现吞掉 stop 错误后照样释放资源并标 StartFailed，会与仍存活
    /// 的子进程/管线形成双采且永无可重试路径。
    ///
    /// 收尾: 全部确认死亡后 StartFailed + SessionFailed + 一次 released 投影。
    fn rollback_start_journal(
        &self,
        id: &SessionId,
        holder: &Uuid,
        backend: &Arc<dyn MediaBackend>,
        journal: &[CompletedStep],
        reason: &str,
    ) -> Result<(), SessionError> {
        self.rollback_start_journal_with(
            id,
            holder,
            backend,
            journal,
            reason,
            StartRollback::Failed,
        )
    }

    /// Cancellation path for a start that lost the race to stop/timeout. Same
    /// confirmed-teardown ordering, but the final phase is Released.
    fn rollback_canceled_start(
        &self,
        id: &SessionId,
        holder: &Uuid,
        backend: &Arc<dyn MediaBackend>,
        journal: &[CompletedStep],
        reason: &str,
    ) -> Result<(), SessionError> {
        self.rollback_start_journal_with(
            id,
            holder,
            backend,
            journal,
            reason,
            StartRollback::Canceled,
        )
    }

    fn rollback_start_journal_with(
        &self,
        id: &SessionId,
        holder: &Uuid,
        backend: &Arc<dyn MediaBackend>,
        journal: &[CompletedStep],
        reason: &str,
        disposition: StartRollback,
    ) -> Result<(), SessionError> {
        // reverse walk: 句柄即时逆序 stop; AllocationAcquired/LeasesHeld 归入
        // 固定后段 (安全序: 句柄 teardown 全部完成前不得释放 allocation)。
        let mut allocated = false;
        let mut leases_held = false;
        let mut confirmed: Vec<PipelineHandle> = Vec::new();
        let mut failures: Vec<(PipelineHandle, PipelineError)> = Vec::new();
        for step in journal.iter().rev() {
            match step {
                CompletedStep::Instantiated(h) => match backend.stop(h) {
                    Ok(()) => confirmed.push(*h),
                    Err(e) => failures.push((*h, e)),
                },
                CompletedStep::AllocationAcquired => allocated = true,
                CompletedStep::LeasesHeld => leases_held = true,
            }
        }
        if !failures.is_empty() {
            // Keep the resource claims and let SessionManager::stop retry the
            // unconfirmed handles. Direct phase assignment is intentional:
            // stop() intentionally rejects Starting, but this is a rollback
            // unwinding a failed start (no backend.start is in flight).
            {
                let mut guard = self.sessions.lock().unwrap();
                if let Some(inner) = guard.get_mut(id) {
                    inner.session.phase = SessionPhase::Stopping;
                    inner.stop_in_flight = false;
                    inner.start_in_flight = false;
                    inner.session.pipeline = None;
                    inner.session.inputs.clear();
                    for h in &confirmed {
                        if !inner.stopped_inputs.contains(h) {
                            inner.stopped_inputs.push(*h);
                        }
                    }
                    for (h, _) in &failures {
                        if !inner.pending_stop_inputs.contains(h) {
                            inner.pending_stop_inputs.push(*h);
                        }
                    }
                    if let Some((_, e)) = failures.first() {
                        inner.session.health.last_error =
                            Some(format!("start rollback backend.stop: {e}"));
                    }
                }
            }
            let detail = failures
                .iter()
                .map(|(h, e)| format!("{h:?}: {e}"))
                .collect::<Vec<_>>()
                .join("; ");
            self.emit(RuntimeEvent::SessionFailed {
                session_id: id.0,
                reason: format!(
                    "start rollback 未确认 {} 个句柄死亡; allocation/lease/reservation 保持占用 (fail-closed, 可重试 stop): {detail}",
                    failures.len()
                ),
            });
            return Err(SessionError::Pipeline(failures.remove(0).1));
        }
        if allocated {
            self.resources.release_allocation(*holder);
        }
        if leases_held {
            self.rollback_lease_and_reservation(id, holder);
        }
        self.release_output_claims(id);
        {
            let mut guard = self.sessions.lock().unwrap();
            if let Some(inner) = guard.get_mut(id) {
                inner.start_in_flight = false;
                inner.session.pipeline = None;
                inner.session.inputs.clear();
            }
        }
        self.stop_hooks.lock().unwrap().remove(id);
        self.pending_starts.lock().unwrap().remove(id);
        match disposition {
            StartRollback::Failed => {
                let _ = self.set_phase(id, SessionPhase::StartFailed);
                self.emit(RuntimeEvent::SessionFailed {
                    session_id: id.0,
                    reason: reason.to_string(),
                });
                self.emit_released_projection_once(id);
            }
            StartRollback::Canceled => {
                // Starting → Stopping → Released: resources are released only
                // after every backend.stop above was confirmed.
                {
                    let mut guard = self.sessions.lock().unwrap();
                    if let Some(inner) = guard.get_mut(id) {
                        let _ = Self::transition_state(
                            &mut inner.session.state,
                            SessionState::Releasing,
                        );
                        let _ = Self::transition_state(
                            &mut inner.session.state,
                            SessionState::Released,
                        );
                    }
                }
                let _ = self.set_phase(id, SessionPhase::Stopping);
                let _ = self.set_phase(id, SessionPhase::Released);
                tracing::info!(
                    session = %id.0,
                    reason = %reason,
                    "start canceled; confirmed teardown completed and resources released"
                );
            }
        }
        Ok(())
    }

    /// start 失败回滚 (全部租约 + reservation; allocation 已由调用方处理)。
    fn rollback_lease_and_reservation(&self, id: &SessionId, holder: &Uuid) {
        let (leases, runtime_leases) = self
            .sessions
            .lock()
            .unwrap()
            .get(id)
            .map(|i| (i.session.leases.clone(), i.session.runtime_leases.clone()))
            .unwrap_or_default();
        for l in &leases {
            let _ = self.leases.release(l);
        }
        for l in &runtime_leases {
            let _ = self.leases.release_key(l);
        }
        // P0-1: 会话副本同步清空 (快照与租约表一致)。
        {
            let mut guard = self.sessions.lock().unwrap();
            if let Some(inner) = guard.get_mut(id) {
                inner.session.leases.clear();
                inner.session.runtime_leases.clear();
            }
        }
        self.resources.abort_reservations_of(*holder);
    }

    /// create 前段失败回滚 (由 create 的 cleanup 闭包统一处理)。
    fn rollback_to_pre_start(&self, id: &SessionId, holder: &Uuid) {
        self.rollback_lease_and_reservation(id, holder);
    }
}

#[cfg(all(test, feature = "mock"))]
mod tests {
    use super::*;
    use crate::adapters::mock::{MockBackend, MockProvider, MockProviderB};
    use crate::events::{EventSeverity, RuntimeEvent};
    use crate::port::{
        PortDirection, PortIdentity, PortInfo, PortOrdinal, PortRegistry, SignalStatus,
        VideoContentState,
    };
    use crate::resource::ResourceRegistry;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

    type InMemoryLm = crate::lease::InMemoryLeaseManager;
    use crate::contracts::provider::HardwareProvider;
    use crate::lease::LeaseManager as LmTrait;

    // ── 测试世界构造 ────────────────────────────────────────────────────────────

    fn port_registry_for(dev: &DeviceInfo) -> PortRegistry {
        let pid = PortIdentity::derive(
            &dev.device_id,
            crate::port::ConnectorType::Sdi,
            PortOrdinal::Known(1),
        );
        PortRegistry {
            ports: vec![PortInfo {
                device_id: dev.device_id,
                provider_binding_ref: None,
                identity: PortIdentity {
                    port_id: pid,
                    connector: crate::port::ConnectorType::Sdi,
                    ordinal: PortOrdinal::Known(1),
                },
                direction: PortDirection::Input,
                capabilities: crate::port::PortCapabilities::default(),
                runtime_binding: None,
                signal: SignalStatus::default(),
                content: VideoContentState::Unknown,
            }],
        }
    }

    fn mock_devices() -> Vec<DeviceInfo> {
        MockProvider
            .discover()
            .expect("mock discover")
            .into_iter()
            .map(|d| d.device)
            .collect()
    }

    fn intent_for(dev: &DeviceInfo) -> GraphRuntimeIntent {
        GraphRuntimeIntent {
            version: "1.0".into(),
            devices: vec![crate::graph_intent::DeviceIntent {
                device_id: dev.device_id.to_string(),
                role: "CAPTURE".into(),
                pipeline: crate::graph_intent::PipelineIntent {
                    source: crate::graph_intent::SourceIntent::decklink(
                        dev.device_id.to_string(),
                        None,
                    ),
                    sink: crate::graph_intent::SinkIntent {
                        kind: "appsink".into(),
                    },
                },
            }],
        }
    }

    fn port_registry_for_devices(devs: &[DeviceInfo]) -> PortRegistry {
        let mut ports = Vec::new();
        for dev in devs {
            let pid = PortIdentity::derive(
                &dev.device_id,
                crate::port::ConnectorType::Sdi,
                PortOrdinal::Known(1),
            );
            ports.push(PortInfo {
                device_id: dev.device_id,
                provider_binding_ref: None,
                identity: PortIdentity {
                    port_id: pid,
                    connector: crate::port::ConnectorType::Sdi,
                    ordinal: PortOrdinal::Known(1),
                },
                direction: PortDirection::Input,
                capabilities: crate::port::PortCapabilities::default(),
                runtime_binding: None,
                signal: SignalStatus::default(),
                content: VideoContentState::Unknown,
            });
        }
        PortRegistry { ports }
    }

    fn intent_multi(devs: &[DeviceInfo]) -> GraphRuntimeIntent {
        GraphRuntimeIntent {
            version: "1.0".into(),
            devices: devs
                .iter()
                .map(|dev| crate::graph_intent::DeviceIntent {
                    device_id: dev.device_id.to_string(),
                    role: "CAPTURE".into(),
                    pipeline: crate::graph_intent::PipelineIntent {
                        source: crate::graph_intent::SourceIntent::decklink(
                            dev.device_id.to_string(),
                            None,
                        ),
                        sink: crate::graph_intent::SinkIntent {
                            kind: "appsink".into(),
                        },
                    },
                })
                .collect(),
        }
    }

    fn manager_with(
        backend: Arc<dyn MediaBackend>,
        devices: &[DeviceInfo],
        lm: Arc<dyn LmTrait>,
        tuning: SessionTuning,
    ) -> SessionManager {
        manager_with_log(backend, devices, lm, tuning).0
    }

    fn manager_with_log(
        backend: Arc<dyn MediaBackend>,
        devices: &[DeviceInfo],
        lm: Arc<dyn LmTrait>,
        tuning: SessionTuning,
    ) -> (SessionManager, Arc<crate::events::RuntimeEventLog>) {
        let resources = SharedResourceRegistry::new(ResourceRegistry::derive_from_discovery(
            &port_registry_for_devices(devices),
        ));
        let event_log = Arc::new(crate::events::RuntimeEventLog::new());
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            event_log.clone(),
        )));
        let manager = SessionManager::new(
            resources,
            lm,
            sup,
            backend,
            Arc::new(devices.to_vec()),
            Arc::new(HashMap::new()),
            None,
            None,
            MaterializeMode::Diagnostic,
            tuning,
            event_log.clone(),
        );
        (manager, event_log)
    }

    fn mock_manager(devices: &[DeviceInfo], lm: Arc<dyn LmTrait>) -> SessionManager {
        manager_with(Arc::new(MockBackend), devices, lm, SessionTuning::default())
    }

    fn network_manager(
        source_id: crate::source::NetworkSourceId,
        lm: Arc<InMemoryLm>,
    ) -> (SessionManager, SharedResourceRegistry) {
        let mut registry = ResourceRegistry::new();
        registry.register_network_source(source_id);
        let resources = SharedResourceRegistry::new(registry);
        let event_log = Arc::new(crate::events::RuntimeEventLog::new());
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            event_log.clone(),
        )));
        let manager = SessionManager::new(
            resources.clone(),
            lm,
            sup,
            Arc::new(MockBackend),
            Arc::new(Vec::new()),
            Arc::new(HashMap::new()),
            None,
            None,
            MaterializeMode::Diagnostic,
            SessionTuning::default(),
            event_log,
        );
        (manager, resources)
    }

    fn rtmp_intent(source_id: crate::source::NetworkSourceId) -> GraphRuntimeIntent {
        GraphRuntimeIntent {
            version: "1.0".into(),
            devices: vec![crate::graph_intent::DeviceIntent {
                // This is only the graph-node label; it is not a hardware identity.
                device_id: "network-source-node".into(),
                role: "CAPTURE".into(),
                pipeline: crate::graph_intent::PipelineIntent {
                    source: crate::graph_intent::SourceIntent::rtmp(
                        source_id,
                        crate::source::NetworkEndpoint {
                            protocol: crate::source::NetworkProtocol::Rtmp,
                            host: "127.0.0.1".into(),
                            port: 1935,
                            path: "/live/source".into(),
                        },
                    ),
                    sink: crate::graph_intent::SinkIntent {
                        kind: "appsink".into(),
                    },
                },
            }],
        }
    }

    #[test]
    fn rf_src_rtmp_session_owns_network_resource_and_lease_end_to_end() {
        let source_id = crate::source::NetworkSourceId(Uuid::new_v4());
        let lm = Arc::new(InMemoryLm::new());
        let (manager, resources) = network_manager(source_id, lm.clone());

        let session_id = manager
            .create(rtmp_intent(source_id))
            .expect("network source should pass typed preflight");
        let reserved = manager.status(&session_id).expect("session exists");
        assert_eq!(reserved.runtime_leases.len(), 1);
        assert!(reserved.leases.is_empty());
        assert_eq!(reserved.inputs.len(), 0);
        assert!(lm.is_key_active(&crate::source::LeaseKey::Network(source_id)));
        resources.with_inner(|registry| {
            assert_eq!(registry.resources.len(), 1);
            assert_eq!(
                registry.resources[0].owner,
                crate::source::ResourceOwner::Network(source_id)
            );
            assert_eq!(
                registry.resources[0].state,
                crate::resource::ResourceState::Reserved
            );
        });

        manager
            .start(&session_id)
            .expect("mock network backend starts");
        let running = manager.status(&session_id).expect("running session exists");
        assert_eq!(running.phase, SessionPhase::Running);
        assert_eq!(running.inputs.len(), 1);
        assert_eq!(
            running.inputs[0].source_ref,
            crate::source::SourceRef::Network(source_id)
        );
        assert_eq!(running.inputs[0].device_id, Uuid::nil());
        resources.with_inner(|registry| {
            assert_eq!(
                registry.resources[0].state,
                crate::resource::ResourceState::Allocated
            );
        });

        manager
            .stop(&session_id)
            .expect("stop releases network session");
        let released = manager
            .status(&session_id)
            .expect("released session exists");
        assert_eq!(released.phase, SessionPhase::Released);
        assert!(!lm.is_key_active(&crate::source::LeaseKey::Network(source_id)));
        resources.with_inner(|registry| {
            assert_eq!(
                registry.resources[0].state,
                crate::resource::ResourceState::Available
            );
            assert!(registry.resources[0].reservation.is_none());
        });

        manager.close(&session_id).expect("close released session");
        assert!(manager.status(&session_id).is_none());
    }

    // ── RF-SRC-RTMP-02 TG-2: Production 五元组准入（fail-closed）────────────────

    fn production_network_manager(
        binding: Option<std::sync::Arc<crate::network_binding::NetworkSourceBinding>>,
        source_id: crate::source::NetworkSourceId,
        lm: Arc<InMemoryLm>,
    ) -> (SessionManager, SharedResourceRegistry) {
        let mut registry = ResourceRegistry::new();
        registry.register_network_source(source_id);
        let resources = SharedResourceRegistry::new(registry);
        let event_log = Arc::new(crate::events::RuntimeEventLog::new());
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            event_log.clone(),
        )));
        let manager = SessionManager::new(
            resources.clone(),
            lm,
            sup,
            Arc::new(MockBackend),
            Arc::new(Vec::new()),
            Arc::new(HashMap::new()),
            binding,
            None,
            MaterializeMode::Production,
            SessionTuning::default(),
            event_log,
        );
        (manager, resources)
    }

    fn loopback_binding(
        source_id: crate::source::NetworkSourceId,
        port: u16,
    ) -> std::sync::Arc<crate::network_binding::NetworkSourceBinding> {
        let body = format!(
            r#"{{"version":1,"machine_id":"box-a","entries":[{{"source_id":"{source_id}","endpoint":"rtmp://127.0.0.1:{port}/live/source"}}]}}"#
        );
        let path = std::env::temp_dir().join(format!(
            "vbmf-session-tg2-{}-{}.json",
            std::process::id(),
            Uuid::new_v4()
        ));
        std::fs::write(&path, body).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let local: Vec<std::net::IpAddr> = vec!["127.0.0.1".parse().unwrap()];
        std::sync::Arc::new(
            crate::network_binding::NetworkSourceBinding::load_verified(&path, "box-a", &local)
                .expect("valid test binding"),
        )
    }

    #[test]
    fn rf_src_rtmp_02_production_network_without_binding_fails_closed() {
        let source_id = crate::source::NetworkSourceId(Uuid::new_v4());
        let lm = Arc::new(InMemoryLm::new());
        let (manager, resources) = production_network_manager(None, source_id, lm.clone());

        let err = manager
            .create(rtmp_intent(source_id))
            .expect_err("Production RTMP without a binding must fail at preflight");
        assert!(matches!(err, SessionError::PreflightFailed(_)));
        let report = match err {
            SessionError::PreflightFailed(r) => r,
            _ => unreachable!(),
        };
        assert!(
            report.stages.iter().any(|s| s.stage
                == crate::preflight::PreflightStage::IdentityBinding
                && s.detail.contains("NetworkSourceBinding")),
            "IdentityBinding fail must name the missing binding"
        );
        assert!(!lm.is_key_active(&crate::source::LeaseKey::Network(source_id)));
        resources.with_inner(|registry| {
            assert_eq!(
                registry.resources[0].state,
                crate::resource::ResourceState::Available
            );
        });
    }

    #[test]
    fn rf_src_rtmp_02_production_network_exact_five_tuple_session_lifecycle() {
        let source_id = crate::source::NetworkSourceId(Uuid::new_v4());
        let lm = Arc::new(InMemoryLm::new());
        let binding = loopback_binding(source_id, 1935);
        let (manager, resources) = production_network_manager(Some(binding), source_id, lm.clone());

        let session_id = manager
            .create(rtmp_intent(source_id))
            .expect("exact five-tuple authorizes the production network session");
        let reserved = manager.status(&session_id).expect("session exists");
        assert_eq!(reserved.runtime_leases.len(), 1);
        assert!(
            reserved.leases.is_empty(),
            "network session never takes device leases"
        );
        assert!(lm.is_key_active(&crate::source::LeaseKey::Network(source_id)));
        assert!(
            lm.list_active().is_empty(),
            "no DeviceLease may exist on the network plane"
        );

        // loopback wire endpoint still materializes under Production until
        // the TG-3 listener argv path widens non-loopback LAN endpoints.
        manager
            .start(&session_id)
            .expect("mock network backend starts under Production");
        let running = manager.status(&session_id).expect("running session exists");
        assert_eq!(running.phase, SessionPhase::Running);

        manager
            .stop(&session_id)
            .expect("stop releases network session");
        assert!(!lm.is_key_active(&crate::source::LeaseKey::Network(source_id)));
        resources.with_inner(|registry| {
            assert_eq!(
                registry.resources[0].state,
                crate::resource::ResourceState::Available
            );
        });
        manager.close(&session_id).expect("close released session");
    }

    #[test]
    fn rf_src_rtmp_02_production_network_rejects_endpoint_mismatch_fail_closed() {
        let source_id = crate::source::NetworkSourceId(Uuid::new_v4());
        let lm = Arc::new(InMemoryLm::new());
        // binding authorizes port 1935; the intent claims 1936.
        let binding = loopback_binding(source_id, 1935);
        let (manager, resources) = production_network_manager(Some(binding), source_id, lm.clone());
        let mut intent = rtmp_intent(source_id);
        if let crate::graph_intent::SourceIntent::Rtmp { endpoint, .. } =
            &mut intent.devices[0].pipeline.source
        {
            endpoint.port = 1936;
        }

        let err = manager
            .create(intent)
            .expect_err("endpoint mismatch must fail closed");
        assert!(matches!(err, SessionError::PreflightFailed(_)));
        assert!(!lm.is_key_active(&crate::source::LeaseKey::Network(source_id)));
        resources.with_inner(|registry| {
            assert_eq!(
                registry.resources[0].state,
                crate::resource::ResourceState::Available
            );
            assert!(registry.resources[0].reservation.is_none());
        });
    }

    // ── RF-SRC-RTMP-02 TG-5 (plan D9): unified redaction negative suite ────────

    /// Distinctive endpoint literals that must never appear on any canonical
    /// surface (host/port/path/URL scheme).
    const TG5_FORBIDDEN: [&str; 4] = ["10.30.15.10", "19350", "/live/source", "rtmp://"];

    fn assert_no_endpoint_literals(text: &str, surface: &str) {
        for literal in TG5_FORBIDDEN {
            assert!(
                !text.contains(literal),
                "{surface} leaked endpoint literal {literal:?}: {text}"
            );
        }
    }

    #[test]
    fn rf_src_rtmp_02_tg5_unified_redaction_negative_suite() {
        let source_id = crate::source::NetworkSourceId(Uuid::new_v4());
        let lm = Arc::new(InMemoryLm::new());
        // binding authorizes the LAN endpoint; the Production session runs on
        // the mock backend with distinctive literals.
        let body = format!(
            r#"{{"version":1,"machine_id":"box-a","entries":[{{"source_id":"{source_id}","endpoint":"rtmp://10.30.15.10:19350/live/source"}}]}}"#
        );
        let path = std::env::temp_dir().join(format!(
            "vbmf-session-tg5-{}-{}.json",
            std::process::id(),
            Uuid::new_v4()
        ));
        std::fs::write(&path, body).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let local: Vec<std::net::IpAddr> = vec!["10.30.15.10".parse().unwrap()];
        let binding = std::sync::Arc::new(
            crate::network_binding::NetworkSourceBinding::load_verified(&path, "box-a", &local)
                .expect("valid test binding"),
        );
        let event_log = Arc::new(crate::events::RuntimeEventLog::new());
        let mut registry = ResourceRegistry::new();
        registry.register_network_source(source_id);
        let resources = SharedResourceRegistry::new(registry);
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            event_log.clone(),
        )));
        let manager = SessionManager::new(
            resources,
            lm,
            sup,
            Arc::new(MockBackend),
            Arc::new(Vec::new()),
            Arc::new(HashMap::new()),
            Some(binding),
            None,
            MaterializeMode::Production,
            SessionTuning::default(),
            event_log.clone(),
        );
        let intent = GraphRuntimeIntent {
            version: "1.0".into(),
            devices: vec![crate::graph_intent::DeviceIntent {
                device_id: "network-source-node".into(),
                role: "CAPTURE".into(),
                pipeline: crate::graph_intent::PipelineIntent {
                    source: crate::graph_intent::SourceIntent::rtmp(
                        source_id,
                        crate::source::NetworkEndpoint {
                            protocol: crate::source::NetworkProtocol::Rtmp,
                            host: "10.30.15.10".into(),
                            port: 19350,
                            path: "/live/source".into(),
                        },
                    ),
                    sink: crate::graph_intent::SinkIntent {
                        kind: "appsink".into(),
                    },
                },
            }],
        };

        let session_id = manager
            .create(intent)
            .expect("authorized LAN session creates under Production");
        manager
            .start(&session_id)
            .expect("mock backend starts the LAN listener plan");
        manager
            .stop(&session_id)
            .expect("stop for the failure-free leg");

        // (1) runtime_state projection (serialized) — no endpoint literals.
        let state = serde_json::to_string(&manager.runtime_state()).unwrap();
        assert_no_endpoint_literals(&state, "runtime_state");

        // (2) the canonical strong types never print endpoint content.
        let wire = crate::source::NetworkEndpoint {
            protocol: crate::source::NetworkProtocol::Rtmp,
            host: "10.30.15.10".into(),
            port: 19350,
            path: "/live/source".into(),
        };
        let canonical = wire.to_canonical().unwrap();
        for text in [
            format!("{:?}", canonical),
            format!("{:?}", canonical.ip()),
            format!("{:?}", canonical.path()),
            format!("{:?}", canonical.listener_key()),
        ] {
            assert!(
                text.contains("redacted"),
                "canonical Debug redacted: {text}"
            );
            assert_no_endpoint_literals(&text, "canonical Debug");
        }

        // (3) the identity-hash input rendering is endpoint-free and stable.
        let plan = crate::pipeline::PipelinePlan {
            source: crate::pipeline::SourcePlan::Network {
                source_id,
                endpoint: wire.clone(),
            },
            timeline_policy: crate::pipeline::TimelinePolicy::ProgramTimelineMapped,
            switch_mode: crate::program::SwitchPolicy::FrameSwitch,
            outputs: Vec::new(),
        };
        assert_no_endpoint_literals(&plan.redacted_debug(), "redacted_debug");
        let mut other_endpoint = wire.clone();
        other_endpoint.port = 19351;
        let other_plan = crate::pipeline::PipelinePlan {
            source: crate::pipeline::SourcePlan::Network {
                source_id,
                endpoint: other_endpoint,
            },
            ..plan.clone()
        };
        assert_eq!(
            plan.redacted_debug(),
            other_plan.redacted_debug(),
            "identity hashing must not depend on endpoint content"
        );

        // (4) failure path: unauthorized five-tuple → the serialized
        // PreflightReport and the SessionError Display stay endpoint-free.
        let stranger = crate::source::NetworkSourceId(Uuid::new_v4());
        let fail_log = Arc::new(crate::events::RuntimeEventLog::new());
        let mut fail_registry = ResourceRegistry::new();
        fail_registry.register_network_source(stranger);
        let fail_sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            fail_log,
        )));
        let fail_manager = SessionManager::new(
            SharedResourceRegistry::new(fail_registry),
            Arc::new(InMemoryLm::new()),
            fail_sup,
            Arc::new(MockBackend),
            Arc::new(Vec::new()),
            Arc::new(HashMap::new()),
            None,
            None,
            MaterializeMode::Production,
            SessionTuning::default(),
            event_log.clone(),
        );
        let mut bad = rtmp_intent(stranger);
        if let crate::graph_intent::SourceIntent::Rtmp { endpoint, .. } =
            &mut bad.devices[0].pipeline.source
        {
            *endpoint = wire;
        }
        let err = fail_manager
            .create(bad)
            .expect_err("no binding must fail closed");
        assert!(matches!(err, SessionError::PreflightFailed(_)));
        if let SessionError::PreflightFailed(report) = &err {
            let report_json = serde_json::to_string(report).unwrap();
            assert_no_endpoint_literals(&report_json, "PreflightReport");
        }
        assert_no_endpoint_literals(&err.to_string(), "SessionError Display");

        // (5) NetworkBindingError Display sweep: no variant carries content.
        use crate::network_binding::NetworkBindingError as Nbe;
        for variant in [
            Nbe::OpenRejected,
            Nbe::SymlinkRejected,
            Nbe::NotRegularFile,
            Nbe::ModeNotExact0600,
            Nbe::OwnerNotServiceUser,
            Nbe::EmptyFile,
            Nbe::TooLarge,
            Nbe::ReadFailed,
            Nbe::ModifiedDuringLoad,
            Nbe::ParseFailed,
            Nbe::UnknownVersion,
            Nbe::MachineIdUnresolved,
            Nbe::MachineIdMismatch,
            Nbe::EmptyEntries,
            Nbe::DuplicateSourceId,
            Nbe::DuplicateEndpoint,
            Nbe::ListenerConflict,
            Nbe::InvalidSourceId,
            Nbe::InvalidEndpoint,
            Nbe::AddressEnumerationFailed,
            Nbe::AddressNotLocal,
            Nbe::UnauthorizedSource,
            Nbe::EndpointMismatch,
        ] {
            assert_no_endpoint_literals(&variant.to_string(), "NetworkBindingError Display");
        }

        // (6) event log sweep over the lifecycle: no endpoint literal in any
        // serialized canonical event (includes the redacted identity hash).
        let events = event_log.drain();
        assert!(!events.is_empty(), "the lifecycle must have emitted events");
        for event in events {
            let json = serde_json::to_string(&event).unwrap();
            assert_no_endpoint_literals(&json, "RuntimeEvent");
        }
    }

    #[test]
    fn rf_ff_01d_production_missing_authorization_fails_before_reserve_or_lease() {
        let devices = mock_devices();
        let registry = port_registry_for_devices(&devices);
        let resources =
            SharedResourceRegistry::new(ResourceRegistry::derive_from_discovery(&registry));
        let lm = Arc::new(InMemoryLm::new());
        let event_log = Arc::new(crate::events::RuntimeEventLog::new());
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            event_log.clone(),
        )));
        let mgr = SessionManager::new(
            resources.clone(),
            lm.clone(),
            sup,
            Arc::new(MockBackend),
            Arc::new(devices.clone()),
            Arc::new(HashMap::new()),
            None,
            Some(registry),
            MaterializeMode::Production,
            SessionTuning::default(),
            event_log,
        );

        let err = mgr
            .create(intent_for(&devices[0]))
            .expect_err("production missing authorization must fail at preflight");
        assert!(matches!(err, SessionError::PreflightFailed(_)));
        assert!(
            lm.list_active().is_empty(),
            "preflight failure must precede lease"
        );
        resources.with_inner(|registry| {
            assert!(
                registry.resources.iter().all(|r| r.reservation.is_none()),
                "preflight failure must precede reservation"
            );
        });
    }

    // ── Alpha-1: 多输入多管线（D10 激活） ────────────────────────────────────────

    fn two_devices() -> Vec<DeviceInfo> {
        MockProviderB
            .discover()
            .expect("mock-b discover")
            .into_iter()
            .map(|d| d.device)
            .collect()
    }

    fn intent_for_all(devices: &[DeviceInfo]) -> GraphRuntimeIntent {
        GraphRuntimeIntent {
            version: "1.0".into(),
            devices: devices
                .iter()
                .map(|d| crate::graph_intent::DeviceIntent {
                    device_id: d.device_id.to_string(),
                    role: "CAPTURE".into(),
                    pipeline: crate::graph_intent::PipelineIntent {
                        source: crate::graph_intent::SourceIntent::decklink(
                            d.device_id.to_string(),
                            None,
                        ),
                        sink: crate::graph_intent::SinkIntent {
                            kind: "appsink".into(),
                        },
                    },
                })
                .collect(),
        }
    }

    #[test]
    fn session_rt_01_multi_device_session_instantiates_all_inputs() {
        let devices = two_devices();
        assert_eq!(devices.len(), 2);
        let lm = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm);
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        mgr.start(&sid).expect("start 双输入");
        let s = mgr.status(&sid).expect("status");
        assert_eq!(s.inputs.len(), 2, "D10: 全部 plan 实例化（不再只取 first）");
        assert_eq!(
            s.inputs[0].device_id, devices[0].device_id,
            "输入序 = plans 序"
        );
        assert_eq!(s.inputs[1].device_id, devices[1].device_id);
        assert_eq!(
            s.pipeline,
            s.inputs.first().map(|i| i.handle),
            "pipeline = 首输入主句柄（兼容保留）"
        );
    }

    #[test]
    fn session_rt_01_multi_device_instantiate_failure_midway_zero_orphans() {
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let fb = FailingBackend::new(FailAt::InstantiateSecond);
        let mgr = manager_with(fb.clone(), &devices, lm.clone(), SessionTuning::default());
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        let err = mgr.start(&sid).expect_err("第二个实例化注入失败必须传播");
        assert!(err.to_string().contains("injected-second"), "{err:?}");
        assert_eq!(
            fb.instances.load(Ordering::SeqCst),
            2,
            "两次实例化尝试（第二次注入失败; instances 计尝试）"
        );
        assert_eq!(
            fb.stops.load(Ordering::SeqCst),
            1,
            "已建首句柄必须 stop（零孤儿管线占卡）"
        );
        assert_zero_orphans(&mgr, &lm);
        assert_eq!(
            mgr.status(&sid).map(|s| s.phase),
            Some(SessionPhase::StartFailed)
        );
    }

    #[test]
    fn session_rt_01_multi_device_start_second_failure_journal_rollback_reverse_once() {
        // RH-LC-01 (D1): 多输入部分启动 (第二句柄 backend.start 注入失败) —
        // LifecycleJournal 统一逆序回滚的机械证明:
        // (a) 已实例化句柄**全部**逆序 stop — stop 序恰为实例化序的反序;
        // (b) 每句柄恰停一次 (无双重清理);
        // (c) 零孤儿 + StartFailed 终态 + 会话句柄表未回填 (语义与原分支一致)。
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let fb = FailingBackend::new(FailAt::StartSecond);
        let mgr = manager_with(fb.clone(), &devices, lm.clone(), SessionTuning::default());
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        let err = mgr
            .start(&sid)
            .expect_err("第二句柄 start 注入失败必须传播");
        assert!(err.to_string().contains("injected-start-second"), "{err:?}");
        assert_eq!(
            fb.instances.load(Ordering::SeqCst),
            2,
            "两输入全部实例化 (journal 每句柄一条 Instantiated)"
        );
        assert_eq!(
            *fb.stop_order.lock().unwrap(),
            vec![101, 100],
            "journal rollback(reverse): 后实例化的句柄先停, 先实例化的后停"
        );
        assert_eq!(
            fb.stops.load(Ordering::SeqCst),
            2,
            "每句柄恰一次 stop (含 start 失败句柄——与原分支行为一致)"
        );
        assert_zero_orphans(&mgr, &lm);
        let s = mgr.status(&sid).expect("失败会话保留供诊断");
        assert_eq!(s.phase, SessionPhase::StartFailed);
        assert!(
            s.pipeline.is_none() && s.inputs.is_empty(),
            "失败路径不回填句柄表"
        );
    }

    #[test]
    fn session_rt_01_multi_device_stop_stops_all_handles() {
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let fb = FailingBackend::new(FailAt::Never);
        let mgr = manager_with(fb.clone(), &devices, lm.clone(), SessionTuning::default());
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        mgr.start(&sid).expect("start");
        assert_eq!(fb.instances.load(Ordering::SeqCst), 2);
        mgr.stop(&sid).expect("stop");
        assert_eq!(
            fb.stops.load(Ordering::SeqCst),
            2,
            "全部句柄逆序停止（creator=destroyer 延续）"
        );
        assert_zero_orphans(&mgr, &lm);
    }

    #[test]
    fn session_rt_01_multi_device_allocate_failure_stops_all_handles() {
        // review Critical#1 回归锁: allocate 失败时已建句柄必须**全部** stop
        // （注入 = 设备 2 资源 reservation 被外部接管 ⇒ allocate_for holder 不匹配）。
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let fb = FailingBackend::new(FailAt::Never);
        let mgr = manager_with(fb.clone(), &devices, lm.clone(), SessionTuning::default());
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        mgr.resources.with_inner_mut(|r| {
            for res in r.resources.iter_mut() {
                if res.device_id == devices[1].device_id {
                    if let Some(rv) = res.reservation.as_mut() {
                        rv.holder = Uuid::new_v4();
                    }
                }
            }
        });
        let err = mgr
            .start(&sid)
            .expect_err("allocate 第二设备注入失败必须传播");
        assert!(
            matches!(err, SessionError::ResourceState(_)),
            "allocate 失败变体: {err:?}"
        );
        assert_eq!(
            fb.stops.load(Ordering::SeqCst),
            2,
            "已建**全部**句柄 stop（含首句柄外的 1..N-1——review Critical#1）"
        );
        assert!(
            lm.health().is_empty(),
            "租约全还（注入污染的 Reserved 资源不属本路径泄漏）"
        );
        assert_eq!(
            mgr.status(&sid).map(|s| s.phase),
            Some(SessionPhase::StartFailed)
        );
        // 清理注入（测试卫生: 被接管 reservation 复位避免跨断言污染）。
        mgr.resources.with_inner_mut(|r| {
            for res in r.resources.iter_mut() {
                if res.device_id == devices[1].device_id {
                    let _ = res.expire_reservation();
                }
            }
        });
    }

    #[test]
    fn session_rt_01_observation_revision_starts_at_1_and_increments() {
        let devices = mock_devices();
        let lm = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm);
        let first = mgr.runtime_state();
        assert_eq!(
            first.observation_revision, 1,
            "首快照 revision 必为 1, 非 0"
        );
        let second = mgr.runtime_state();
        assert_eq!(second.observation_revision, 2, "连续调用严格 +1");
        assert_eq!(
            first.observation_lineage, second.observation_lineage,
            "同一 manager lineage 恒同"
        );
        assert_ne!(
            first.observation_lineage,
            Uuid::nil(),
            "lineage 为真实 UUIDv4, 非 nil"
        );
    }

    #[test]
    fn session_rt_01_restart_semantics_new_lineage_revision_back_to_1() {
        let devices = mock_devices();
        let lm = Arc::new(InMemoryLm::new());
        let gen1 = mock_manager(&devices, lm.clone());
        let s1 = gen1.runtime_state();
        assert_eq!(s1.observation_revision, 1);
        let gen2 = mock_manager(&devices, lm); // "重启" = 新 SessionManager
        let s2 = gen2.runtime_state();
        assert_eq!(
            s2.observation_revision, 1,
            "重启后 revision 归 1 (不承诺跨重启连续)"
        );
        assert_ne!(
            s1.observation_lineage, s2.observation_lineage,
            "重启必换新 lineage"
        );
    }

    #[test]
    fn session_rt_01_observation_revision_8x1000_concurrency_pierce() {
        let devices = mock_devices();
        let lm = Arc::new(InMemoryLm::new());
        let mgr = Arc::new(mock_manager(&devices, lm));
        let workers = 8;
        let per_worker = 1000usize;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(workers));
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let m = Arc::clone(&mgr);
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                (0..per_worker)
                    .map(|_| m.runtime_state())
                    .map(|s| (s.observation_revision, s.observation_lineage))
                    .collect::<Vec<_>>()
            }));
        }
        let mut all = Vec::with_capacity(workers * per_worker);
        for h in handles {
            all.extend(h.join().expect("worker 线程不得 panic"));
        }
        assert_eq!(all.len(), 8000, "8×1000 份快照全量收集");
        let mut revs: Vec<u64> = all.iter().map(|(r, _)| *r).collect();
        revs.sort_unstable();
        revs.dedup();
        let expect: Vec<u64> = (1..=8000).collect();
        assert_eq!(
            revs, expect,
            "revision 集合恰为 {{1..8000}}: 无重号 (唯一) 无空洞 (连续覆盖)"
        );
        let lineage0 = all[0].1;
        assert!(
            all.iter().all(|(_, l)| *l == lineage0),
            "8000 份快照 lineage 恒同 (单 manager)"
        );
    }

    fn assert_zero_orphans(mgr: &SessionManager, lm: &InMemoryLm) {
        // SESSION-RT-01 / RESOURCE-RT-01 零孤儿不变量: 失败会话的资源全部回 Available, 无残留租约。
        mgr.resources.with_inner(|reg| {
            for r in &reg.resources {
                assert_eq!(
                    r.state,
                    crate::resource::ResourceState::Available,
                    "资源未回滚: {}",
                    r.name
                );
            }
        });
        assert!(lm.health().is_empty(), "存在残留租约");
    }

    // ── FailingBackend 测试桩 (仅测试世界; 注入失败验证回滚零孤儿) ──────────────
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum FailAt {
        Instantiate,
        /// Alpha-1: 首个实例化成功后注入失败（多输入中途回滚测试）。
        InstantiateSecond,
        Start,
        /// RH-LC-01: 首句柄启动成功后注入失败（多输入部分启动 journal 回滚测试）。
        StartSecond,
        Stop,
        /// P1-2: 仅第一次 stop 调用失败（验证 fail-closed 后显式重试）。
        StopOnce,
        /// W1 audit: second start fails, first rollback stop fails once.
        StartSecondStopOnce,
        /// Alpha-1: 从不失败（多句柄 stop 计数测试载体）。
        Never,
    }

    struct FailingBackend {
        fail_at: FailAt,
        stop_called: AtomicBool,
        /// Alpha-1: stop 调用计数（多句柄全停断言）。
        stops: std::sync::atomic::AtomicU64,
        instances: AtomicU64,
        /// RH-LC-01: start 调用计数（StartSecond 注入定位）。
        starts: AtomicU64,
        /// RH-LC-01: stop 调用序（句柄 id 记录; journal 逆序回滚机械证明）。
        stop_order: std::sync::Mutex<Vec<u64>>,
    }

    impl FailingBackend {
        fn new(fail_at: FailAt) -> Arc<Self> {
            Arc::new(Self {
                fail_at,
                stop_called: AtomicBool::new(false),
                stops: std::sync::atomic::AtomicU64::new(0),
                instances: AtomicU64::new(0),
                starts: AtomicU64::new(0),
                stop_order: std::sync::Mutex::new(Vec::new()),
            })
        }
    }

    impl MediaBackend for FailingBackend {
        fn instantiate(
            &self,
            _plan: &crate::pipeline::PipelinePlan,
        ) -> Result<PipelineHandle, crate::pipeline::PipelineError> {
            if self.fail_at == FailAt::Instantiate {
                return Err(crate::pipeline::PipelineError::PrepareFailed(
                    "injected".into(),
                ));
            }
            let n = self.instances.fetch_add(1, Ordering::SeqCst);
            if self.fail_at == FailAt::InstantiateSecond && n >= 1 {
                return Err(crate::pipeline::PipelineError::PrepareFailed(
                    "injected-second".into(),
                ));
            }
            Ok(PipelineHandle(100 + n))
        }
        fn start(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            if self.fail_at == FailAt::Start {
                return Err(crate::pipeline::PipelineError::StartFailed(
                    "injected".into(),
                ));
            }
            if self.fail_at == FailAt::StartSecond {
                let n = self.starts.fetch_add(1, Ordering::SeqCst);
                if n >= 1 {
                    return Err(crate::pipeline::PipelineError::StartFailed(
                        "injected-start-second".into(),
                    ));
                }
            }
            if self.fail_at == FailAt::StartSecondStopOnce {
                let n = self.starts.fetch_add(1, Ordering::SeqCst);
                if n >= 1 {
                    return Err(crate::pipeline::PipelineError::StartFailed(
                        "injected-start-second".into(),
                    ));
                }
            }
            Ok(())
        }
        fn stop(&self, handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            self.stop_called.store(true, Ordering::SeqCst);
            let call = self.stops.fetch_add(1, Ordering::SeqCst);
            self.stop_order.lock().unwrap().push(handle.0);
            if self.fail_at == FailAt::Stop
                || (matches!(self.fail_at, FailAt::StopOnce | FailAt::StartSecondStopOnce)
                    && call == 0)
            {
                return Err(crate::pipeline::PipelineError::StopFailed(
                    "injected stop failure".into(),
                ));
            }
            Ok(())
        }
        fn recover(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            Ok(())
        }
        fn observe(
            &self,
            _handle: &PipelineHandle,
        ) -> Vec<crate::pipeline_events::PipelineBusEvent> {
            Vec::new()
        }
    }

    // ── SESSION-RT-01 ───────────────────────────────────────────────────────────
    // W2-LIFECYCLE-01 test double: backend.start blocks until released, so a
    // start can be cancelled/timed out deterministically without relying on
    // scheduler timing.
    struct BlockingStartBackend {
        entered: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
        stops: std::sync::atomic::AtomicU64,
        starts: std::sync::atomic::AtomicU64,
    }

    impl BlockingStartBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                entered: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
                release: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
                stops: std::sync::atomic::AtomicU64::new(0),
                starts: std::sync::atomic::AtomicU64::new(0),
            })
        }

        fn wait_entered(&self) {
            let (lock, wake) = &*self.entered;
            let mut entered = lock.lock().unwrap();
            while !*entered {
                entered = wake.wait(entered).unwrap();
            }
        }

        fn release(&self) {
            let (lock, wake) = &*self.release;
            *lock.lock().unwrap() = true;
            wake.notify_all();
        }
    }

    impl MediaBackend for BlockingStartBackend {
        fn instantiate(
            &self,
            _plan: &crate::pipeline::PipelinePlan,
        ) -> Result<PipelineHandle, crate::pipeline::PipelineError> {
            Ok(PipelineHandle(700))
        }
        fn start(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            {
                let (lock, wake) = &*self.entered;
                *lock.lock().unwrap() = true;
                wake.notify_all();
            }
            let (lock, wake) = &*self.release;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = wake.wait(released).unwrap();
            }
            Ok(())
        }
        fn stop(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn recover(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            Ok(())
        }
        fn observe(
            &self,
            _handle: &PipelineHandle,
        ) -> Vec<crate::pipeline_events::PipelineBusEvent> {
            Vec::new()
        }
    }

    #[test]
    fn session_rt_01_state_machine_rejects_released_to_running() {
        // 纯状态机层 (#114): RELEASED→Running 恒拒绝。
        assert!(!SessionState::Released.can_transition_to(SessionState::Running));
        assert!(SessionState::Reserved.can_transition_to(SessionState::Running));
        assert!(SessionState::Running.can_transition_to(SessionState::Releasing));
        assert!(SessionState::Releasing.can_transition_to(SessionState::Released));
    }

    #[test]
    fn session_rt_01_full_lifecycle_create_start_running_stop_release() {
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm.clone());
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        let s = mgr.status(&sid).expect("会话已登记");
        assert_eq!(s.state, SessionState::Reserved);
        assert_eq!(s.phase, SessionPhase::Leased);
        assert!(!s.resource_claims.is_empty(), "mock 端口应派生资源 claim");
        assert_eq!(s.resource_claims[0].phase, ClaimPhase::Reserved);

        mgr.start(&sid).expect("start 应成功");
        let s = mgr.status(&sid).expect("会话存在");
        assert_eq!(s.state, SessionState::Running);
        assert_eq!(s.phase, SessionPhase::Running);
        assert!(s.pipeline.is_some());
        assert_eq!(s.resource_claims[0].phase, ClaimPhase::Allocated);

        // double-start 防护。
        assert!(matches!(
            mgr.start(&sid),
            Err(SessionError::InvalidTransition(_))
        ));

        mgr.stop(&sid).expect("stop 应成功");
        let s = mgr.status(&sid).expect("会话保留至 close");
        assert_eq!(s.state, SessionState::Released);
        assert_eq!(s.phase, SessionPhase::Released);
        // double-stop 防护。
        assert!(matches!(
            mgr.stop(&sid),
            Err(SessionError::InvalidTransition(_))
        ));
        assert_zero_orphans(&mgr, &lm);

        mgr.close(&sid).expect("终态 close 应成功");
        assert!(mgr.status(&sid).is_none(), "close 后移除");
    }

    #[test]
    fn session_rt_01_concurrent_stop_is_exactly_once() {
        // 2026-12-10 复核回归（phase TOCTOU / 双 released）：两个并发 stop 在旧实现里
        // 都能先通过 Released/Stopping 检查（检查与迁移不在同一临界区），重复执行
        // 整条释放链并各发一次 released。修复后相位检查+Stopping 迁移同锁完成，
        // 恰一个成功、一个 double-stop 拒绝。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = Arc::new(mock_manager(&devices, lm.clone()));
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        mgr.start(&sid).expect("start 应成功");

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let m = Arc::clone(&mgr);
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                m.stop(&sid)
            }));
        }
        let results: Vec<Result<(), SessionError>> = handles
            .into_iter()
            .map(|h| h.join().expect("stop 线程不得 panic"))
            .collect();
        let ok = results.iter().filter(|r| r.is_ok()).count();
        let rejected = results
            .iter()
            .filter(|r| matches!(r, Err(SessionError::InvalidTransition(_))))
            .count();
        assert_eq!(ok, 1, "并发 stop 恰一个成功: {results:?}");
        assert_eq!(rejected, 1, "另一个必须 double-stop 拒绝: {results:?}");
        let s = mgr.status(&sid).expect("会话保留至 close");
        assert_eq!(s.phase, SessionPhase::Released);
        assert_zero_orphans(&mgr, &lm);
    }

    #[test]
    fn session_rt_01_rollback_on_instantiate_failure_leaves_zero_orphans() {
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let backend = FailingBackend::new(FailAt::Instantiate);
        let mgr = manager_with(backend, &devices, lm.clone(), SessionTuning::default());
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        let err = mgr.start(&sid).expect_err("instantiate 注入失败应传播");
        assert!(matches!(err, SessionError::Pipeline(_)));
        assert_zero_orphans(&mgr, &lm);
        let s = mgr.status(&sid).expect("失败会话保留供诊断");
        assert_eq!(s.phase, SessionPhase::StartFailed);
    }

    #[test]
    fn session_rt_01_rollback_on_start_failure_stops_handle_and_releases_all() {
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let backend = FailingBackend::new(FailAt::Start);
        let mgr = manager_with(
            backend.clone(),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        assert!(mgr.start(&sid).is_err());
        // start 失败 → 已 instantiate 的句柄必须被 stop (逆序回滚)。
        assert!(
            backend.stop_called.load(Ordering::SeqCst),
            "instantiate 出的句柄必须 stop"
        );
        assert_zero_orphans(&mgr, &lm);
    }

    // ── RESOURCE-RT-01 ──────────────────────────────────────────────────────────

    #[test]
    fn resource_rt_01_second_session_conflict_rejected_first_unaffected() {
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm.clone());
        let s1 = mgr
            .create(intent_for(&devices[0]))
            .expect("第一会话 create 应通过");
        // 第二会话争同一设备: Preflight LeaseConflict / 资源占用 fail-closed 拒绝。
        assert!(
            mgr.create(intent_for(&devices[0])).is_err(),
            "同资源第二会话必须被拒"
        );
        // 第一会话不受影响, 可正常 start (此时资源 Allocated 属合法运行态, 不套零孤儿断言)。
        mgr.start(&s1).expect("第一会话 start 不受拒绝影响");
        assert_eq!(mgr.status(&s1).unwrap().state, SessionState::Running);
        mgr.stop(&s1).unwrap();
        mgr.close(&s1).expect("终态 close 应成功");

        // 释放后新会话可重占 (release → re-acquire)。
        let s2 = mgr.create(intent_for(&devices[0])).expect("释放后应可重占");
        mgr.start(&s2).expect("重占后 start 应成功");
        mgr.stop(&s2).unwrap();
        mgr.close(&s2).expect("终态 close 应成功");
        assert_zero_orphans(&mgr, &lm);
    }

    #[test]
    fn resource_rt_01_tick_expires_stale_reserved_session() {
        // RH-RES-01A: per-claim TTL 到期 → Registry Expire + Session Terminated。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let tuning = SessionTuning {
            reservation_window_ms: 20,
            ..SessionTuning::default()
        };
        let mgr = manager_with(Arc::new(MockBackend), &devices, lm.clone(), tuning);
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        // 短 TTL: create/Binding Renew 成功后等待跨过 claim deadline，再由 tick Expire。
        std::thread::sleep(std::time::Duration::from_millis(40));
        mgr.tick();
        let s = mgr.status(&sid).expect("会话保留");
        assert_eq!(s.phase, SessionPhase::Terminated);
        assert_zero_orphans(&mgr, &lm);
        // 过期后资源可被新会话占用。
        let s2 = mgr
            .create(intent_for(&devices[0]))
            .expect("过期释放后应可重占");
        assert_ne!(s2, sid);
    }

    #[test]
    fn resource_rt_01_one_claim_expiry_aborts_siblings_and_session() {
        let devices = two_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let tuning = SessionTuning {
            reservation_window_ms: 60_000,
            ..SessionTuning::default()
        };
        let mgr = manager_with(Arc::new(MockBackend), &devices, lm.clone(), tuning);
        let sid = mgr.create(intent_for_all(&devices)).expect("create 应通过");
        let claims = mgr.status(&sid).expect("status").resource_claims;
        assert!(
            claims.len() >= 2,
            "前置: 多设备会话应持有多个 resource claims"
        );

        let now = SessionManager::now_ms();
        mgr.resources.with_inner_mut(|registry| {
            for (index, claim) in claims.iter().enumerate() {
                let reservation = registry
                    .get_mut(&claim.resource_id)
                    .and_then(|r| r.reservation.as_mut())
                    .expect("claim 应仍为 Reserved");
                reservation.expires_at_ms = Some(if index == 0 {
                    now.saturating_sub(1)
                } else {
                    now.saturating_add(60_000)
                });
            }
        });

        mgr.tick();
        let session = mgr.status(&sid).expect("失败会话保留供诊断");
        assert_eq!(session.phase, SessionPhase::Terminated);
        assert_zero_orphans(&mgr, &lm);
        mgr.resources.with_inner(|registry| {
            for claim in &claims {
                assert_eq!(
                    registry
                        .resources
                        .iter()
                        .find(|r| r.id == claim.resource_id)
                        .expect("resource")
                        .state,
                    crate::resource::ResourceState::Available,
                    "任一 TTL 到期后同 Session 其余 claim 必须 Abort"
                );
            }
        });
    }

    #[test]
    fn resource_rt_01_renew_window_tick_extends_lease() {
        // Lease renew: 巨大 renew 窗口 → tick 立即续期 (刷新 acquired_at)。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let tuning = SessionTuning {
            default_lease_ttl: Duration::from_secs(120),
            lease_renew_window: Duration::from_secs(1_000_000),
            reservation_window_ms: 30_000,
            ..SessionTuning::default()
        };
        let mgr = manager_with(Arc::new(MockBackend), &devices, lm, tuning);
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        let before = mgr
            .status(&sid)
            .unwrap()
            .leases
            .first()
            .expect("lease 已持有")
            .clone();
        assert_eq!(before.ttl, Duration::from_secs(120));
        std::thread::sleep(std::time::Duration::from_millis(20));
        mgr.tick();
        let after = mgr
            .status(&sid)
            .unwrap()
            .leases
            .first()
            .expect("lease 仍在")
            .clone();
        assert!(
            after.acquired_at > before.acquired_at,
            "tick 应刷新 acquired_at (续期)"
        );
    }

    #[test]
    fn session_failed_event_is_critical() {
        // 事件语义: SessionFailed = Critical (不可被日志挤出)。
        let ev = RuntimeEvent::SessionFailed {
            session_id: Uuid::nil(),
            reason: "t".into(),
        };
        assert_eq!(ev.severity(), EventSeverity::Critical);
    }

    // ── Merge Gate Hardening (P0-1/P0-2/P0-3): 多设备/异常/close 边界 ──────────────

    #[test]
    fn session_rt_01_multi_device_acquire_release() {
        // P0-1: 多设备会话 — 每台设备一份租约; stop 必须释放全部 (零孤儿)。
        let devices: Vec<DeviceInfo> = MockProviderB
            .discover()
            .expect("mock discover")
            .into_iter()
            .map(|d| d.device)
            .collect();
        assert_eq!(devices.len(), 2, "MockProviderB 应含两台设备");
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm.clone());
        let sid = mgr
            .create(intent_multi(&devices))
            .expect("多设备 create 应通过");
        let s = mgr.status(&sid).expect("会话已登记");
        assert_eq!(s.leases.len(), 2, "两台设备两份租约");
        assert_eq!(s.resource_claims.len(), 2);
        assert_eq!(lm.health().len(), 2, "两台设备租约均在 LeaseManager");
        mgr.start(&sid)
            .expect("多设备 start 应成功 (0.7A 单管线取首计划)");
        mgr.stop(&sid).expect("stop 应释放全部租约");
        assert!(lm.health().is_empty(), "P0-1: stop 后两台租约必须全部释放");
        mgr.close(&sid).expect("终态 close 应成功");
        assert_zero_orphans(&mgr, &lm);
    }

    /// 测试替身: 第 N 次 acquire 注入失败 (确定性驱动 P0-1 事务回滚路径;
    /// 直接预占会撞 Preflight 的 LeaseConflict, 到不了租约步)。
    struct CountingFailLeaseManager {
        inner: InMemoryLm,
        calls: AtomicU32,
        fail_on_call: u32,
    }

    impl crate::lease::LeaseManager for CountingFailLeaseManager {
        fn acquire(
            &self,
            device_id: &Uuid,
            owner: &str,
            ttl: std::time::Duration,
        ) -> Result<crate::lease::DeviceLease, crate::lease::LeaseError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n == self.fail_on_call {
                return Err(crate::lease::LeaseError::AlreadyLeased(*device_id));
            }
            self.inner.acquire(device_id, owner, ttl)
        }
        fn release(
            &self,
            lease: &crate::lease::DeviceLease,
        ) -> Result<(), crate::lease::LeaseError> {
            self.inner.release(lease)
        }
        fn health(&self) -> Vec<crate::lease::DeviceLease> {
            self.inner.health()
        }
        fn list_active(&self) -> Vec<crate::lease::DeviceLease> {
            self.inner.list_active()
        }
        fn renew(
            &self,
            device_id: &Uuid,
            owner: &str,
            ttl: std::time::Duration,
        ) -> Result<crate::lease::DeviceLease, crate::lease::LeaseError> {
            self.inner.renew(device_id, owner, ttl)
        }
    }

    #[test]
    fn session_rt_01_partial_lease_failure_rolls_back_acquired_leases() {
        // P0-1: 事务式租约获取 — 第二台失败 → 第一台已获取的租约必须逆序释放 (零孤儿)。
        let devices: Vec<DeviceInfo> = MockProviderB
            .discover()
            .expect("mock discover")
            .into_iter()
            .map(|d| d.device)
            .collect();
        let lm: Arc<CountingFailLeaseManager> = Arc::new(CountingFailLeaseManager {
            inner: InMemoryLm::new(),
            calls: std::sync::atomic::AtomicU32::new(0),
            fail_on_call: 2,
        });
        let mgr = manager_with(
            Arc::new(MockBackend),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        let err = mgr
            .create(intent_multi(&devices))
            .expect_err("第二台租约注入失败应传播");
        assert!(matches!(err, SessionError::Lease(_)), "实际错误变体: {err}");
        // 事务回滚: 第一台已获取的租约必须已释放 — 租约表空 (零孤儿)。
        assert!(
            lm.list_active().is_empty(),
            "部分成功的第一台租约必须已回滚"
        );
        // create() 外壳 cleanup: 预留已释放 + 会话表已移除。
        mgr.resources.with_inner(|reg| {
            for r in &reg.resources {
                assert_eq!(r.state, crate::resource::ResourceState::Available);
            }
        });
        assert!(mgr.list().is_empty(), "失败会话应由 create 外壳清理移除");
    }

    #[test]
    fn session_rt_01_close_running_rejected_no_pipeline_orphan() {
        // P0-3: Running 直接 close 必须拒绝 (pipeline 仍被会话持有, 防 orphan pipeline)。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm.clone());
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        mgr.start(&sid).expect("start 应成功");
        assert!(matches!(
            mgr.close(&sid),
            Err(SessionError::InvalidTransition(_))
        ));
        let s = mgr.status(&sid).expect("会话未被移除");
        assert_eq!(s.state, SessionState::Running);
        assert!(s.pipeline.is_some(), "pipeline 仍被会话持有 (未成孤儿)");
        // 正确路径: stop → Released → close 成功。
        mgr.stop(&sid).unwrap();
        mgr.close(&sid).expect("终态 close 应成功");
        assert!(mgr.status(&sid).is_none());
        assert_zero_orphans(&mgr, &lm);
    }

    #[test]
    fn session_rt_01_illegal_phase_transition_rejected_via_manager_api() {
        // P0-2: 经 SessionManager 公共 API 驱动非法迁移必须被拒 (非仅 enum helper)。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let tuning = SessionTuning {
            reservation_window_ms: 20,
            ..SessionTuning::default()
        };
        let mgr = manager_with(Arc::new(MockBackend), &devices, lm, tuning);
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        std::thread::sleep(std::time::Duration::from_millis(40));
        mgr.tick(); // claim TTL 到期 → Terminated (白名单迁移)
        assert_eq!(
            mgr.status(&sid).unwrap().phase,
            SessionPhase::Terminated,
            "滞留会话应被 crash-cleanup 终结"
        );
        // Terminated → Starting 非法 → start 拒绝 (API 层)。
        assert!(matches!(
            mgr.start(&sid),
            Err(SessionError::InvalidTransition(_))
        ));
        // 白名单恒拒绝 (#114 与终态不可复活)。
        assert!(!SessionPhase::Released.can_transition_to(SessionPhase::Running));
        assert!(!SessionPhase::Terminated.can_transition_to(SessionPhase::Running));
    }

    #[test]
    fn resource_rt_01_partial_allocation_failure_releases_all_claims() {
        // P0-1 (Round 2): 多资源 — A allocate ✅ B allocate ❌ → A 必须回 Available
        // (**不能成为 Allocated orphan**), 租约全释放, 句柄 stop, 会话进入 StartFailed。
        let devices: Vec<DeviceInfo> = MockProviderB
            .discover()
            .expect("mock discover")
            .into_iter()
            .map(|d| d.device)
            .collect();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm.clone());
        let sid = mgr
            .create(intent_multi(&devices))
            .expect("多资源 create 应通过");
        let claims: Vec<Uuid> = mgr
            .status(&sid)
            .unwrap()
            .resource_claims
            .iter()
            .map(|c| c.resource_id)
            .collect();
        assert_eq!(claims.len(), 2);
        // 注入: B 资源在 start 前被他人抢占为 Allocated (模拟 create→start 窗口内的并发竞争)。
        let other = Uuid::new_v4();
        mgr.resources.with_inner_mut(|reg| {
            let b = reg
                .resources
                .iter_mut()
                .find(|r| r.id == claims[1])
                .expect("B 资源存在");
            b.state = crate::resource::ResourceState::Allocated;
            b.allocated_to = Some(other);
            b.reservation = None;
        });
        let err = mgr.start(&sid).expect_err("B allocate 注入失败应传播");
        assert!(matches!(err, SessionError::ResourceState(_)));
        // P0-1 核心断言: A (已 Allocated) 必须被回滚到 Available。
        mgr.resources.with_inner(|reg| {
            let a = reg
                .resources
                .iter()
                .find(|r| r.id == claims[0])
                .expect("A 存在");
            assert_eq!(
                a.state,
                crate::resource::ResourceState::Available,
                "部分分配失败的 A 必须回滚 (Allocated orphan = 违反 creator=destroyer)"
            );
            let b = reg
                .resources
                .iter()
                .find(|r| r.id == claims[1])
                .expect("B 存在");
            assert_eq!(
                b.state,
                crate::resource::ResourceState::Allocated,
                "他人持有不变"
            );
            assert_eq!(b.allocated_to, Some(other));
        });
        // B 为他人持有 — 测试自身收尾 (非会话职责)。
        mgr.resources.with_inner_mut(|reg| {
            let b = reg
                .resources
                .iter_mut()
                .find(|r| r.id == claims[1])
                .unwrap();
            b.begin_release().unwrap();
            b.finish_release().unwrap();
        });
        let s = mgr.status(&sid).unwrap();
        assert_eq!(s.phase, SessionPhase::StartFailed);
        assert!(s.pipeline.is_none(), "失败回滚后句柄已 stop");
        assert_zero_orphans(&mgr, &lm);
    }

    #[test]
    fn session_rt_01_stop_failure_keeps_resources_fail_closed_until_retry() {
        // P1-2: backend.stop 未确认进程/设备死亡 ⇒ 绝不释放 allocation/lease/
        // reservation；会话保持 Stopping（可显式重试），粗态不得 Released。
        // 重试只停未确认句柄，成功后完整释放且 hook 不重复调用。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let backend = FailingBackend::new(FailAt::StopOnce);
        let mgr = manager_with(
            backend.clone(),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        mgr.start(&sid)
            .expect("start 应成功 (Stop 注入不影响 start)");
        let spy = Arc::new(SpyStopHook {
            calls: std::sync::atomic::AtomicUsize::new(0),
            fail: false,
            seen: std::sync::Mutex::new(Vec::new()),
        });
        mgr.register_stop_hook(&sid, spy.clone());

        let err = mgr.stop(&sid).expect_err("首次 stop 未确认死亡必须上报");
        assert!(matches!(err, SessionError::Pipeline(_)));
        let s = mgr.status(&sid).expect("会话保留");
        assert_eq!(s.phase, SessionPhase::Stopping, "失败后保持 Stopping");
        assert_eq!(
            s.state,
            SessionState::Running,
            "未确认停止前粗态不得 Released"
        );
        assert!(!s.leases.is_empty(), "租约必须保持占用（防双采）");
        assert!(s.health.last_error.is_some(), "stop 失败记入 health");
        mgr.resources.with_inner(|reg| {
            for r in &reg.resources {
                assert_eq!(
                    r.state,
                    crate::resource::ResourceState::Allocated,
                    "资源必须保持分配 (fail-closed): {}",
                    r.name
                );
            }
        });
        assert!(!lm.health().is_empty(), "租约仍在租约表中");
        assert_eq!(
            spy.calls.load(Ordering::SeqCst),
            1,
            "hook 只执行一次 (重试不重复调用)"
        );

        mgr.stop(&sid).expect("显式重试应成功");
        let s = mgr.status(&sid).expect("会话保留");
        assert_eq!(s.phase, SessionPhase::Released);
        assert_eq!(s.state, SessionState::Released);
        assert!(s.leases.is_empty(), "确认死亡后才归还租约");
        assert_zero_orphans(&mgr, &lm);
        assert_eq!(spy.calls.load(Ordering::SeqCst), 1, "重试不得重复调用 hook");
        assert_eq!(
            backend.stops.load(Ordering::SeqCst),
            2,
            "重试只停未确认句柄 (恰一次)"
        );
    }

    #[test]
    fn output_target_claims_are_exclusive_and_released() {
        // W1 audit: two sessions writing the same HLS dir/RTMP URL corrupt the
        // playlist/segment namespace and cross-contaminate evidence. The claim
        // is exclusive per session and released only by the owner.
        let devices = two_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = manager_with(
            Arc::new(MockBackend),
            &devices,
            lm,
            SessionTuning::default(),
        );
        let a = mgr.create(intent_for(&devices[0])).expect("create a");
        let b = mgr.create(intent_for(&devices[1])).expect("create b");
        let plan = {
            let mut plan = crate::pipeline::PipelinePlan::self_test();
            plan.outputs = vec![crate::pipeline::OutputPlan {
                kind: crate::pipeline::OutputKind::Hls,
                video_bitrate_kbps: 6000,
                audio_bitrate_bps: 128_000,
                target: "/tmp/vbmf-output-claim-test".into(),
            }];
            plan
        };
        let claims = mgr
            .claim_output_targets(&a, std::slice::from_ref(&plan))
            .expect("first claim");
        assert_eq!(claims.len(), 1, "one output target claimed");
        mgr.sessions
            .lock()
            .unwrap()
            .get_mut(&a)
            .unwrap()
            .output_claims = claims;
        let err = mgr
            .claim_output_targets(&b, std::slice::from_ref(&plan))
            .expect_err("second session must be rejected");
        assert!(matches!(err, SessionError::ResourceConflict(_)));
        // Owner re-claim is idempotent and must not release the existing claim.
        assert!(mgr
            .claim_output_targets(&a, std::slice::from_ref(&plan))
            .is_ok());
        mgr.release_output_claims(&a);
        assert!(
            mgr.claim_output_targets(&b, &[plan]).is_ok(),
            "target is free after owner release"
        );
    }

    #[test]
    fn stop_hook_on_session_stopped_only_after_confirmed_release() {
        // Health must not be published from on_session_stopping (which runs
        // before backend.stop). A failed/fail-closed stop keeps it unpublished;
        // the retry that reaches Released publishes exactly once.
        struct StoppedSpyHook {
            stopped: std::sync::atomic::AtomicUsize,
        }
        impl SessionStopHook for StoppedSpyHook {
            fn on_session_stopping(&self, _id: &SessionId) -> Result<(), String> {
                Ok(())
            }
            fn on_session_stopped(&self, _id: &SessionId) -> Result<(), String> {
                self.stopped.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let backend = FailingBackend::new(FailAt::StopOnce);
        let mgr = manager_with(backend, &devices, lm, SessionTuning::default());
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        mgr.start(&sid).expect("start");
        let spy = Arc::new(StoppedSpyHook {
            stopped: std::sync::atomic::AtomicUsize::new(0),
        });
        mgr.register_stop_hook(&sid, spy.clone());

        mgr.stop(&sid).expect_err("first stop unconfirmed");
        assert_eq!(
            spy.stopped.load(Ordering::SeqCst),
            0,
            "failed stop must not publish Ready"
        );
        mgr.stop(&sid).expect("retry confirms release");
        assert_eq!(
            spy.stopped.load(Ordering::SeqCst),
            1,
            "confirmed release publishes exactly once"
        );
    }

    #[test]
    fn session_rt_01_stop_emits_single_released_event() {
        // 2026-12-10 audit: set_phase(Released) already emits; the old manual
        // `running -> released` emit made the reducer decrement twice.
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let (mgr, log) = manager_with_log(
            Arc::new(MockBackend),
            &devices,
            lm,
            SessionTuning::default(),
        );
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        mgr.start(&sid).expect("start");
        mgr.stop(&sid).expect("stop");
        let events = log.drain();
        let released = events
            .iter()
            .filter(
                |e| matches!(e, RuntimeEvent::SessionStateChanged { to, .. } if to == "released"),
            )
            .count();
        assert_eq!(released, 1, "stop must emit exactly one released event");
        let fold = crate::health::reduce(
            &crate::health::HealthFold::bootstrap(crate::health::AgentState::Ready),
            &events,
        );
        assert_eq!(fold.active_sessions, 0);
        assert_eq!(fold.agent, crate::health::AgentState::Ready);
    }

    #[test]
    fn session_rt_01_failed_start_releases_active_count_once() {
        // SessionCreated is emitted before lease/binding; a failed start must
        // project exactly one released so active_sessions does not leak.
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let (mgr, log) = manager_with_log(
            FailingBackend::new(FailAt::Instantiate),
            &devices,
            lm,
            SessionTuning::default(),
        );
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        let err = mgr.start(&sid).expect_err("instantiate must fail");
        assert!(matches!(err, SessionError::Pipeline(_)));
        let events = log.drain();
        let released = events
            .iter()
            .filter(
                |e| matches!(e, RuntimeEvent::SessionStateChanged { to, .. } if to == "released"),
            )
            .count();
        assert_eq!(released, 1, "failed start must release exactly once");
        let fold = crate::health::reduce(
            &crate::health::HealthFold::bootstrap(crate::health::AgentState::Ready),
            &events,
        );
        assert_eq!(fold.active_sessions, 0, "active_sessions must not leak");
    }

    #[test]
    fn session_rt_01_start_rollback_stop_failure_is_fail_closed_and_retryable() {
        // W1 audit: a rollback whose backend.stop is unconfirmed must NOT release
        // resources or mark StartFailed. It stays Stopping with pending handles;
        // the next stop() retries only the unconfirmed handle.
        let devices = two_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let backend = FailingBackend::new(FailAt::StartSecondStopOnce);
        let (mgr, log) = manager_with_log(
            backend.clone(),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        let sid = mgr
            .create(intent_for_all(&devices))
            .expect("multi-device create");
        let err = mgr.start(&sid).expect_err("second start must fail");
        assert!(matches!(err, SessionError::Pipeline(_)));

        let s = mgr.status(&sid).expect("session retained");
        assert_eq!(
            s.phase,
            SessionPhase::Stopping,
            "unconfirmed rollback keeps Stopping (retryable)"
        );
        assert!(!s.leases.is_empty(), "leases must stay held (fail-closed)");
        mgr.resources.with_inner(|reg| {
            for r in &reg.resources {
                assert_eq!(
                    r.state,
                    crate::resource::ResourceState::Allocated,
                    "allocation must stay held: {}",
                    r.name
                );
            }
        });
        assert!(!lm.health().is_empty(), "lease table still holds the claim");
        let events = log.drain();
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e,
                    RuntimeEvent::SessionStateChanged { to, .. } if to == "released"
                ))
                .count(),
            0,
            "fail-closed rollback must not project released"
        );

        mgr.stop(&sid).expect("retry confirms death and releases");
        let s = mgr.status(&sid).expect("session retained");
        assert_eq!(s.phase, SessionPhase::Released);
        assert!(s.leases.is_empty());
        assert_zero_orphans(&mgr, &lm);
        let events = log.drain();
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e,
                    RuntimeEvent::SessionStateChanged { to, .. } if to == "released"
                ))
                .count(),
            1,
            "successful retry emits exactly one released"
        );
    }

    #[test]
    fn resource_rt_01_stop_failure_multi_resource_holds_everything_fail_closed() {
        // P1-2 × 多资源: 任一 backend.stop 未确认死亡 ⇒ 全部资源保持占用
        // (宁可设备占用待人工/重试, 不可归还租约后双采)。
        let devices: Vec<DeviceInfo> = MockProviderB
            .discover()
            .expect("mock discover")
            .into_iter()
            .map(|d| d.device)
            .collect();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = manager_with(
            FailingBackend::new(FailAt::Stop),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        let sid = mgr
            .create(intent_multi(&devices))
            .expect("多资源 create 应通过");
        mgr.start(&sid).expect("多资源 start 应成功");
        assert!(mgr.stop(&sid).is_err(), "stop 注入失败应上报");
        let s = mgr.status(&sid).expect("会话保留");
        assert_eq!(s.phase, SessionPhase::Stopping);
        assert_eq!(s.state, SessionState::Running);
        assert!(!s.leases.is_empty(), "stop 失败后租约必须保持占用");
        mgr.resources.with_inner(|reg| {
            for r in &reg.resources {
                assert_eq!(
                    r.state,
                    crate::resource::ResourceState::Allocated,
                    "多资源全部保持分配 (fail-closed)"
                );
            }
        });
        assert!(!lm.health().is_empty(), "租约仍在租约表中");
    }

    #[test]
    fn session_rt_01_materialize_failure_rolls_back_everything() {
        // Round 3 P0: materialize 失败 (intent 引用未注册设备 → IdentityUnresolved) →
        // Starting 相位不得遗留 lease/reservation — 全部回滚 + StartFailed (会话保留供诊断)。
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm.clone());
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        assert!(!lm.list_active().is_empty(), "前置: create 已持有租约");
        // 人为把会话图换成引用未注册设备的 intent (绕过 create 的 Preflight,
        // 直接驱动 start 的 materialize 失败分支 — 真实失败可能: identity/binding/设备消失)。
        let mut ghost = devices[0].clone();
        ghost.device_id = Uuid::new_v4();
        mgr.sessions
            .lock()
            .unwrap()
            .get_mut(&sid)
            .unwrap()
            .session
            .graphs = intent_for(&ghost);
        let err = mgr.start(&sid).expect_err("materialize 失败应传播");
        assert!(matches!(err, SessionError::Pipeline(_)));
        // 零孤儿断言: Starting 相位不得遗留 lease/reservation。
        assert!(lm.list_active().is_empty(), "lease 必须已回滚");
        mgr.resources.with_inner(|reg| {
            for r in &reg.resources {
                assert_eq!(
                    r.state,
                    crate::resource::ResourceState::Available,
                    "reservation 必须已回滚"
                );
            }
        });
        let s = mgr.status(&sid).expect("失败会话保留供诊断");
        assert_eq!(s.phase, SessionPhase::StartFailed);
        assert!(s.pipeline.is_none());
        assert!(s.leases.is_empty());
        mgr.close(&sid).expect("失败终态 close 应成功");
    }

    /// P0-7D-4.2 (Simulation): D3 全链接线 + 新旧路径终态等价 —
    /// 真实 SessionManager 事件流 (非手工事件) 经 FanoutSink 双日志:
    /// internal drain → reduce 折叠出的观测态等价于原命令式写点语义
    /// (start 后 Capturing = 原 main.rs:1233/1488; 全释放后 Ready = 原 1274);
    /// projection drain → kind_counts 精确计数 (IdentityResolved 点亮 = 绑定验证成功点)。
    #[test]
    fn evt_int_rt_01_real_lifecycle_events_drive_agent_state_via_fanout() {
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let resources = SharedResourceRegistry::new(ResourceRegistry::derive_from_discovery(
            &port_registry_for_devices(&devices),
        ));
        let projection = Arc::new(crate::events::RuntimeEventLog::new());
        let internal = Arc::new(crate::events::RuntimeEventLog::new());
        let sink: Arc<dyn crate::events::RuntimeEventSink> = Arc::new(
            crate::events::FanoutSink::new(projection.clone(), internal.clone()),
        );
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            sink.clone(),
        )));
        // 生产级绑定 (D5: High + DeviceHandleExact) — 使 binding verify 步点亮 IdentityResolved。
        let authorizations: HashMap<Uuid, crate::resolver::BindingAuthorization> = devices
            .iter()
            .map(|d| {
                (
                    d.device_id,
                    crate::resolver::BindingAuthorization {
                        confidence: crate::resolver::Confidence::High,
                        match_kind: crate::resolver::ResolverMatch::DeviceHandleExact,
                        persistent_identity: false,
                    },
                )
            })
            .collect();
        let mgr = SessionManager::new(
            resources,
            lm.clone(),
            sup,
            Arc::new(MockBackend),
            Arc::new(devices.clone()),
            Arc::new(authorizations),
            None,
            None,
            MaterializeMode::Diagnostic,
            SessionTuning::default(),
            sink,
        );
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        mgr.start(&sid).expect("start 应成功");

        // 事件内消费: 真实事件流折叠 — 2026-12-10 复核（健康说谎）：start 成功
        // 只到 Starting（管线已启动 ≠ 采到信号）；Capturing 必须等 SignalVerified。
        // 旧断言"start 后 Capturing"正是无信号也报采集健康的来源。
        let drained = internal.drain();
        let fold = crate::health::reduce(
            &crate::health::HealthFold::bootstrap(crate::health::AgentState::Ready),
            &drained,
        );
        assert_eq!(
            fold.agent,
            crate::health::AgentState::Starting,
            "start 后只能是 Starting，等待 SignalVerified 实证"
        );
        assert_eq!(fold.active_sessions, 1);
        // 首帧 + PTS 单调实证到达（a4）→ Capturing。
        let folded_signal = crate::health::reduce(
            &fold,
            &[crate::events::RuntimeEvent::SignalVerified {
                device_id: devices[0].device_id,
                port_id: None,
            }],
        );
        assert_eq!(folded_signal.agent, crate::health::AgentState::Capturing);

        // 外送侧独立可观测: kind_counts 精确计数 (identity_resolved = 意图设备数 1;
        // 无故障类事件 — has_critical=false)。
        let proj = crate::event_projection::project(&projection.drain());
        assert_eq!(proj.kind_counts.get("identity_resolved"), Some(&1));
        assert_eq!(proj.kind_counts.get("session_created"), Some(&1));
        assert!(!proj.has_critical);

        // 释放: 折叠态回到 Ready (等价旧 1274 命令式), 活跃会话归零。
        mgr.stop(&sid).expect("stop 应成功");
        let fold2 = crate::health::reduce(&fold, &internal.drain());
        assert_eq!(fold2.active_sessions, 0);
        assert_eq!(
            fold2.agent,
            crate::health::AgentState::Ready,
            "全释放后应等价旧 1274 命令式 Ready"
        );
        mgr.close(&sid).expect("close 应成功");
        assert!(mgr.status(&sid).is_none());
    }

    /// P0-7D-4.2 (Simulation): ResourceReservationExpired 点亮 —
    /// 预留过期 (tick 驱动) 精确计数 1 + reducer 集成 (资源面运维可见降级 → Degraded)。
    #[test]
    fn evt_int_rt_01_reservation_expiry_emits_event_and_derives_degraded() {
        let devices = mock_devices();
        let lm: Arc<InMemoryLm> = Arc::new(InMemoryLm::new());
        let event_log = Arc::new(crate::events::RuntimeEventLog::new());
        let resources = SharedResourceRegistry::new(ResourceRegistry::derive_from_discovery(
            &port_registry_for_devices(&devices),
        ));
        let sup = Arc::new(Mutex::new(Supervisor::new(
            crate::supervisor::RestartPolicy::default(),
            event_log.clone(),
        )));
        let tuning = SessionTuning {
            reservation_window_ms: 20,
            ..SessionTuning::default()
        };
        let mgr = SessionManager::new(
            resources,
            lm.clone(),
            sup,
            Arc::new(MockBackend),
            Arc::new(devices.clone()),
            Arc::new(HashMap::new()),
            None,
            None,
            MaterializeMode::Diagnostic,
            tuning,
            event_log.clone(),
        );
        let sid = mgr.create(intent_for(&devices[0])).expect("create 应通过");
        std::thread::sleep(std::time::Duration::from_millis(40));
        mgr.tick();
        assert_eq!(
            mgr.status(&sid).expect("会话保留").phase,
            SessionPhase::Terminated
        );

        let drained = event_log.drain();
        let proj = crate::event_projection::project(&drained);
        // 单设备意图 × 1 端口 = 1 份 claim → 恰 1 条过期事件 (无噪声)。
        assert_eq!(
            proj.kind_counts.get("resource_reservation_expired"),
            Some(&1)
        );
        // reducer 集成: 资源面降级仍可观测 (Degraded 告警保留), 但 Terminated
        // 会话必须经一次 released 投影归还 active_sessions（2026-12-10 审计：
        // 旧语义把它永久计为活跃，/health 会永远停在 Degraded/Capturing）。
        let fold = crate::health::reduce(
            &crate::health::HealthFold::bootstrap(crate::health::AgentState::Ready),
            &drained,
        );
        assert_eq!(fold.agent, crate::health::AgentState::Degraded);
        assert_eq!(fold.active_sessions, 0);
    }

    // ── A2-8-02-E: 停止生命周期 hook 缝 ────────────────────────────────────

    /// 间谍 hook：计数 + 可注入失败。
    struct SpyStopHook {
        calls: std::sync::atomic::AtomicUsize,
        fail: bool,
        seen: std::sync::Mutex<Vec<SessionId>>,
    }
    impl SessionStopHook for SpyStopHook {
        fn on_session_stopping(&self, id: &SessionId) -> Result<(), String> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.seen.lock().unwrap().push(*id);
            if self.fail {
                Err("注入: hook 失败".into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn session_rt_01_stop_hook_called_before_release_and_failure_does_not_truncate() {
        // A2-8-02-E 四场景之④: hook 失败**不截断**停止/释放链——会话仍
        // 走完 Input 停止 + 资源释放 + Released（沿"stop 失败不截断"原则）。
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm);
        let spy = Arc::new(SpyStopHook {
            calls: std::sync::atomic::AtomicUsize::new(0),
            fail: true, // 注入 hook 失败
            seen: Default::default(),
        });
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        mgr.register_stop_hook(&sid, spy.clone());
        mgr.start(&sid).expect("start");
        mgr.stop(&sid).expect("hook 失败仍必须完成停止链（不截断）");
        assert_eq!(
            spy.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "hook 恰被调用一次"
        );
        assert_eq!(*spy.seen.lock().unwrap(), vec![sid], "携带正确 SessionId");
        assert_eq!(
            mgr.status(&sid).unwrap().phase,
            SessionPhase::Released,
            "释放链未被 hook 失败截断"
        );
    }

    #[test]
    fn session_rt_01_stop_hook_success_path_no_residue() {
        // 场景①③: 正常路径 hook 成功——Released 后零残留（inputs 清空
        // 语义经 Released 断言; program 资源残留由 runtime 侧测试证明）。
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm);
        let spy = Arc::new(SpyStopHook {
            calls: std::sync::atomic::AtomicUsize::new(0),
            fail: false,
            seen: Default::default(),
        });
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        mgr.register_stop_hook(&sid, spy.clone());
        mgr.start(&sid).expect("start");
        mgr.stop(&sid).expect("stop");
        assert_eq!(spy.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(mgr.status(&sid).unwrap().phase, SessionPhase::Released);
        // 已释放会话再 stop → InvalidTransition（double-stop 防护不因 hook 改变）。
        assert!(matches!(
            mgr.stop(&sid),
            Err(SessionError::InvalidTransition(_))
        ));
    }

    #[test]
    fn session_rt_01_stop_hooks_session_scoped_multi_session_regression() {
        // 第八轮终裁 E-4/E-5: **Session-scoped 关联表**——两个并发 Session
        // 各自注册 hook; A 停止只调用 A 的 hook（B 的 program 语义完整
        // 保留=Running 不受牵连）; A Released 后条目移除, B 条目保留至
        // B 停止后清空。原单槽缺陷（第二注册覆盖第一, A 的 program 资源
        // 永不 teardown=G1 多 Session 复现）在此回归锁死。
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm);
        // 各占一设备（避免资源冲突）; hook 语义与输入数无关。
        let sid_a = mgr.create(intent_for_all(&devices[..1])).expect("create A");
        let sid_b = mgr.create(intent_for_all(&devices[1..])).expect("create B");
        mgr.start(&sid_a).expect("start A");
        mgr.start(&sid_b).expect("start B");
        let spy_a = Arc::new(SpyStopHook {
            calls: std::sync::atomic::AtomicUsize::new(0),
            fail: false,
            seen: Default::default(),
        });
        let spy_b = Arc::new(SpyStopHook {
            calls: std::sync::atomic::AtomicUsize::new(0),
            fail: false,
            seen: Default::default(),
        });
        mgr.register_stop_hook(&sid_a, spy_a.clone());
        mgr.register_stop_hook(&sid_b, spy_b.clone());
        assert_eq!(mgr.stop_hooks_len(), 2);

        mgr.stop(&sid_a).expect("stop A");
        assert_eq!(
            spy_a.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "A 的 hook 恰被调用"
        );
        assert_eq!(*spy_a.seen.lock().unwrap(), vec![sid_a]);
        assert_eq!(
            spy_b.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "B 的 hook 不被 A 的停止触发（E-4）"
        );
        assert_eq!(
            mgr.status(&sid_b).unwrap().phase,
            SessionPhase::Running,
            "B 会话完整保留（A 停止零牵连）"
        );
        assert_eq!(
            mgr.stop_hooks_len(),
            1,
            "A Released 后条目移除, B 条目保留（E-5）"
        );

        mgr.stop(&sid_b).expect("stop B");
        assert_eq!(spy_b.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(*spy_b.seen.lock().unwrap(), vec![sid_b]);
        assert_eq!(mgr.stop_hooks_len(), 0, "全停后关联表清空（零引用残留）");
    }

    #[test]
    fn session_rt_01_supervisor_factory_spawns_in_starting_and_stop_hook_runs_first() {
        // P0-3: 生产监督体必须在 start 的 Starting 窗口创建（该相位 stop 被
        // 白名单拒绝 ⇒ 不会与并发 stop 竞态），且 stop hook 必须先于
        // backend.stop 执行（先停监督，再拆管线/释放租约）。
        struct HookOrderBackend {
            hook_called: Arc<AtomicBool>,
            expect_hook_first: bool,
            stops: AtomicU64,
            instances: AtomicU64,
        }
        impl MediaBackend for HookOrderBackend {
            fn instantiate(
                &self,
                _plan: &crate::pipeline::PipelinePlan,
            ) -> Result<PipelineHandle, crate::pipeline::PipelineError> {
                let n = self.instances.fetch_add(1, Ordering::SeqCst);
                Ok(PipelineHandle(300 + n))
            }
            fn start(
                &self,
                _handle: &PipelineHandle,
            ) -> Result<(), crate::pipeline::PipelineError> {
                Ok(())
            }
            fn stop(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
                if self.expect_hook_first {
                    assert!(
                        self.hook_called.load(Ordering::SeqCst),
                        "backend.stop 必须在 stop hook 之后执行"
                    );
                }
                self.stops.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            fn recover(
                &self,
                _handle: &PipelineHandle,
            ) -> Result<(), crate::pipeline::PipelineError> {
                Ok(())
            }
            fn observe(
                &self,
                _handle: &PipelineHandle,
            ) -> Vec<crate::pipeline_events::PipelineBusEvent> {
                Vec::new()
            }
        }

        struct MarkerHook {
            called: Arc<AtomicBool>,
        }
        impl SessionStopHook for MarkerHook {
            fn on_session_stopping(&self, _id: &SessionId) -> Result<(), String> {
                self.called.store(true, Ordering::SeqCst);
                Ok(())
            }
        }
        struct SpyFactory {
            phase_seen: Arc<Mutex<Option<SessionPhase>>>,
            hook_called: Arc<AtomicBool>,
            fail: bool,
        }
        impl SessionSupervisorFactory for SpyFactory {
            fn spawn(
                &self,
                session: &MediaSession,
                _resources: &SharedResourceRegistry,
            ) -> Result<Option<Arc<dyn SessionStopHook>>, String> {
                *self.phase_seen.lock().unwrap() = Some(session.phase);
                if self.fail {
                    return Err("injected supervision failure".into());
                }
                Ok(Some(Arc::new(MarkerHook {
                    called: self.hook_called.clone(),
                })))
            }
        }

        let devices = mock_devices();
        let lm = Arc::new(InMemoryLm::new());
        let hook_called = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(HookOrderBackend {
            hook_called: hook_called.clone(),
            expect_hook_first: true,
            stops: AtomicU64::new(0),
            instances: AtomicU64::new(0),
        });
        let mgr = manager_with(
            backend.clone(),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        let phase_seen = Arc::new(Mutex::new(None));
        mgr.set_supervisor_factory(Arc::new(SpyFactory {
            phase_seen: phase_seen.clone(),
            hook_called: hook_called.clone(),
            fail: false,
        }));

        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        mgr.start(&sid).expect("start");
        assert_eq!(
            *phase_seen.lock().unwrap(),
            Some(SessionPhase::Starting),
            "监督工厂只能在 Starting 窗口创建（无并发 stop 竞态）"
        );
        assert_eq!(mgr.status(&sid).unwrap().phase, SessionPhase::Running);
        assert_eq!(mgr.stop_hooks_len(), 1, "工厂 hook 已与会话绑定");

        mgr.stop(&sid).expect("stop");
        assert!(hook_called.load(Ordering::SeqCst), "stop 必须调用监督 hook");
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
        assert_eq!(mgr.stop_hooks_len(), 0, "stop 后 hook 条目移除");
    }

    #[test]
    fn session_rt_01_supervisor_factory_failure_rolls_back_start() {
        // 无监督 = 不发布 Running：工厂失败必须走既有逆序回滚（停管线、
        // 释放 allocation/lease），会话落 StartFailed，绝不留下孤儿。
        struct FailFactory;
        impl SessionSupervisorFactory for FailFactory {
            fn spawn(
                &self,
                _session: &MediaSession,
                _resources: &SharedResourceRegistry,
            ) -> Result<Option<Arc<dyn SessionStopHook>>, String> {
                Err("injected supervision failure".into())
            }
        }

        let devices = mock_devices();
        let lm = Arc::new(InMemoryLm::new());
        let backend = FailingBackend::new(FailAt::Never);
        let mgr = manager_with(
            backend.clone(),
            &devices,
            lm.clone(),
            SessionTuning::default(),
        );
        mgr.set_supervisor_factory(Arc::new(FailFactory));
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        let error = mgr.start(&sid).expect_err("start must fail closed");
        assert!(
            matches!(error, SessionError::BackendUnavailable(ref reason) if reason.contains("supervision")),
            "unexpected error: {error}"
        );
        let status = mgr.status(&sid).expect("session remains for close");
        assert_eq!(status.phase, SessionPhase::StartFailed);
        assert!(status.pipeline.is_none(), "失败会话不得投影活动管线");
        assert!(status.inputs.is_empty());
        assert!(
            !lm.is_valid(&devices[0].device_id),
            "工厂失败回滚必须释放租约"
        );
        assert_eq!(
            backend.stops.load(Ordering::SeqCst),
            1,
            "已 start 的管线必须被逆序回滚停止"
        );
        assert_eq!(mgr.stop_hooks_len(), 0, "失败路径不得留下 hook 条目");
    }

    #[test]
    fn session_rt_01_tick_renews_lease_while_start_is_in_flight() {
        // 2026-12-10: Starting 必须在续租相位内。start 可合法超过 TTL
        // （设备争用/慢状态切换），不续租会让 lease 先过期并被 health()
        // 清扫，另一端 acquire 成功后与仍在启动的管线双采。
        use std::sync::Condvar;

        struct BlockingStartBackend {
            started: Arc<(Mutex<bool>, Condvar)>,
            release: Arc<(Mutex<bool>, Condvar)>,
        }
        impl MediaBackend for BlockingStartBackend {
            fn instantiate(
                &self,
                _plan: &crate::pipeline::PipelinePlan,
            ) -> Result<PipelineHandle, crate::pipeline::PipelineError> {
                Ok(PipelineHandle(400))
            }
            fn start(
                &self,
                _handle: &PipelineHandle,
            ) -> Result<(), crate::pipeline::PipelineError> {
                {
                    let mut started = self.started.0.lock().unwrap();
                    *started = true;
                    self.started.1.notify_all();
                }
                let mut released = self.release.0.lock().unwrap();
                while !*released {
                    released = self.release.1.wait(released).unwrap();
                }
                Ok(())
            }
            fn stop(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
                Ok(())
            }
            fn recover(
                &self,
                _handle: &PipelineHandle,
            ) -> Result<(), crate::pipeline::PipelineError> {
                Ok(())
            }
            fn observe(
                &self,
                _handle: &PipelineHandle,
            ) -> Vec<crate::pipeline_events::PipelineBusEvent> {
                Vec::new()
            }
        }

        let devices = mock_devices();
        let device_id = devices[0].device_id;
        let lm = Arc::new(InMemoryLm::new());
        let backend = Arc::new(BlockingStartBackend {
            started: Arc::new((Mutex::new(false), Condvar::new())),
            release: Arc::new((Mutex::new(false), Condvar::new())),
        });
        let tuning = SessionTuning {
            default_lease_ttl: Duration::from_millis(300),
            lease_renew_window: Duration::from_millis(250),
            ..SessionTuning::default()
        };
        let mgr = Arc::new(manager_with(backend.clone(), &devices, lm.clone(), tuning));
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        let runner = {
            let mgr = mgr.clone();
            std::thread::spawn(move || mgr.start(&sid))
        };
        {
            let (lock, wake) = &*backend.started;
            let mut started = lock.lock().unwrap();
            while !*started {
                started = wake.wait(started).unwrap();
            }
        }
        assert_eq!(
            mgr.status(&sid).unwrap().phase,
            SessionPhase::Starting,
            "start 已进入 Starting"
        );
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            !lm.is_valid(&device_id),
            "前置: 超过 TTL 后租约已过期（尚未被清扫）"
        );
        mgr.tick();
        assert!(
            lm.is_valid(&device_id),
            "Starting 会话的租约必须在 tick 中续期（否则与仍在启动的管线双采）"
        );
        {
            let (lock, wake) = &*backend.release;
            *lock.lock().unwrap() = true;
            wake.notify_all();
        }
        runner.join().unwrap().expect("start completes");
        mgr.stop(&sid).expect("stop");
    }

    #[test]
    fn session_rt_01_close_path_clears_stop_hook_entry() {
        // 第九轮 E-6: close 是独立终态路径（异常终态 Terminated/
        // ProvisioningFailed/BindingFailed/StartFailed 不经 stop）——
        // 不变量: **任何 close(id) ⇒ hook 条目不存在**（防御性兜底: 即使
        // 终态前残留注册, close 后 Runtime 引用零滞留）。
        let devices = two_devices();
        let lm = Arc::new(InMemoryLm::new());
        let mgr = mock_manager(&devices, lm);
        let sid = mgr.create(intent_for_all(&devices)).expect("create");
        mgr.start(&sid).expect("start");
        mgr.stop(&sid).expect("stop（正常路径 hook 已移除）");
        // 模拟异常/防御性残留: 终态后仍有注册（如外部误注册或未走 stop 的
        // 终态路径）——close 必须清除。
        mgr.register_stop_hook(
            &sid,
            Arc::new(SpyStopHook {
                calls: std::sync::atomic::AtomicUsize::new(0),
                fail: false,
                seen: Default::default(),
            }),
        );
        assert_eq!(mgr.stop_hooks_len(), 1, "前置: 残留条目在");
        mgr.close(&sid).expect("close（Released 终态）");
        assert_eq!(
            mgr.stop_hooks_len(),
            0,
            "E-6: close 后 hook 条目必不存在（零 Runtime 引用滞留）"
        );
        assert!(mgr.status(&sid).is_none(), "会话已从表移除");
    }

    // ── W2-LIFECYCLE-01：Starting 取消 / 有界等待 / 迟到成功栅栏 ─────────────

    #[test]
    fn w2_lifecycle_start_timeout_does_not_publish_running_and_keeps_resources() {
        let devices = mock_devices();
        let device_id = devices[0].device_id;
        let lm = Arc::new(InMemoryLm::new());
        let backend = BlockingStartBackend::new();
        let tuning = SessionTuning {
            start_timeout: Duration::from_millis(80),
            start_cancel_wait: Duration::from_millis(40),
            ..SessionTuning::default()
        };
        let mgr = manager_with(backend.clone(), &devices, lm.clone(), tuning);
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        let err = mgr.start(&sid).expect_err("blocked start must time out");
        assert!(matches!(err, SessionError::StartTimedOut(_)), "{err:?}");
        backend.wait_entered();

        let status = mgr.status(&sid).expect("status");
        assert_eq!(status.phase, SessionPhase::Starting);
        assert!(
            status.pipeline.is_none(),
            "timed-out start must not publish Running"
        );
        assert!(
            status.inputs.is_empty(),
            "timed-out start must not expose handles"
        );
        assert!(lm.is_valid(&device_id), "lease must remain held");
        mgr.resources.with_inner(|reg| {
            assert!(
                reg.resources
                    .iter()
                    .all(|r| r.state == crate::resource::ResourceState::Allocated),
                "allocation must remain held while backend.start is unresolved"
            );
        });

        // Stop during Starting is a cancellation request, not a release: the
        // backend has not confirmed death yet, so this must be StopPending and
        // every resource must stay owned.
        let stop_err = mgr.stop(&sid).expect_err("blocked start cannot stop yet");
        assert!(
            matches!(stop_err, SessionError::StopPending),
            "{stop_err:?}"
        );
        assert_eq!(mgr.status(&sid).unwrap().phase, SessionPhase::Starting);
        assert!(
            lm.is_valid(&device_id),
            "StopPending must not release the lease"
        );
        mgr.resources.with_inner(|reg| {
            assert!(
                reg.resources
                    .iter()
                    .all(|r| r.state == crate::resource::ResourceState::Allocated),
                "StopPending must not release allocation"
            );
        });

        // Late success arrives after the bounded wait: it must be fenced by
        // cancellation and cleaned via confirmed teardown, never Running.
        backend.release();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut phase = mgr.status(&sid).unwrap().phase;
        while phase != SessionPhase::Released && std::time::Instant::now() < deadline {
            mgr.tick();
            phase = mgr.status(&sid).unwrap().phase;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            phase,
            SessionPhase::Released,
            "late success must be canceled"
        );
        let status = mgr.status(&sid).expect("released session");
        assert!(status.pipeline.is_none());
        assert!(status.inputs.is_empty());
        assert!(
            !lm.is_valid(&device_id),
            "canceled start must release the lease"
        );
        mgr.resources.with_inner(|reg| {
            assert!(
                reg.resources
                    .iter()
                    .all(|r| r.state == crate::resource::ResourceState::Available),
                "canceled start must release allocation"
            );
        });
        assert_eq!(
            backend.stops.load(Ordering::SeqCst),
            1,
            "canceled late start must go through confirmed backend.stop"
        );
        mgr.close(&sid).expect("close released session");
    }

    #[test]
    fn w2_lifecycle_duplicate_stop_during_starting_is_idempotent_after_teardown() {
        let devices = mock_devices();
        let device_id = devices[0].device_id;
        let lm = Arc::new(InMemoryLm::new());
        let backend = BlockingStartBackend::new();
        let tuning = SessionTuning {
            start_timeout: Duration::from_secs(5),
            start_cancel_wait: Duration::from_secs(5),
            ..SessionTuning::default()
        };
        let mgr = Arc::new(manager_with(backend.clone(), &devices, lm.clone(), tuning));
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        let start = {
            let mgr = mgr.clone();
            std::thread::spawn(move || mgr.start(&sid))
        };
        backend.wait_entered();

        let stop1 = {
            let mgr = mgr.clone();
            std::thread::spawn(move || mgr.stop(&sid))
        };
        let stop2 = {
            let mgr = mgr.clone();
            std::thread::spawn(move || mgr.stop(&sid))
        };
        // Both stops must have recorded cancellation and be waiting, not
        // releasing resources while backend.start is still in flight.
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(mgr.status(&sid).unwrap().phase, SessionPhase::Starting);
        assert!(lm.is_valid(&device_id));

        backend.release();
        let start_result = start.join().expect("start thread");
        assert!(
            matches!(start_result, Err(SessionError::StartCancelled)),
            "late start must be canceled: {start_result:?}"
        );
        assert!(stop1.join().expect("stop1").is_ok());
        assert!(stop2.join().expect("stop2").is_ok());
        assert_eq!(mgr.status(&sid).unwrap().phase, SessionPhase::Released);
        assert_eq!(
            backend.stops.load(Ordering::SeqCst),
            1,
            "duplicate stop must not double-run backend.stop"
        );
        assert!(!lm.is_valid(&device_id));
        mgr.close(&sid).expect("close released session");
    }

    #[test]
    fn w2_lifecycle_tick_does_not_expire_or_release_a_slow_starting_session() {
        let devices = mock_devices();
        let device_id = devices[0].device_id;
        let lm = Arc::new(InMemoryLm::new());
        let backend = BlockingStartBackend::new();
        let tuning = SessionTuning {
            // Reservation/lease windows deliberately shorter than the blocked
            // backend.start: Starting must be excluded from expiry cleanup.
            default_lease_ttl: Duration::from_millis(80),
            lease_renew_window: Duration::from_millis(60),
            reservation_window_ms: 20,
            start_timeout: Duration::from_secs(5),
            ..SessionTuning::default()
        };
        let mgr = Arc::new(manager_with(backend.clone(), &devices, lm.clone(), tuning));
        let sid = mgr.create(intent_for(&devices[0])).expect("create");
        let start = {
            let mgr = mgr.clone();
            std::thread::spawn(move || mgr.start(&sid))
        };
        backend.wait_entered();
        std::thread::sleep(Duration::from_millis(120));
        for _ in 0..3 {
            mgr.tick();
        }
        assert_eq!(
            mgr.status(&sid).unwrap().phase,
            SessionPhase::Starting,
            "tick must not terminate a slow Starting session"
        );
        assert!(
            lm.is_valid(&device_id),
            "tick must renew the lease while Starting"
        );

        backend.release();
        start
            .join()
            .expect("start thread")
            .expect("start completes");
        assert_eq!(mgr.status(&sid).unwrap().phase, SessionPhase::Running);
        mgr.stop(&sid).expect("stop running session");
        assert!(!lm.is_valid(&device_id));
    }
}
