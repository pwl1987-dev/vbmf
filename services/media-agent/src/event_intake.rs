//! A2-8-03-01-B/C（R44 §5/§8）: internal 事件平面**单一 destructive-drain
//! 边界** + Custody 生产接线。
//!
//! 裁决方向（R44）: 「一个事实消费点完成事件取得, 然后做非破坏性 fan-out /
//! fold」——**禁** Custody 自行 drain internal_log 与既有 watchdog 消费者抢
//! 事件（否则 G-1 从"未接线"变成"多消费者抢事件"，反而制造新的数据一致性
//! 故障）。
//!
//! 边界语义:
//! - 本类型持有 internal 平面 [`RuntimeEventLog`] 的共享句柄, 是**唯一**调用
//!   `drain()` 的生产消费点（组合根经 bootstrap 构造共享单实例——BS-01;
//!   生产 watchdog 线程不再直接持有 internal log——组合根接线级唯一
//!   drain ownership, 非 Rust 类型系统绝对封锁[R45 复核纠偏: Bootstrap
//!   Context.internal_log 仍 pub, 强类型封锁留后续治理轮, 不为形式漂亮
//!   重构已过 Gate 的接线]);
//! - 各周期驱动器（ingest / execution group watchdog tick——watchdog 退化为
//!   周期驱动器, 不再是事件事实的唯一所有者）经 [`InternalEventIntake::consume`]
//!   取得本 tick 批次并做**本地** fold（health reduce / fault_trigger——调用方
//!   间分区语义与既有行为一致, 零变化）;
//! - 边界内对同一 drained 批次做非破坏性 fan-out: custody 生产桥
//!   （`observations_from_events`, A2-7 冻结提取规则: echo 排除 / nil 拒收 /
//!   只提取 PipelineFault）**全量恰一次累积**——任意驱动器先 drain 都不丢
//!   custody 事实（G-1 拓扑硬约束的闭合点）。
//!
//! 红线（A2-7 七不 + R44 §9/§10）:
//! - 累积**只增不改**; 不 advance 三 Master（advance 零触发维持）; 不建第二
//!   SoT（归因消费时装配——`attribute_failures`/`custody_snapshot` 语义零放宽）;
//! - 身份缺失（nil）不归因 fail-closed——identity correlation 防线不动;
//! - [`RuntimeEventLog`] 契约（P1-3 FIFO / 两级丢弃 / 丢弃计数 / fail-closed）
//!   零触碰——本模块只消费不改日志。
//!
//! 消费面状态: 03-01-D/E/F（FailureDomain 生产消费 / Supervisor 接线）待
//! 真实测试结果后另行裁决——本轮仅暴露 [`InternalEventIntake::observations`]
//! 只读访问, 不新增生产消费者。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use crate::custody::{observations_from_events, CustodyObservations};
use crate::events::{RuntimeEvent, RuntimeEventLog};
use uuid::Uuid;

/// W2-EVENT-01: identity-scoped non-destructive fan-out. The intake stays the
/// sole destructive drain owner; every drained batch is copied to subscribers
/// whose scope matches the event's canonical identity. A consumer never steals
/// another session's evidence.
#[derive(Debug)]
struct Subscriber {
    all: bool,
    device: Option<Uuid>,
    tx: SyncSender<RuntimeEvent>,
}

/// Bounded per-subscriber queue: a permanently stuck consumer must not grow
/// memory without limit. Drops are counted (and logged at powers of two), never
/// silently pretended as delivered.
const SUBSCRIBER_QUEUE_CAPACITY: usize = 4096;
static SUBSCRIBER_EVENT_DROPS: AtomicU64 = AtomicU64::new(0);

/// Total events dropped because a subscriber queue stayed full.
pub fn subscriber_event_drops() -> u64 {
    SUBSCRIBER_EVENT_DROPS.load(Ordering::Relaxed)
}

/// One subscription queue. The guard performs deterministic unsubscribe; a
/// dropped receiver without a guard is also pruned on the next route.
#[derive(Debug)]
pub struct EventSubscription {
    id: u64,
    rx: Receiver<RuntimeEvent>,
}

impl EventSubscription {
    /// Drain only this subscriber's queue (non-destructive to the shared log).
    pub fn drain(&self) -> Vec<RuntimeEvent> {
        self.rx.try_iter().collect()
    }

