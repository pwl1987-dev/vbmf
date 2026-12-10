//! Backend-neutral single-input failure/recovery monitor.
//!
//! This module is deliberately independent of concrete media adapters. It consumes
//! canonical backend observations, lets Supervisor decide, re-validates the lease,
//! and invokes recovery on the same PipelineHandle. SessionStopHook makes teardown
//! the owner of monitor cancellation: stop signal -> monitor join -> backend stop.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use uuid::Uuid;

use crate::contracts::backend::MediaBackend;
use crate::events::EventSource;
use crate::lease::InMemoryLeaseManager;
use crate::pipeline::PipelineHandle;
#[cfg(test)]
use crate::pipeline_events::NETWORK_EXIT_DETAIL_PREFIX;
use crate::pipeline_events::{
    network_exit_class_from_detail, NetworkExitClass, PipelineBusEvent, PipelineBusEventKind,
};
use crate::resource::SharedResourceRegistry;
use crate::session::SessionStopHook;
use crate::source::{LeaseKey, NetworkSourceId, ResourceOwner};
use crate::stop_signal::StopSignal;
use crate::supervisor::{fault_trigger_from_events, Supervisor, SupervisorAction};

/// A cancellable, joinable monitor owned by one running Session.
pub struct RecoveryMonitorHandle {
    stop: Arc<StopSignal>,
    join: Mutex<Option<JoinHandle<()>>>,
    recoveries: Arc<AtomicU64>,
    exited: Arc<AtomicBool>,
    /// TG-4 (plan D8): "stop and close clear the budget" — the supervisor
    /// entry resets when the owning Session stops/closes this monitor. A
    /// ManualRequired reached mid-run therefore persists exactly until the
    /// operator stop, never before.
    supervisor: Arc<Mutex<Supervisor>>,
    watched: Uuid,
    /// Lease identity + owning session for owner-aware revalidation. Existence
    /// alone is insufficient: after the lease is swept and another owner
    /// acquires the same device/source, this generation must not recover its
    /// old handle, clear the new owner's budget, or reset its signal history.
    lease_key: LeaseKey,
    owner: String,
    leases: Arc<InMemoryLeaseManager>,
    /// TG-4 (INV-1): signal history input — set when a completed publisher
    /// connection reached SignalVerified; consumed by the exit attribution.
    signal_verified: Arc<AtomicBool>,
    /// W1 audit: set when an exit event is observed; cleared only after a
    /// successful recover. Late output-evidence from the dead child must not
    /// reset the supervisor budget or overwrite ManualRequired.
    signal_revoked: Arc<AtomicBool>,
}

impl RecoveryMonitorHandle {
    /// Request cancellation and wait until the monitor has exited.
    pub fn stop_and_join(&self) {
        self.stop.request();
        let join = self.join.lock().unwrap().take();
        if let Some(join) = join {
            if join.thread().id() != thread::current().id() {
                let _ = join.join();
            }
        }
        // D8: the Session stop/close that tears this monitor down clears the
        // budget so an explicit operator stop + new Session may try again.
        // Owner-gated: if the lease was swept and another owner took over, this
        // stale generation must not erase the new owner's supervision state.
        if self.leases.is_key_valid_for(&self.lease_key, &self.owner) {
            self.supervisor.lock().unwrap().register(self.watched);
        }
        self.signal_verified.store(false, Ordering::SeqCst);
        self.signal_revoked.store(true, Ordering::SeqCst);
    }

    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    pub fn recovery_count(&self) -> u64 {
        self.recoveries.load(Ordering::SeqCst)
    }

    /// TG-4 (plan D7/D8 + INV-1): report that a completed publisher
    /// connection produced the required A/V streams and reached
    /// SignalVerified. This is the ONLY budget reset during a Session's
    /// life — listener (re)creation alone never resets it.
    pub fn report_signal_verified(&self) {
        // A stale monitor (lease lost to a new owner) must not reset the new
        // owner's budget; its signal evidence belongs to a dead generation.
        if !self.leases.is_key_valid_for(&self.lease_key, &self.owner) {
            tracing::warn!(
                watched = %self.watched,
                owner = %self.owner,
                "signal-verified ignored: lease no longer held by this owner"
            );
            return;
        }
        if self.exited.load(Ordering::SeqCst) || self.signal_revoked.load(Ordering::SeqCst) {
            tracing::warn!(
                watched = %self.watched,
                "signal-verified ignored: child generation already exited/revoked"
            );
            return;
        }
        {
            let supervisor = self.supervisor.lock().unwrap();
            if matches!(
                supervisor.status(&self.watched),
                Some(crate::supervisor::ProcessState::ManualRequired)
                    | Some(crate::supervisor::ProcessState::Escalated)
            ) {
                tracing::warn!(
                    watched = %self.watched,
                    "signal-verified ignored: supervisor is in manual/escalated state"
                );
                return;
            }
        }
        self.signal_verified.store(true, Ordering::SeqCst);
        let mut supervisor = self.supervisor.lock().unwrap();
        if supervisor.attempts(&self.watched).is_some_and(|a| a > 0) {
            let _ = supervisor.report_recovered(&self.watched);
        }
    }
}

impl Drop for RecoveryMonitorHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

