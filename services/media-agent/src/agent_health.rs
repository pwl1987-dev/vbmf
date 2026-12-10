//! P0-4: FFmpeg 生产 lane 的 agent_state reducer（2026-12-10）。
//!
//! GStreamer lane 的 fold 在 ingest watchdog 线程内完成（每会话一个 fold，
//! bootstrap 为 `Starting/active=1`）。FFmpeg 生产组合根没有 watchdog，此前
//! Supervisor 的 `HealthChanged{PipelineFault/manual_required/recovered}` 只进
//! 事件日志，**没有任何消费者折叠**——`/health` 在 ManualRequired 时仍可能
//! 显示 Ready（健康说谎）。
//!
//! 本模块提供**单一全局消费者**：drain [`InternalEventIntake`]（唯一破坏性
//! 边界，custody 累积在边界内恰一次）→ [`health::reduce`] → 发布
//! `Arc<Mutex<AgentState>>`。只能在**没有** per-session watchdog 的组合里启动
//! （FFmpeg-only 构建）；与 gstreamer watchdog 同时启动会让两个消费者抢同一
//! intake 批次。
//!
//! 跨会话: `create` 会为新 owner `Supervisor::register`（清除旧预算/
//! ManualRequired），reducer 对应在「空闲 → 首个会话」时重置观测代际
//! （见 health.rs `SessionCreated` 规则）——否则一次 ManualRequired 会永久
//! 压住后续所有会话。

use std::sync::{Arc, Mutex};

use crate::event_intake::{EventSubscription, InternalEventIntake, SubscriptionGuard};
use crate::health::{self, AgentState, HealthFold};

/// 单一全局 reducer。`tick` 是同步一次折叠，便于测试；生产由
/// [`spawn_agent_state_reducer`] 以 200ms 周期驱动。
pub struct AgentStateReducer {
    intake: Arc<Mutex<InternalEventIntake>>,
    agent_state: Arc<Mutex<AgentState>>,
    fold: Mutex<HealthFold>,
    /// W2-EVENT-01: all-events subscription. The reducer never assumes its own
    /// `consume()` returned the batch — another watchdog may have drained it;
    /// identity-scoped fan-out still enqueues every event here.
    subscription: Mutex<EventSubscription>,
    _subscription_guard: SubscriptionGuard,
}

impl AgentStateReducer {
    pub fn new(
        intake: Arc<Mutex<InternalEventIntake>>,
        agent_state: Arc<Mutex<AgentState>>,
    ) -> Self {
        // 以当前对外发布态为 fold 初值：组合根可能在 reducer 启动后才把
        // Starting 落成 Ready（SE-01A readiness），fold 必须与发布面一致，
        // 否则“无变化”的 tick 会让 /health 与内部 fold 长期分叉。
        let initial = *agent_state.lock().unwrap();
        let subscription = intake.lock().unwrap().subscribe_all();
        let guard = SubscriptionGuard::new(intake.clone(), subscription.id());
        Self {
            intake,
            agent_state,
            fold: Mutex::new(HealthFold::bootstrap(initial)),
            subscription: Mutex::new(subscription),
            _subscription_guard: guard,
        }
    }

    /// Drain the global subscription queue (all consumers share one drain
    /// boundary; whichever driver runs first fans out to everyone).
    pub fn tick(&self) -> Option<(AgentState, AgentState)> {
        // Trigger a drain so events produced by drivers that do not consume
        // (e.g. SessionManager) still reach this queue. The returned batch is
        // intentionally ignored: the subscription queue is the single input.
        let _ = self.intake.lock().unwrap().consume();
        let batch = self.subscription.lock().unwrap().drain();
        if batch.is_empty() {
            return None;
        }
        let mut fold = self.fold.lock().unwrap();
        // 外部就绪写入（组合根 Starting→Ready）以发布面为准重新同步。
        let published = *self.agent_state.lock().unwrap();
        if published != fold.agent {
            fold.agent = published;
        }
        let next = health::reduce(&fold, &batch);
        let from = fold.agent;
        let changed = next.agent != from;
        *fold = next.clone();
        drop(fold);
        if !changed {
            return None;
        }
        *self.agent_state.lock().unwrap() = next.agent;
        Some((from, next.agent))
    }
}