    /// Subscription id for [`SubscriptionGuard`].
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// RAII unsubscribe: a watchdog/reducer thread that exits can never keep a
/// queue receiving events for a dead generation.
#[derive(Debug)]
pub struct SubscriptionGuard {
    intake: Arc<Mutex<InternalEventIntake>>,
    id: u64,
}

impl SubscriptionGuard {
    pub fn new(intake: Arc<Mutex<InternalEventIntake>>, id: u64) -> Self {
        Self { intake, id }
    }
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        let mut guard = self
            .intake
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.unsubscribe(self.id);
    }
}

fn event_device(ev: &RuntimeEvent) -> Option<Uuid> {
    match ev {
        // Upstream canonical faults carry the device identity in `pipeline`
        // (watchdog ingest: EventSource::Upstream + device_uuid).
        RuntimeEvent::PipelineFault { pipeline, .. } => Some(*pipeline),
        RuntimeEvent::HardwareFault { device_id, .. }
        | RuntimeEvent::AmbiguousIdentity { device_id, .. }
        | RuntimeEvent::SignalVerified { device_id, .. }
        | RuntimeEvent::LeaseGranted { device_id, .. }
        | RuntimeEvent::SourceMaterialized { device_id, .. }
        | RuntimeEvent::IdentityResolved { device_id, .. }
        | RuntimeEvent::LoopbackVerified { device_id, .. } => Some(*device_id),
        _ => None,
    }
}

impl Subscriber {
    fn matches(&self, ev: &RuntimeEvent) -> bool {
        if self.all {
            return true;
        }
        // Preserve the supervisor's historical unattributed-fault fallback:
        // nil-identity PipelineFault/HardwareFault has no owner and may match
        // any device-scoped watchdog (fault_trigger_from_events does the same).
        match ev {
            RuntimeEvent::PipelineFault { pipeline, .. } if *pipeline == Uuid::nil() => true,
            RuntimeEvent::HardwareFault { device_id, .. } if *device_id == Uuid::nil() => true,
            _ => match (&self.device, event_device(ev)) {
                (Some(scope), Some(device)) => *scope == device,
                _ => false,
            },
        }
    }
}

/// internal 平面唯一事实消费边界（见模块文档）。线程安全经组合根
/// `Arc<Mutex<InternalEventIntake>>` 装配（各驱动器 tick 短临界区）。
#[derive(Debug)]
pub struct InternalEventIntake {
    log: Arc<RuntimeEventLog>,
    custody: CustodyObservations,
    subscribers: HashMap<u64, Subscriber>,
    next_subscriber: u64,
}

impl InternalEventIntake {
    /// 以 internal 平面日志句柄构造（bootstrap 唯一构造源; 共享单实例）。
    pub fn new(log: Arc<RuntimeEventLog>) -> Self {
        Self {
            log,
            custody: observations_from_events(&[]),
            subscribers: HashMap::new(),
            next_subscriber: 1,
        }
    }

    /// Subscribe to every event (global agent_state reducer).
    pub(crate) fn subscribe_all(&mut self) -> EventSubscription {
        self.subscribe(true, None)
    }

    /// Subscribe to canonical events carrying this device identity.
    /// Only the GStreamer ingest watchdog uses per-device scope; other builds
    /// still compile this module (global reducer uses `subscribe_all`).
    #[allow(dead_code)]
    pub(crate) fn subscribe_device(&mut self, device: Uuid) -> EventSubscription {
        self.subscribe(false, Some(device))
    }

    fn subscribe(&mut self, all: bool, device: Option<Uuid>) -> EventSubscription {
        let (tx, rx) = std::sync::mpsc::sync_channel(SUBSCRIBER_QUEUE_CAPACITY);
        let id = self.next_subscriber;
        self.next_subscriber = self.next_subscriber.wrapping_add(1);
        self.subscribers.insert(id, Subscriber { all, device, tx });
        EventSubscription { id, rx }
    }

    pub(crate) fn unsubscribe(&mut self, id: u64) {
        self.subscribers.remove(&id);
    }