impl SessionStopHook for RecoveryMonitorHandle {
    fn on_session_stopping(&self, _id: &crate::session::SessionId) -> Result<(), String> {
        self.stop_and_join();
        Ok(())
    }
}

/// Spawn the single-input monitor with the production polling interval.
pub fn spawn(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    device_id: Uuid,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    owner: String,
) -> Arc<RecoveryMonitorHandle> {
    spawn_with_key(
        backend,
        handle,
        LeaseKey::Device(device_id),
        supervisor,
        leases,
        owner,
        Duration::from_millis(50),
        None,
    )
}

/// Spawn the same recovery monitor for a typed NetworkSource lease with the
/// RF-SRC-RTMP-02 TG-4 D7/D8 decision routing: Waiting is not a fault,
/// only INV-1-attributed `PublisherDisconnected` restarts (bounded by D8,
/// after lease AND registry-claim revalidation), `BindFailure`/`SpawnFailure`/
/// `UnknownExit` go ManualRequired immediately without consuming budget.
#[allow(clippy::too_many_arguments)]
pub fn spawn_network(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    source_id: NetworkSourceId,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    resources: SharedResourceRegistry,
    owner: String,
) -> Arc<RecoveryMonitorHandle> {
    spawn_with_key(
        backend,
        handle,
        LeaseKey::Network(source_id),
        supervisor,
        leases,
        owner,
        Duration::from_millis(50),
        Some(resources),
    )
}