/// 启动进程生命周期 reducer（200ms 周期）。返回句柄仅供测试/观察；生产
/// 组合根不需要 stop（线程随进程退出）。
pub fn spawn_agent_state_reducer(
    intake: Arc<Mutex<InternalEventIntake>>,
    agent_state: Arc<Mutex<AgentState>>,
) -> Arc<AgentStateReducer> {
    let reducer = Arc::new(AgentStateReducer::new(intake, agent_state));
    let worker = reducer.clone();
    std::thread::Builder::new()
        .name("agent-health-reducer".into())
        .spawn(move || loop {
            if let Some((from, to)) = worker.tick() {
                tracing::info!(
                    from = ?from,
                    to = ?to,
                    "agent_state folded (ffmpeg production reducer)"
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        })
        .expect("spawn agent-health-reducer");
    reducer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{RuntimeEvent, RuntimeEventLog};
    use uuid::Uuid;

    fn reducer() -> (
        AgentStateReducer,
        Arc<RuntimeEventLog>,
        Arc<Mutex<AgentState>>,
    ) {
        let log = Arc::new(RuntimeEventLog::new());
        let intake = Arc::new(Mutex::new(InternalEventIntake::new(log.clone())));
        let state = Arc::new(Mutex::new(AgentState::Ready));
        (AgentStateReducer::new(intake, state.clone()), log, state)
    }

    #[test]
    fn reducer_folds_session_lifecycle_to_capturing_and_back() {
        let (r, log, state) = reducer();
        let sid = Uuid::new_v4();
        log.push(RuntimeEvent::SessionCreated { session_id: sid });
        log.push(RuntimeEvent::SessionStateChanged {
            session_id: sid,
            from: "Starting".into(),
            to: "Running".into(),
        });
        assert_eq!(r.tick(), Some((AgentState::Ready, AgentState::Starting)));
        assert_eq!(*state.lock().unwrap(), AgentState::Starting);

        log.push(RuntimeEvent::SignalVerified {
            device_id: Uuid::nil(),
            port_id: None,
        });
        assert_eq!(
            r.tick(),
            Some((AgentState::Starting, AgentState::Capturing))
        );
        assert_eq!(*state.lock().unwrap(), AgentState::Capturing);

        log.push(RuntimeEvent::SessionStateChanged {
            session_id: sid,
            from: "Running".into(),
            to: "Released".into(),
        });
        assert_eq!(r.tick(), Some((AgentState::Capturing, AgentState::Ready)));
        assert_eq!(*state.lock().unwrap(), AgentState::Ready);
        // 空批次不改态、不重复发布。
        assert_eq!(r.tick(), None);
    }

    #[test]
    fn reducer_surfaces_supervisor_decisions() {
        let (r, log, state) = reducer();
        log.push(RuntimeEvent::PipelineFault {
            pipeline: Uuid::nil(),
            summary: "health probe failure; restart scheduled".into(),
            retryable: true,
        });
        assert_eq!(r.tick(), Some((AgentState::Ready, AgentState::Degraded)));
        assert_eq!(*state.lock().unwrap(), AgentState::Degraded);

        log.push(RuntimeEvent::HealthChanged {
            from: "unhealthy".into(),
            to: "manual_required".into(),
        });
        assert_eq!(
            r.tick(),
            Some((AgentState::Degraded, AgentState::ManualRequired))
        );
        assert_eq!(*state.lock().unwrap(), AgentState::ManualRequired);

        // recovered 决策是重置边: 有活跃会话 → Capturing。
        log.push(RuntimeEvent::SessionCreated {
            session_id: Uuid::new_v4(),
        });
        log.push(RuntimeEvent::HealthChanged {
            from: "restarting".into(),
            to: "recovered".into(),
        });
        let changed = r.tick().expect("manual_required → recovered 必须发布");
        assert_eq!(changed.1, AgentState::Capturing);
        assert_eq!(*state.lock().unwrap(), AgentState::Capturing);
    }

    /// W2-EVENT-01: A released while B is still Running must not project Ready.
    #[test]
    fn reducer_stop_a_does_not_project_ready_while_b_runs() {
        let (r, log, state) = reducer();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        log.push(RuntimeEvent::SessionCreated { session_id: a });
        log.push(RuntimeEvent::SessionCreated { session_id: b });
        log.push(RuntimeEvent::SignalVerified {
            device_id: a,
            port_id: None,
        });
        assert_eq!(r.tick(), Some((AgentState::Ready, AgentState::Capturing)));
        assert_eq!(*state.lock().unwrap(), AgentState::Capturing);

        log.push(RuntimeEvent::SessionStateChanged {
            session_id: a,
            from: "Running".into(),
            to: "Released".into(),
        });
        assert_eq!(
            r.tick(),
            None,
            "one active session remains; state must not change"
        );
        assert_eq!(
            *state.lock().unwrap(),
            AgentState::Capturing,
            "stopping A must never publish Ready while B is Running"
        );

        log.push(RuntimeEvent::SessionStateChanged {
            session_id: b,
            from: "Running".into(),
            to: "Released".into(),
        });
        assert_eq!(r.tick(), Some((AgentState::Capturing, AgentState::Ready)));
    }

    /// W2-EVENT-01: the reducer must still see the batch when another driver
    /// (watchdog) consumed the shared intake first.
    #[test]
    fn reducer_receives_events_drained_by_another_consumer() {
        let log = Arc::new(RuntimeEventLog::new());
        let intake = Arc::new(Mutex::new(InternalEventIntake::new(log.clone())));
        let state = Arc::new(Mutex::new(AgentState::Ready));
        let r = AgentStateReducer::new(intake.clone(), state.clone());
        let device = Uuid::new_v4();
        // Another watchdog subscription drains the log first.
        let other = intake.lock().unwrap().subscribe_device(device);
        log.push(RuntimeEvent::PipelineFault {
            pipeline: device,
            summary: "watchdog consumed this batch".into(),
            retryable: true,
        });
        let _ = intake.lock().unwrap().consume();
        assert_eq!(other.drain().len(), 1);
        assert_eq!(r.tick(), Some((AgentState::Ready, AgentState::Degraded)));
        assert_eq!(*state.lock().unwrap(), AgentState::Degraded);
    }
}