    /// **唯一 drain 入口**: 排空 internal 平面 → 按身份 fan-out 到订阅队列
    /// （全局 reducer 收全量; 每设备 watchdog 只收本设备事件）→ 边界内
    /// custody 全量恰一次累积 → 返回 drained 批次（兼容既有调用方; 订阅者
    /// 应从自己的队列读取，避免双消费）。
    pub fn consume(&mut self) -> Vec<RuntimeEvent> {
        let drained = self.log.drain();
        self.route(&drained);
        let batch = observations_from_events(&drained);
        self.custody.failures.extend(batch.failures);
        drained
    }

    fn route(&mut self, drained: &[RuntimeEvent]) {
        let mut dead = Vec::new();
        for (id, subscriber) in &self.subscribers {
            for ev in drained {
                if !subscriber.matches(ev) {
                    continue;
                }
                match subscriber.tx.try_send(ev.clone()) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        let dropped = SUBSCRIBER_EVENT_DROPS.fetch_add(1, Ordering::Relaxed) + 1;
                        if dropped.is_power_of_two() {
                            tracing::error!(
                                subscriber = *id,
                                dropped,
                                "event subscriber queue full; event dropped (consumer stalled)"
                            );
                        }
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        dead.push(*id);
                        break;
                    }
                }
            }
        }
        for id in dead {
            self.subscribers.remove(&id);
        }
    }

    /// custody 累积观测的只读访问（累积只增不改; 03-01-D/E/F 生产消费面
    /// 后续裁决——本轮仅暴露, 不新增消费者）。
    pub fn observations(&self) -> &CustodyObservations {
        &self.custody
    }
}