#[cfg(test)]
fn spawn_with_interval(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    device_id: Uuid,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    owner: String,
    interval: Duration,
) -> Arc<RecoveryMonitorHandle> {
    spawn_with_key(
        backend,
        handle,
        LeaseKey::Device(device_id),
        supervisor,
        leases,
        owner,
        interval,
        None,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn spawn_network_with_interval(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    source_id: NetworkSourceId,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    resources: SharedResourceRegistry,
    owner: String,
    interval: Duration,
) -> Arc<RecoveryMonitorHandle> {
    spawn_with_key(
        backend,
        handle,
        LeaseKey::Network(source_id),
        supervisor,
        leases,
        owner,
        interval,
        Some(resources),
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_with_key(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    lease_key: LeaseKey,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    owner: String,
    interval: Duration,
    resources: Option<SharedResourceRegistry>,
) -> Arc<RecoveryMonitorHandle> {
    let stop = Arc::new(StopSignal::new());
    let recoveries = Arc::new(AtomicU64::new(0));
    let exited = Arc::new(AtomicBool::new(false));
    let signal_verified = Arc::new(AtomicBool::new(false));
    let signal_revoked = Arc::new(AtomicBool::new(false));
    let watched = match lease_key {
        LeaseKey::Device(device_id) => device_id,
        LeaseKey::Network(source_id) => source_id.0,
    };
    let monitor = Arc::new(RecoveryMonitorHandle {
        stop: stop.clone(),
        join: Mutex::new(None),
        recoveries: recoveries.clone(),
        exited: exited.clone(),
        supervisor: supervisor.clone(),
        watched,
        lease_key,
        owner: owner.clone(),
        leases: leases.clone(),
        signal_verified: signal_verified.clone(),
        signal_revoked: signal_revoked.clone(),
    });
    let join = thread::Builder::new()
        .name("vbmf-recovery-monitor".into())
        .spawn(move || match resources {
            Some(resources) => run_network(
                backend,
                handle,
                lease_key,
                supervisor,
                leases,
                resources,
                stop,
                recoveries,
                exited,
                signal_verified,
                signal_revoked,
                owner,
                interval,
            ),
            None => run(
                backend,
                handle,
                lease_key,
                supervisor,
                leases,
                owner,
                stop,
                recoveries,
                exited,
                signal_verified,
                signal_revoked,
                interval,
            ),
        })
        .expect("recovery monitor thread must start");
    *monitor.join.lock().unwrap() = Some(join);
    monitor
}
#[allow(clippy::too_many_arguments)]
fn run(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    lease_key: LeaseKey,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    owner: String,
    stop: Arc<StopSignal>,
    recoveries: Arc<AtomicU64>,
    exited: Arc<AtomicBool>,
    signal_verified: Arc<AtomicBool>,
    signal_revoked: Arc<AtomicBool>,
    interval: Duration,
) {
    let device_id = match lease_key {
        LeaseKey::Device(device_id) => device_id,
        LeaseKey::Network(source_id) => source_id.0,
    };
    let mut recover_pending = false;
    while !stop.wait_or_stopped(interval) {
        let events = backend.observe(&handle);
        let event = events.into_iter().find(|event| {
            event.handle == handle
                && matches!(
                    event.kind,
                    PipelineBusEventKind::Error | PipelineBusEventKind::Eos
                )
        });
        if event.is_none() && !recover_pending {
            continue;
        }

        // Ownership gate BEFORE any supervisor mutation: once another owner
        // holds the lease, this generation must not increment/clear/escalate
        // the shared entry (it belongs to the new session's monitor now).
        if leases
            .owner_of(&lease_key)
            .as_deref()
            .is_some_and(|current| current != owner)
        {
            tracing::error!(
                device = %device_id,
                owner = %owner,
                "recovery monitor exited: lease ownership moved to another owner"
            );
            break;
        }

        let action = if let Some(event) = event {
            // Any observed exit revokes the old child generation's signal
            // evidence: a late output probe must not reset the new budget.
            signal_revoked.store(true, Ordering::SeqCst);
            signal_verified.store(false, Ordering::SeqCst);
            let Some(observation) = canonical_failure_observation(&event) else {
                continue;
            };
            let canonical =
                supervisor
                    .lock()
                    .unwrap()
                    .ingest(EventSource::Upstream, device_id, &observation);
            let Some(canonical) = canonical else {
                continue;
            };
            if !fault_trigger_from_events(std::slice::from_ref(&canonical), device_id) {
                continue;
            }
            supervisor
                .lock()
                .unwrap()
                .report_failure(&device_id, None, None)
        } else {
            // Previous backend.recover failed; no new bus event will arrive for
            // the dead generation. Re-report on the next tick so the budget /
            // backoff / escalation still applies (mirrors watchdog retry).
            supervisor
                .lock()
                .unwrap()
                .report_failure(&device_id, None, None)
        };

        match action {
            Ok(SupervisorAction::Restart) => {
                if !leases.is_key_valid_for(&lease_key, &owner) {
                    if leases
                        .owner_of(&lease_key)
                        .as_deref()
                        .is_some_and(|current| current != owner)
                    {
                        // New owner took over this device/source. Do not touch
                        // the shared supervisor entry (it now belongs to the
                        // new generation) and do not recover a stale handle.
                        tracing::error!(
                            device = %device_id,
                            owner = %owner,
                            "recovery monitor stopped: lease now held by another owner"
                        );
                        break;
                    }
                    tracing::error!(
                        device = %device_id,
                        owner = %owner,
                        "recovery monitor stopped: lease invalid; manual intervention required"
                    );
                    let _ = supervisor.lock().unwrap().escalate(&device_id);
                    break;
                }
                let backoff = supervisor.lock().unwrap().backoff(&device_id);
                if supervisor
                    .lock()
                    .unwrap()
                    .begin_restart(&device_id)
                    .is_err()
                {
                    break;
                }
                if stop.wait_or_stopped(backoff) {
                    break;
                }
                // D8: revalidate immediately before recover, not only before
                // the backoff sleep (lease/claim can change during backoff).
                if leases
                    .owner_of(&lease_key)
                    .as_deref()
                    .is_some_and(|current| current != owner)
                {
                    tracing::error!(
                        device = %device_id,
                        owner = %owner,
                        "recovery monitor aborted: lease moved during backoff"
                    );
                    break;
                }
                if !leases.is_key_valid_for(&lease_key, &owner) {
                    tracing::error!(
                        device = %device_id,
                        owner = %owner,
                        "recovery monitor aborted: lease invalid after backoff"
                    );
                    let _ = supervisor.lock().unwrap().escalate(&device_id);
                    break;
                }
                match backend.recover(&handle) {
                    Ok(()) => {
                        if leases
                            .owner_of(&lease_key)
                            .as_deref()
                            .is_some_and(|current| current != owner)
                        {
                            tracing::error!(
                                device = %device_id,
                                owner = %owner,
                                "recovery completed after ownership moved; supervisor untouched"
                            );
                            break;
                        }
                        recoveries.fetch_add(1, Ordering::SeqCst);
                        signal_revoked.store(false, Ordering::SeqCst);
                        // 2026-12-10 复核（预算洗白）：recover 成功只代表进程/管线
                        // 重建完成，不代表采到信号。绝不在 spawn 成功时清预算，
                        // 否则 child 起来即崩的 flap 管线会 1s 无限重启。预算只由
                        // SignalVerified 或 operator stop/close 清零。
                        let _ = supervisor
                            .lock()
                            .unwrap()
                            .report_restart_completed(&device_id);
                        recover_pending = false;
                    }
                    Err(error) => {
                        tracing::error!(
                            device = %device_id,
                            handle = handle.0,
                            %error,
                            "recovery monitor recover failed; retrying with budget/backoff"
                        );
                        // The old child is gone and no new bus event will arrive;
                        // keep the loop alive and re-report next tick until the
                        // budget escalates or the operator stops.
                        recover_pending = true;
                    }
                }
            }
            Ok(SupervisorAction::Escalate) | Err(_) => break,
        }
    }
    exited.store(true, Ordering::SeqCst);
}

fn canonical_failure_observation(event: &PipelineBusEvent) -> Option<String> {
    match event.kind {
        PipelineBusEventKind::Error => Some(format!("pipeline error: {}", event.detail)),
        PipelineBusEventKind::Eos => {
            Some(format!("pipeline error: unexpected eos: {}", event.detail))
        }
        _ => None,
    }
}

/// D8 claim revalidation: the exact `(protocol, canonical_ip, port)` registry
/// claim (the Network source's `rtmp-input` Resource) must still be held
/// (Reserved/Allocated by the owning Session) before any automatic restart.
fn network_claim_held(resources: &SharedResourceRegistry, source_id: NetworkSourceId) -> bool {
    resources.with_inner(|registry| {
        registry.resources.iter().any(|resource| {
            resource.owner == ResourceOwner::Network(source_id)
                && matches!(
                    resource.state,
                    crate::resource::ResourceState::Reserved
                        | crate::resource::ResourceState::Allocated
                )
        })
    })
}

/// RF-SRC-RTMP-02 TG-4: the D7/D8 network decision loop.
///
/// * D7 row 1: a live listening child emits NO events — the loop just idles
///   (`Running / Waiting` is not a fault, no restart, no recovery event).
/// * INV-1 final attribution: exit classification + signal history. Only
///   `PublisherDisconnected` (positively attributed: child exited, a
///   publisher had reached SignalVerified on this listener, and no bind/spawn
///   evidence exists) enters the D8 budgeted recovery cycle.
/// * `BindFailure` / `SpawnFailure` / `UnknownExit` / unparseable detail →
///   ManualRequired immediately (no budget consumption, no exploratory
///   restart).
/// * Before every automatic restart: exact lease AND exact registry claim
///   revalidation (D8); either gone → manual.
/// * INV-2: a stop during the backoff window discards the restart (the
///   generation ends with the Session stop that owns this monitor).
#[allow(clippy::too_many_arguments)]
fn run_network(
    backend: Arc<dyn MediaBackend>,
    handle: PipelineHandle,
    lease_key: LeaseKey,
    supervisor: Arc<Mutex<Supervisor>>,
    leases: Arc<InMemoryLeaseManager>,
    resources: SharedResourceRegistry,
    stop: Arc<StopSignal>,
    recoveries: Arc<AtomicU64>,
    exited: Arc<AtomicBool>,
    signal_verified: Arc<AtomicBool>,
    signal_revoked: Arc<AtomicBool>,
    owner: String,
    interval: Duration,
) {
    let LeaseKey::Network(source_id) = lease_key else {
        return;
    };
    let device = source_id.0;
    let mut recover_pending = false;
    while !stop.wait_or_stopped(interval) {
        let events = backend.observe(&handle);
        let event = events.into_iter().find(|event| {
            event.handle == handle
                && matches!(
                    event.kind,
                    PipelineBusEventKind::Error | PipelineBusEventKind::Eos
                )
        });
        if event.is_none() && !recover_pending {
            // No exit event: the child is alive and listening (D7 Waiting).
            continue;
        }

        // Same generation guard as the device path: a new owner means this
        // monitor has no authority over the shared supervisor entry anymore.
        if leases
            .owner_of(&lease_key)
            .as_deref()
            .is_some_and(|current| current != owner)
        {
            tracing::error!(
                device = %device,
                owner = %owner,
                "network recovery monitor exited: lease ownership moved to another owner"
            );
            break;
        }

        let action = if let Some(event) = event {
            // Fail-closed parse: anything not positively the frozen vocabulary
            // (including a reader failure) is UnknownExit → manual.
            let observed = network_exit_class_from_detail(&event.detail)
                .unwrap_or(NetworkExitClass::UnknownExit);
            let final_class = match observed {
                NetworkExitClass::UnknownExit if signal_verified.load(Ordering::SeqCst) => {
                    // INV-1 positive attribution: exited child + a publisher had
                    // reached SignalVerified + no bind evidence ⇒ the publisher
                    // went away.
                    NetworkExitClass::PublisherDisconnected
                }
                other => other,
            };
            // The old child generation is dead: late output evidence must not
            // reset the budget. Keep the attribution read above before clearing.
            signal_revoked.store(true, Ordering::SeqCst);
            signal_verified.store(false, Ordering::SeqCst);
            supervisor
                .lock()
                .unwrap()
                .report_network_exit(&device, final_class)
        } else {
            // Previous recover failed; no new bus event will arrive. Re-report
            // next tick so budget/backoff/escalation still applies.
            supervisor
                .lock()
                .unwrap()
                .report_failure(&device, None, None)
        };

        match action {
            Ok(SupervisorAction::Restart) => {
                if !leases.is_key_valid_for(&lease_key, &owner) {
                    if leases
                        .owner_of(&lease_key)
                        .as_deref()
                        .is_some_and(|current| current != owner)
                    {
                        tracing::error!(
                            device = %device,
                            owner = %owner,
                            "network recovery stopped: lease now held by another owner"
                        );
                        break;
                    }
                    tracing::error!(
                        device = %device,
                        owner = %owner,
                        "network recovery stopped: lease invalid; manual intervention required"
                    );
                    let _ = supervisor.lock().unwrap().escalate(&device);
                    break;
                }
                if !network_claim_held(&resources, source_id) {
                    tracing::error!(
                        device = %device,
                        "network recovery stopped: registry claim no longer held; manual intervention required"
                    );
                    let _ = supervisor.lock().unwrap().escalate(&device);
                    break;
                }
                let backoff = supervisor.lock().unwrap().backoff(&device);
                if supervisor.lock().unwrap().begin_restart(&device).is_err() {
                    break;
                }
                if stop.wait_or_stopped(backoff) {
                    // INV-2: the owning Session stopped during backoff —
                    // discard this restart generation entirely.
                    break;
                }
                // D8: revalidate immediately before recover, not only before
                // the backoff sleep.
                if leases
                    .owner_of(&lease_key)
                    .as_deref()
                    .is_some_and(|current| current != owner)
                {
                    tracing::error!(
                        device = %device,
                        owner = %owner,
                        "network recovery aborted: lease moved during backoff"
                    );
                    break;
                }
                if !leases.is_key_valid_for(&lease_key, &owner) {
                    tracing::error!(
                        device = %device,
                        owner = %owner,
                        "network recovery aborted: lease invalid after backoff"
                    );
                    let _ = supervisor.lock().unwrap().escalate(&device);
                    break;
                }
                if !network_claim_held(&resources, source_id) {
                    tracing::error!(
                        device = %device,
                        "network recovery aborted: registry claim lost during backoff"
                    );
                    let _ = supervisor.lock().unwrap().escalate(&device);
                    break;
                }
                match backend.recover(&handle) {
                    Ok(()) => {
                        if leases
                            .owner_of(&lease_key)
                            .as_deref()
                            .is_some_and(|current| current != owner)
                        {
                            tracing::error!(
                                device = %device,
                                owner = %owner,
                                "network recovery completed after ownership moved; supervisor untouched"
                            );
                            break;
                        }
                        recoveries.fetch_add(1, Ordering::SeqCst);
                        // D8: a recreated listener does NOT reset the budget;
                        // the new listener must earn SignalVerified again.
                        signal_verified.store(false, Ordering::SeqCst);
                        signal_revoked.store(false, Ordering::SeqCst);
                        let _ = supervisor.lock().unwrap().report_restart_completed(&device);
                        recover_pending = false;
                    }
                    Err(error) => {
                        tracing::error!(
                            device = %device,
                            handle = handle.0,
                            %error,
                            "network recovery monitor recover failed; retrying with budget/backoff"
                        );
                        recover_pending = true;
                    }
                }
            }
            // ManualRequired (bind/spawn/unknown/budget) persists until the
            // operator stop — never an exploratory retry from here.
            Ok(SupervisorAction::Escalate) | Err(_) => break,
        }
    }
    exited.store(true, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{RuntimeEvent, RuntimeEventLog, RuntimeEventSink};
    use crate::lease::LeaseManager;
    use crate::pipeline_events::BusSeverity;
    use crate::supervisor::{ProcessState, RestartPolicy};
    use std::sync::atomic::AtomicUsize;

    struct TestBackend {
        events: Mutex<Vec<PipelineBusEvent>>,
        recoveries: AtomicUsize,
        recover_fail_remaining: AtomicUsize,
    }

    impl TestBackend {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                recoveries: AtomicUsize::new(0),
                recover_fail_remaining: AtomicUsize::new(0),
            }
        }

        fn fail(&self, handle: PipelineHandle) {
            self.events.lock().unwrap().push(PipelineBusEvent {
                handle,
                kind: PipelineBusEventKind::Error,
                source: "test".into(),
                timestamp: 0,
                detail: "child exited".into(),
                severity: BusSeverity::Error,
            });
        }

        fn deny_recover(&self, times: usize) {
            self.recover_fail_remaining.store(times, Ordering::SeqCst);
        }
    }

    impl MediaBackend for TestBackend {
        fn instantiate(
            &self,
            _plan: &crate::pipeline::PipelinePlan,
        ) -> Result<PipelineHandle, crate::pipeline::PipelineError> {
            Ok(PipelineHandle(1))
        }
        fn start(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            Ok(())
        }
        fn stop(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            Ok(())
        }
        fn recover(&self, _handle: &PipelineHandle) -> Result<(), crate::pipeline::PipelineError> {
            if self
                .recover_fail_remaining
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(crate::pipeline::PipelineError::StartFailed(
                    "injected recover failure".into(),
                ));
            }
            self.recoveries.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn observe(&self, _handle: &PipelineHandle) -> Vec<PipelineBusEvent> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }
    }

    fn supervisor(device: Uuid) -> (Arc<Mutex<Supervisor>>, Arc<RuntimeEventLog>) {
        let log = Arc::new(RuntimeEventLog::new());
        let policy = RestartPolicy {
            base_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(10),
            ..RestartPolicy::default()
        };
        let mut value = Supervisor::new(policy, log.clone() as Arc<dyn RuntimeEventSink>);
        value.register(device);
        (Arc::new(Mutex::new(value)), log)
    }

    fn wait_until(mut predicate: impl FnMut() -> bool) {
        for _ in 0..100 {
            if predicate() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn error_enters_canonical_path_and_recovers_same_handle() {
        let device = Uuid::new_v4();
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        leases
            .acquire(&device, "session", Duration::from_secs(30))
            .unwrap();
        let (supervisor, log) = supervisor(device);
        let handle = PipelineHandle(7);
        let monitor = spawn_with_interval(
            backend.clone(),
            handle,
            device,
            supervisor.clone(),
            leases,
            "session".into(),
            Duration::from_millis(2),
        );
        backend.fail(handle);
        wait_until(|| monitor.recovery_count() == 1);
        assert_eq!(monitor.recovery_count(), 1);
        // Spawn success is NOT signal evidence: recovery lands in Running and
        // keeps the consumed budget until SignalVerified is reported.
        assert_eq!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::Running)
        );
        assert_eq!(supervisor.lock().unwrap().attempts(&device), Some(1));
        monitor.report_signal_verified();
        assert_eq!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::Recovered)
        );
        assert_eq!(supervisor.lock().unwrap().attempts(&device), Some(0));
        assert!(log.drain().iter().any(|event| matches!(event, RuntimeEvent::PipelineFault { pipeline, .. } if *pipeline == device)));
        monitor.stop_and_join();
        assert!(monitor.is_exited());
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn recover_failure_retries_with_budget_instead_of_escalating_immediately() {
        // W1 audit: the FFmpeg production lane has no watchdog. A single
        // backend.recover failure used to escalate + exit the monitor, leaving
        // a dead pipeline with no retry. It must now retry with budget/backoff.
        let device = Uuid::new_v4();
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        leases
            .acquire(&device, "session", Duration::from_secs(30))
            .unwrap();
        let (supervisor, _log) = supervisor(device);
        let handle = PipelineHandle(77);
        let monitor = spawn_with_interval(
            backend.clone(),
            handle,
            device,
            supervisor.clone(),
            leases,
            "session".into(),
            Duration::from_millis(2),
        );
        backend.deny_recover(2);
        backend.fail(handle);
        wait_until(|| backend.recoveries.load(Ordering::SeqCst) == 1);
        assert_eq!(
            backend.recoveries.load(Ordering::SeqCst),
            1,
            "third recover attempt (after two injected failures) succeeds"
        );
        assert!(
            !monitor.is_exited(),
            "monitor must stay alive while retrying"
        );
        assert_ne!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::ManualRequired),
            "two recover failures must not immediately escalate"
        );
        assert!(
            supervisor
                .lock()
                .unwrap()
                .attempts(&device)
                .is_some_and(|a| a >= 3),
            "each failed recover consumes budget"
        );
        monitor.stop_and_join();
    }

    #[test]
    fn signal_verified_ignored_after_exit_revocation_or_manual_required() {
        let device = Uuid::new_v4();
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        leases
            .acquire(&device, "session", Duration::from_secs(30))
            .unwrap();
        let (supervisor, _log) = supervisor(device);
        let monitor = spawn_with_interval(
            backend.clone(),
            PipelineHandle(88),
            device,
            supervisor.clone(),
            leases,
            "session".into(),
            Duration::from_millis(20),
        );
        let _ = supervisor
            .lock()
            .unwrap()
            .report_failure(&device, None, None);
        assert_eq!(supervisor.lock().unwrap().attempts(&device), Some(1));

        // A late probe from the dead child must not reset the budget.
        monitor.signal_revoked.store(true, Ordering::SeqCst);
        monitor.report_signal_verified();
        assert_eq!(
            supervisor.lock().unwrap().attempts(&device),
            Some(1),
            "revoked generation must not report Recovered"
        );
        assert_ne!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::Recovered)
        );

        // ManualRequired is terminal until operator stop; evidence must not
        // overwrite it.
        monitor.signal_revoked.store(false, Ordering::SeqCst);
        let _ = supervisor.lock().unwrap().escalate(&device);
        monitor.report_signal_verified();
        assert_eq!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::ManualRequired),
            "late evidence must not clear ManualRequired"
        );
        monitor.stop_and_join();
    }

    #[test]
    fn invalid_lease_escalates_without_recover() {
        let device = Uuid::new_v4();
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        let (supervisor, _log) = supervisor(device);
        let monitor = spawn_with_interval(
            backend.clone(),
            PipelineHandle(8),
            device,
            supervisor.clone(),
            leases,
            "session".into(),
            Duration::from_millis(2),
        );
        backend.fail(PipelineHandle(8));
        wait_until(|| monitor.is_exited());
        assert_eq!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::ManualRequired)
        );
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 0);
        monitor.stop_and_join();
    }

    #[test]
    fn stale_owner_never_mutates_new_owners_supervisor_state() {
        // A's monitor outlives A's lease: B acquires the device and resets the
        // supervisor entry. A's failure evidence must not increment/escalate B's
        // budget, and A's late SignalVerified must not reset it either.
        let device = Uuid::new_v4();
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        let lease_a = leases
            .acquire(&device, "session-a", Duration::from_secs(30))
            .unwrap();
        let (supervisor, _log) = supervisor(device);
        let monitor = spawn_with_interval(
            backend.clone(),
            PipelineHandle(10),
            device,
            supervisor.clone(),
            leases.clone(),
            "session-a".into(),
            Duration::from_millis(2),
        );
        leases.release(&lease_a).unwrap();
        leases
            .acquire(&device, "session-b", Duration::from_secs(30))
            .unwrap();
        // Simulate SessionManager::create for B: a fresh supervision generation.
        supervisor.lock().unwrap().register(device);

        backend.fail(PipelineHandle(10));
        wait_until(|| monitor.is_exited());
        assert_eq!(
            supervisor.lock().unwrap().status(&device),
            Some(ProcessState::Running),
            "stale monitor must not escalate the new owner"
        );
        assert_eq!(
            supervisor.lock().unwrap().attempts(&device),
            Some(0),
            "stale monitor must not consume the new owner's budget"
        );
        monitor.report_signal_verified();
        assert_eq!(
            supervisor.lock().unwrap().attempts(&device),
            Some(0),
            "stale signal evidence must not reset the new owner's budget"
        );
        monitor.stop_and_join();
        assert_eq!(
            supervisor.lock().unwrap().attempts(&device),
            Some(0),
            "stale stop must not clear the new owner's state"
        );
    }

    #[test]
    fn stop_signal_joins_without_observing_after_stop() {
        let device = Uuid::new_v4();
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        let (supervisor, _log) = supervisor(device);
        let monitor = spawn_with_interval(
            backend,
            PipelineHandle(9),
            device,
            supervisor,
            leases,
            "session".into(),
            Duration::from_secs(60),
        );
        monitor.stop_and_join();
        assert!(monitor.is_exited());
    }

    // ── RF-SRC-RTMP-02 TG-4 (plan D7/D8 + INV-1/INV-2) ──────────────────────────

    impl TestBackend {
        fn fail_classified(&self, handle: PipelineHandle, class: NetworkExitClass) {
            self.events.lock().unwrap().push(PipelineBusEvent {
                handle,
                kind: PipelineBusEventKind::Error,
                source: "test".into(),
                timestamp: 0,
                detail: format!("{NETWORK_EXIT_DETAIL_PREFIX}{class}"),
                severity: BusSeverity::Error,
            });
        }
    }

    #[allow(clippy::type_complexity)]
    fn network_fixture() -> (
        Arc<TestBackend>,
        Arc<InMemoryLeaseManager>,
        Arc<Mutex<Supervisor>>,
        crate::resource::SharedResourceRegistry,
        NetworkSourceId,
    ) {
        let source_id = NetworkSourceId(Uuid::new_v4());
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        leases
            .acquire_key(
                &LeaseKey::Network(source_id),
                "session",
                Duration::from_secs(30),
            )
            .unwrap();
        let (supervisor, _log) = supervisor(source_id.0);
        let mut registry = crate::resource::ResourceRegistry::new();
        registry.register_network_source(source_id);
        let resources = crate::resource::SharedResourceRegistry::new(registry);
        (backend, leases, supervisor, resources, source_id)
    }

    /// Mark the fixture's network claim as held by a live Session.
    fn hold_claim(resources: &crate::resource::SharedResourceRegistry, source_id: NetworkSourceId) {
        resources.with_inner_mut(|registry| {
            for resource in registry.resources.iter_mut() {
                if resource.owner == ResourceOwner::Network(source_id) {
                    resource
                        .transition(crate::resource::ResourceState::Reserved)
                        .unwrap();
                }
            }
        });
    }

    #[test]
    fn rf_src_rtmp_02_tg4_waiting_listener_is_not_a_fault() {
        // D7 row 1: a live listening child emits no events — no restart, no
        // recovery event, supervisor stays Running.
        let (backend, _leases, supervisor, _resources, source_id) = network_fixture();
        let monitor = spawn_network_with_interval(
            backend.clone(),
            PipelineHandle(21),
            source_id,
            supervisor.clone(),
            Arc::new(InMemoryLeaseManager::new()),
            crate::resource::SharedResourceRegistry::new(crate::resource::ResourceRegistry::new()),
            "session".into(),
            Duration::from_millis(2),
        );
        thread::sleep(Duration::from_millis(50));
        assert!(!monitor.is_exited());
        assert_eq!(monitor.recovery_count(), 0);
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::Running)
        );
        monitor.stop_and_join();
    }

    #[test]
    fn rf_src_rtmp_02_tg4_bind_failure_manual_without_budget_or_restart() {
        // D6/D8: BindFailure → ManualRequired immediately, no budget
        // consumption, no restart attempt.
        let (backend, leases, supervisor, resources, source_id) = network_fixture();
        hold_claim(&resources, source_id);
        let monitor = spawn_network_with_interval(
            backend.clone(),
            PipelineHandle(22),
            source_id,
            supervisor.clone(),
            leases.clone(),
            resources,
            "session".into(),
            Duration::from_millis(2),
        );
        backend.fail_classified(PipelineHandle(22), NetworkExitClass::BindFailure);
        wait_until(|| monitor.is_exited());
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::ManualRequired)
        );
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 0);
        assert_eq!(monitor.recovery_count(), 0);
        assert_eq!(supervisor.lock().unwrap().attempts(&source_id.0), Some(0));
        monitor.stop_and_join();
    }

    #[test]
    fn rf_src_rtmp_02_tg4_unknown_exit_without_signal_is_manual_never_exploratory() {
        // INV-1: no positive attribution (no SignalVerified history) →
        // ManualRequired, never an exploratory restart.
        let (backend, leases, supervisor, resources, source_id) = network_fixture();
        hold_claim(&resources, source_id);
        let monitor = spawn_network_with_interval(
            backend.clone(),
            PipelineHandle(23),
            source_id,
            supervisor.clone(),
            leases.clone(),
            resources,
            "session".into(),
            Duration::from_millis(2),
        );
        backend.fail_classified(PipelineHandle(23), NetworkExitClass::UnknownExit);
        wait_until(|| monitor.is_exited());
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::ManualRequired)
        );
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 0);
        monitor.stop_and_join();
    }

    #[test]
    fn rf_src_rtmp_02_tg4_attributed_disconnect_restarts_without_budget_reset() {
        // INV-1: exited child + SignalVerified history ⇒ PublisherDisconnected
        // → one budgeted restart (after lease+claim revalidation). The
        // recreated listener does NOT reset the budget (attempts stay ≥ 1)
        // and must earn SignalVerified again.
        let (backend, leases, supervisor, resources, source_id) = network_fixture();
        hold_claim(&resources, source_id);
        let monitor = spawn_network_with_interval(
            backend.clone(),
            PipelineHandle(24),
            source_id,
            supervisor.clone(),
            leases.clone(),
            resources,
            "session".into(),
            Duration::from_millis(2),
        );
        monitor.report_signal_verified();
        backend.fail_classified(PipelineHandle(24), NetworkExitClass::UnknownExit);
        wait_until(|| monitor.recovery_count() == 1);
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 1);
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::Running)
        );
        assert_eq!(
            supervisor.lock().unwrap().attempts(&source_id.0),
            Some(1),
            "listener recreation must not reset the D8 budget"
        );
        // the new listener lost its SignalVerified status: a further exit
        // without a new publisher goes manual, not restart.
        backend.fail_classified(PipelineHandle(24), NetworkExitClass::UnknownExit);
        wait_until(|| monitor.is_exited());
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 1);
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::ManualRequired)
        );
        monitor.stop_and_join();
    }

    #[test]
    fn rf_src_rtmp_02_tg4_signal_verified_is_the_only_in_session_budget_reset() {
        // D8: a completed publisher connection resets the budget.
        let (backend, leases, supervisor, resources, source_id) = network_fixture();
        hold_claim(&resources, source_id);
        let monitor = spawn_network_with_interval(
            backend,
            PipelineHandle(25),
            source_id,
            supervisor.clone(),
            leases,
            resources,
            "session".into(),
            Duration::from_millis(2),
        );
        monitor.report_signal_verified();
        monitor.report_signal_verified();
        assert_eq!(
            supervisor.lock().unwrap().attempts(&source_id.0),
            Some(0),
            "no failure yet: SignalVerified must not fabricate state"
        );
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::Running)
        );
        monitor.stop_and_join();
    }

    #[test]
    fn rf_src_rtmp_02_tg4_lost_claim_stops_recovery_manual() {
        // D8: before every automatic restart the exact registry claim is
        // revalidated; Available (claim gone) → manual, no restart.
        let (backend, leases, supervisor, resources, source_id) = network_fixture();
        // claim intentionally left Available (no session holds it)
        let monitor = spawn_network_with_interval(
            backend.clone(),
            PipelineHandle(26),
            source_id,
            supervisor.clone(),
            leases,
            resources,
            "session".into(),
            Duration::from_millis(2),
        );
        monitor.report_signal_verified();
        backend.fail_classified(PipelineHandle(26), NetworkExitClass::UnknownExit);
        wait_until(|| monitor.is_exited());
        assert_eq!(backend.recoveries.load(Ordering::SeqCst), 0);
        assert_eq!(
            supervisor.lock().unwrap().status(&source_id.0),
            Some(ProcessState::ManualRequired)
        );
        monitor.stop_and_join();
    }

    #[test]
    fn rf_src_rtmp_02_tg4_stop_during_backoff_discards_restart_generation() {
        // INV-2: a stop during the backoff window discards the restart; the
        // session stop also clears the budget for the next Session.
        let source_id = NetworkSourceId(Uuid::new_v4());
        let backend = Arc::new(TestBackend::new());
        let leases = Arc::new(InMemoryLeaseManager::new());
        leases
            .acquire_key(
                &LeaseKey::Network(source_id),
                "session",
                Duration::from_secs(30),
            )
            .unwrap();
        let log = Arc::new(RuntimeEventLog::new());
        // long backoff so the stop lands inside the window
        let policy = RestartPolicy {
            base_backoff: Duration::from_secs(30),
            max_backoff: Duration::from_secs(30),
            ..RestartPolicy::default()
        };
        let mut value = Supervisor::new(policy, log.clone() as Arc<dyn RuntimeEventSink>);
        value.register(source_id.0);
        let supervisor = Arc::new(Mutex::new(value));
        let mut registry = crate::resource::ResourceRegistry::new();
        registry.register_network_source(source_id);
        let resources = crate::resource::SharedResourceRegistry::new(registry);
        hold_claim(&resources, source_id);

        let monitor = spawn_network_with_interval(
            backend.clone(),
            PipelineHandle(27),
            source_id,
            supervisor.clone(),
            leases,
            resources,
            "session".into(),
            Duration::from_millis(1),
        );
        monitor.report_signal_verified();
        backend.fail_classified(PipelineHandle(27), NetworkExitClass::UnknownExit);
        monitor.stop_and_join();
        assert_eq!(
            backend.recoveries.load(Ordering::SeqCst),
            0,
            "stopped generation must not spawn a restart"
        );
        assert_eq!(
            supervisor.lock().unwrap().attempts(&source_id.0),
            Some(0),
            "operator stop clears the D8 budget for the next Session"
        );
    }
}
