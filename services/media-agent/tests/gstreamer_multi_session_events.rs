//! W2-EVENT-01: two independent GStreamer SelfTest sessions must not consume
//! each other's internal events, and stopping A must not stop or blame B.
#![cfg(all(feature = "bmd-provider", feature = "gstreamer-backend"))]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use media_agent::adapters::gstreamer::GStreamerPipelineController;
use media_agent::contracts::backend::MediaBackend;
use media_agent::event_intake::InternalEventIntake;
use media_agent::events::{FanoutSink, RuntimeEvent, RuntimeEventLog, RuntimeEventSink};
use media_agent::lease::InMemoryLeaseManager;
use media_agent::pipeline::PipelinePlan;
use media_agent::session::SessionId;
use media_agent::session::SessionStopHook;
use media_agent::supervisor::{RestartPolicy, Supervisor};
use media_agent::watchdog::spawn_ingest_watchdog;
use uuid::Uuid;

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn two_selftest_sessions_isolate_faults_and_stop() {
    let projection = Arc::new(RuntimeEventLog::new());
    let internal = Arc::new(RuntimeEventLog::new());
    let sink: Arc<dyn RuntimeEventSink> =
        Arc::new(FanoutSink::new(projection.clone(), internal.clone()));
    let intake = Arc::new(Mutex::new(InternalEventIntake::new(internal.clone())));
    let supervisor = Arc::new(Mutex::new(Supervisor::new(
        RestartPolicy::default(),
        sink.clone(),
    )));
    let leases = Arc::new(InMemoryLeaseManager::new());
    let device_a = Uuid::new_v4();
    let device_b = Uuid::new_v4();
    supervisor.lock().unwrap().register(device_a);
    supervisor.lock().unwrap().register(device_b);

    let ctrl_a = Arc::new(GStreamerPipelineController::new());
    let ctrl_b = Arc::new(GStreamerPipelineController::new());
    let plan = PipelinePlan::self_test();
    let handle_a = ctrl_a.instantiate(&plan).expect("instantiate A");
    let handle_b = ctrl_b.instantiate(&plan).expect("instantiate B");
    ctrl_a.start(&handle_a).expect("start A");
    ctrl_b.start(&handle_b).expect("start B");

    let watchdog_a = spawn_ingest_watchdog(
        ctrl_a.clone(),
        handle_a,
        device_a,
        supervisor.clone(),
        leases.clone(),
        sink.clone(),
        intake.clone(),
        "owner-a".into(),
    );
    let watchdog_b = spawn_ingest_watchdog(
        ctrl_b.clone(),
        handle_b,
        device_b,
        supervisor.clone(),
        leases.clone(),
        sink.clone(),
        intake.clone(),
        "owner-b".into(),
    );

    assert!(
        wait_until(Duration::from_secs(8), || {
            let a = media_agent::pipeline_events::read_health(&handle_a)
                .map(|h| h.video_frame_count)
                .unwrap_or(0);
            let b = media_agent::pipeline_events::read_health(&handle_b)
                .map(|h| h.video_frame_count)
                .unwrap_or(0);
            a > 0 && b > 0
        }),
        "both SelfTest sessions must produce frames"
    );

    // Fault attributed to A only. B's watchdog must neither consume nor report it.
    internal.push(RuntimeEvent::PipelineFault {
        pipeline: device_a,
        summary: "injected fault for A".into(),
        retryable: true,
    });
    assert!(
        wait_until(Duration::from_secs(3), || {
            supervisor
                .lock()
                .unwrap()
                .attempts(&device_a)
                .is_some_and(|a| a > 0)
        }),
        "A must observe its own fault"
    );
    assert!(
        supervisor
            .lock()
            .unwrap()
            .attempts(&device_b)
            .is_none_or(|a| a == 0),
        "B must not inherit A's fault attempts"
    );

    // Stop A only. B must keep running and advancing frames.
    watchdog_a
        .on_session_stopping(&SessionId(Uuid::new_v4()))
        .unwrap();
    ctrl_a.stop(&handle_a).expect("stop A pipeline");
    assert!(
        media_agent::pipeline_events::read_health(&handle_a).is_none(),
        "A health entry must be gone after stop"
    );
    let before_b = media_agent::pipeline_events::read_health(&handle_b)
        .map(|h| h.video_frame_count)
        .unwrap_or(0);
    assert!(
        wait_until(Duration::from_secs(5), || {
            media_agent::pipeline_events::read_health(&handle_b)
                .map(|h| h.video_frame_count)
                .is_some_and(|frames| frames > before_b)
        }),
        "B must keep advancing after A stops"
    );

    // Late A fault after A's watchdog unsubscribed: no A attempt delta, B untouched.
    let attempts_a = supervisor.lock().unwrap().attempts(&device_a).unwrap_or(0);
    let attempts_b = supervisor.lock().unwrap().attempts(&device_b).unwrap_or(0);
    internal.push(RuntimeEvent::PipelineFault {
        pipeline: device_a,
        summary: "late fault after A stop".into(),
        retryable: true,
    });
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        supervisor.lock().unwrap().attempts(&device_a).unwrap_or(0),
        attempts_a,
        "stopped A generation must not consume late events"
    );
    assert_eq!(
        supervisor.lock().unwrap().attempts(&device_b).unwrap_or(0),
        attempts_b,
        "B must not be blamed for A's late event"
    );

    // B's own fault still reaches B.
    internal.push(RuntimeEvent::PipelineFault {
        pipeline: device_b,
        summary: "injected fault for B".into(),
        retryable: true,
    });
    assert!(
        wait_until(Duration::from_secs(3), || {
            supervisor
                .lock()
                .unwrap()
                .attempts(&device_b)
                .is_some_and(|a| a > 0)
        }),
        "B must observe its own fault after A stopped"
    );

    watchdog_b
        .on_session_stopping(&SessionId(Uuid::new_v4()))
        .unwrap();
    ctrl_b.stop(&handle_b).expect("stop B pipeline");
}