impl Default for InternalEventIntake {
    fn default() -> Self {
        Self::new(Arc::new(RuntimeEventLog::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custody::attribute_failures;
    use crate::events::{EventSource, FanoutSink, RuntimeEventSink};
    use crate::program::{AudioMaster, MasterJoinResult, VideoMaster};
    use crate::supervisor::{fault_trigger_from_events, RestartPolicy, Supervisor};
    use uuid::Uuid;

    /// 边界即唯一 drain 实现: consume 后 log 排空; 返回批次供调用方本地
    /// fold——非破坏性（custody 与调用方看到同一批, 互不抢事件）; 非故障
    /// 事件零累积。
    #[test]
    fn intake_01_sole_drain_owner_returns_batch_to_caller() {
        let log = Arc::new(RuntimeEventLog::new());
        let mut intake = InternalEventIntake::new(log.clone());
        log.push(RuntimeEvent::SignalVerified {
            device_id: Uuid::new_v4(),
            port_id: None,
        });
        let batch = intake.consume();
        assert_eq!(batch.len(), 1);
        assert!(
            log.is_empty(),
            "consume 即唯一 drain 点（生产面不再有第二 drain 调用方）"
        );
        assert!(intake.observations().failures.is_empty());
    }

    /// 多驱动器共用同一边界（组合根共享单实例的仿真）: 事件按到达顺序被
    /// 先 tick 的驱动者取得, 但 custody 在边界内对每个 drained 批次恰一次
    /// 累积——全量零丢失、零重复（echo / nil 拒收, 非故障 kind 忽略）。
    #[test]
    fn intake_02_custody_accumulates_exactly_once_across_drivers() {
        let log = Arc::new(RuntimeEventLog::new());
        let mut intake = InternalEventIntake::new(log.clone());
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();

        log.push(RuntimeEvent::PipelineFault {
            pipeline: a,
            summary: "driver1 窗口故障".into(),
            retryable: true,
        });
        log.push(RuntimeEvent::HealthChanged {
            from: "x".into(),
            to: "y".into(),
        });
        assert_eq!(intake.consume().len(), 2);
        assert_eq!(intake.observations().failures.len(), 1);

        log.push(RuntimeEvent::PipelineFault {
            pipeline: b,
            summary: "driver2 窗口故障".into(),
            retryable: true,
        });
        log.push(RuntimeEvent::PipelineFault {
            pipeline: a,
            summary: crate::supervisor::RESTART_ECHO_SUMMARY.into(),
            retryable: true,
        });
        log.push(RuntimeEvent::PipelineFault {
            pipeline: Uuid::nil(),
            summary: "pipeline error: unattributed".into(),
            retryable: true,
        });
        assert_eq!(intake.consume().len(), 3);
        assert!(
            intake.consume().is_empty(),
            "drain 破坏性: 已消费批次不重复"
        );

        let failures = &intake.observations().failures;
        assert_eq!(
            failures.len(),
            2,
            "恰两次累积（echo 回声排除 + nil 未归属拒收 + 非故障 kind 忽略）"
        );
        assert!(failures.iter().any(|f| f.pipeline_id == a));
        assert!(failures.iter().any(|f| f.pipeline_id == b));
    }

    /// 03-01-A+B+C 生产链全闭环: `Supervisor::ingest`（携带 canonical 设备
    /// 身份）→ FanoutSink 双写 → internal 平面唯一 drain 边界 → custody 全量
    /// 恰一次累积 → 归因（本设备双路 failed / 他设备零污染）→ custody_snapshot
    /// FAILED; fault_trigger 身份精度（归属设备触发 / 他设备零误触 / echo 不
    /// 自激）; 投影面不受内消费破坏（D3 双日志）。
    #[test]
    fn intake_03_production_chain_identity_reaches_custody() {
        let projection = Arc::new(RuntimeEventLog::new());
        let internal = Arc::new(RuntimeEventLog::new());
        let sink: Arc<dyn RuntimeEventSink> =
            Arc::new(FanoutSink::new(projection.clone(), internal.clone()));
        let mut sup = Supervisor::new(RestartPolicy::default(), sink);
        let dev = Uuid::new_v4();
        let other = Uuid::new_v4();

        // Supervisor 决策回声（report_failure 产 RESTART_ECHO_SUMMARY）+
        // 携带身份的生产上游故障（03-01-A: 身份不再在 mapper 边界丢失）。
        sup.register(dev);
        sup.report_failure(&dev, None, None).unwrap();
        let _ = sup.ingest(
            EventSource::Upstream,
            dev,
            "pipeline error: upstream decode",
        );

        let mut intake = InternalEventIntake::new(internal.clone());
        let batch = intake.consume();
        assert_eq!(batch.len(), 2, "echo + 真实故障 双双到达内平面");
        assert!(
            fault_trigger_from_events(&batch, dev),
            "归属设备触发（echo 被谓词排除）"
        );
        assert!(
            !fault_trigger_from_events(&batch, other),
            "身份化故障不误触他设备（03-01-A 精度）"
        );

        // custody: 恰一条（echo 排除）, 携带 canonical 设备身份。
        let obs = intake.observations();
        assert_eq!(obs.failures.len(), 1);
        assert_eq!(obs.failures[0].pipeline_id, dev);

        // 归因闭环: 本设备双路 failed; 他设备零污染（identity correlation 不放宽）。
        let attributed = attribute_failures(dev, &obs.failures);
        assert!(attributed.video_failed && attributed.audio_failed);
        let other_view = attribute_failures(other, &obs.failures);
        assert!(!other_view.video_failed && !other_view.audio_failed);

        // custody_snapshot 全链: 三 Master 初始态 + 双路 failed → FAILED;
        // 他设备 None。
        let (video, audio) = (VideoMaster::new(), AudioMaster::new());
        let (_, r_self) = crate::custody::custody_snapshot(&video, &audio, dev, obs);
        assert_eq!(r_self, Some(MasterJoinResult::Failed));
        let (_, r_other) = crate::custody::custody_snapshot(&video, &audio, other, obs);
        assert_eq!(r_other, None);

        // D3 双日志: 投影面不受内消费破坏（同批事件完整保留在外送侧）。
        assert_eq!(projection.drain().len(), 2);

        // 恰一次: 已消费批次不重复入 custody。
        assert!(intake.consume().is_empty());
        assert_eq!(intake.observations().failures.len(), 1);
    }

    /// 披露锁: 调用方本地 fold 仍按消费分区（既有行为, R43 §1.2 事实非
    /// 缺陷; 全量统一 fold 属 03-01-D/E/F 后续裁决面）——驱动者只见自己
    /// tick 窗口内批次, 但 custody 全量恰一次（intake_02 已锁）。
    #[test]
    fn intake_04_driver_local_fold_partition_semantics_unchanged() {
        let log = Arc::new(RuntimeEventLog::new());
        let mut intake = InternalEventIntake::new(log.clone());
        log.push(RuntimeEvent::PipelineFault {
            pipeline: Uuid::new_v4(),
            summary: "w1".into(),
            retryable: true,
        });
        let seen_by_driver1 = intake.consume();
        log.push(RuntimeEvent::PipelineFault {
            pipeline: Uuid::new_v4(),
            summary: "w2".into(),
            retryable: true,
        });
        let seen_by_driver2 = intake.consume();
        assert_eq!(seen_by_driver1.len(), 1);
        assert_eq!(seen_by_driver2.len(), 1);
        assert_ne!(seen_by_driver1, seen_by_driver2);
        assert_eq!(
            intake.observations().failures.len(),
            2,
            "custody 不分区——全量恰一次"
        );
    }

    // ── W2-EVENT-01：身份路由 / 单消费责任 / 订阅回收 ─────────────────────

    #[test]
    fn event_routing_01_device_scope_isolated_all_scope_gets_each_once() {
        let log = Arc::new(RuntimeEventLog::new());
        let intake = Arc::new(Mutex::new(InternalEventIntake::new(log.clone())));
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let sub_a = intake.lock().unwrap().subscribe_device(a);
        let sub_all = intake.lock().unwrap().subscribe_all();

        log.push(RuntimeEvent::PipelineFault {
            pipeline: a,
            summary: "a-fault".into(),
            retryable: true,
        });
        log.push(RuntimeEvent::PipelineFault {
            pipeline: b,
            summary: "b-fault".into(),
            retryable: true,
        });
        log.push(RuntimeEvent::SessionCreated { session_id: b });
        log.push(RuntimeEvent::HardwareFault {
            device_id: a,
            summary: "a-hw".into(),
        });
        let _ = intake.lock().unwrap().consume();

        let a_events = sub_a.drain();
        assert_eq!(a_events.len(), 2, "device scope sees only its own events");
        assert!(a_events.iter().all(|ev| match ev {
            RuntimeEvent::PipelineFault { pipeline, .. } => *pipeline == a,
            RuntimeEvent::HardwareFault { device_id, .. } => *device_id == a,
            _ => false,
        }));

        let all_events = sub_all.drain();
        assert_eq!(
            all_events.len(),
            4,
            "global scope gets every event exactly once"
        );
        assert!(all_events.iter().any(
            |ev| matches!(ev, RuntimeEvent::SessionCreated { session_id } if *session_id == b)
        ));
        // A session-scoped event without device identity must not leak into a
        // device subscription, and a second drain is empty (no replay).
        assert!(sub_a.drain().is_empty());
        assert!(intake.lock().unwrap().consume().is_empty());
    }

    #[test]
    fn event_routing_03_nil_identity_fault_reaches_device_scopes() {
        let log = Arc::new(RuntimeEventLog::new());
        let intake = Arc::new(Mutex::new(InternalEventIntake::new(log.clone())));
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let sub_a = intake.lock().unwrap().subscribe_device(a);
        let sub_b = intake.lock().unwrap().subscribe_device(b);
        log.push(RuntimeEvent::PipelineFault {
            pipeline: Uuid::nil(),
            summary: "unattributed upstream fault".into(),
            retryable: true,
        });
        log.push(RuntimeEvent::SessionCreated {
            session_id: Uuid::new_v4(),
        });
        let _ = intake.lock().unwrap().consume();
        assert_eq!(
            sub_a.drain().len(),
            1,
            "nil fault preserves the supervisor's unattributed fallback"
        );
        assert_eq!(sub_b.drain().len(), 1);
    }

    #[test]
    fn event_routing_02_unsubscribe_prevents_dead_generation_delivery() {
        let log = Arc::new(RuntimeEventLog::new());
        let intake = Arc::new(Mutex::new(InternalEventIntake::new(log.clone())));
        let device = Uuid::new_v4();
        let sub = intake.lock().unwrap().subscribe_device(device);
        let guard = SubscriptionGuard::new(intake.clone(), sub.id());

        log.push(RuntimeEvent::PipelineFault {
            pipeline: device,
            summary: "before".into(),
            retryable: true,
        });
        let _ = intake.lock().unwrap().consume();
        assert_eq!(sub.drain().len(), 1);

        drop(guard);
        log.push(RuntimeEvent::PipelineFault {
            pipeline: device,
            summary: "after".into(),
            retryable: true,
        });
        let _ = intake.lock().unwrap().consume();
        assert!(
            sub.drain().is_empty(),
            "unsubscribed generation must receive no further events"
        );
    }
}
