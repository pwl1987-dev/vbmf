//! W2-PROCESS-01: FFmpeg child lifetime is tied to the *agent process*, not to
//! the thread that happened to serve the internal RPC connection.
//!
//! Linux `PR_SET_PDEATHSIG` is delivered when the parent *thread* exits. Before
//! the fix, `SessionManager::start` ran on the per-connection thread and the
//! ffmpeg child died as soon as the RPC response closed the connection.
#![cfg(all(feature = "ffmpeg-backend", unix))]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use media_agent::adapters::ffmpeg::FFmpegBackend;
use media_agent::contracts::backend::{BackendProcessInspector, MediaBackend};
use media_agent::events::RuntimeEventLog;
use media_agent::health::AgentState;
use media_agent::idempotency::CommandIdempotency;
use media_agent::internal_control::{serve_connection_internal, InternalControlContext};
use media_agent::lease::{InMemoryLeaseManager, LeaseManager};
use media_agent::pipeline::MaterializeMode;
use media_agent::resource::{ResourceRegistry, SharedResourceRegistry};
use media_agent::runtime_query::RuntimeQuery;
use media_agent::session::{SessionManager, SessionTuning};
use media_agent::source::NetworkSourceId;
use media_agent::supervisor::{RestartPolicy, Supervisor};
use uuid::Uuid;

fn free_loopback_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("ephemeral bind");
    listener.local_addr().expect("local addr").port()
}

fn intent(source_id: NetworkSourceId, port: u16) -> serde_json::Value {
    serde_json::json!({
        "version": "1.0",
        "devices": [{
            "device_id": "network-source-node",
            "role": "CAPTURE",
            "pipeline": {
                "source": {
                    "kind": "rtmp",
                    "source_id": source_id.0,
                    "endpoint": {
                        "protocol": "rtmp",
                        "host": "127.0.0.1",
                        "port": port,
                        "path": "/live/source"
                    }
                },
                "sink": { "kind": "appsink" }
            }
        }]
    })
}

fn rpc_body(intent: serde_json::Value) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "command.dispatch",
        "params": {
            "command_id": Uuid::new_v4().to_string(),
            "kind": "start_session",
            "target": { "target_type": "session", "intent": intent },
            "requested_by": "w2-process-01"
        }
    })
    .to_string()
}

/// Serve exactly one internal-control connection on its own thread, exactly like
/// `serve_forever_internal` does in production. Returning the join handle lets
/// the test prove the connection thread has exited before inspecting the child.
fn spawn_single_connection_server(
    ctx: InternalControlContext,
    addr: std::net::SocketAddr,
) -> std::thread::JoinHandle<()> {
    let listener = TcpListener::bind(addr).expect("bind internal control");
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept one connection");
        let conn = std::thread::Builder::new()
            .name("vbmf-internal-control".into())
            .spawn(move || serve_connection_internal(stream, &ctx))
            .expect("spawn per-connection thread");
        conn.join().expect("connection thread must exit cleanly");
    })
}

fn post_rpc(addr: std::net::SocketAddr, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect internal control");
    let request = format!(
        "POST /internal/v1/agent HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(request.as_bytes()).expect("write request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");
    response
}

struct Harness {
    backend: Arc<FFmpegBackend>,
    manager: Arc<SessionManager>,
    source_id: NetworkSourceId,
    port: u16,
}

fn harness_with_binary(binary: PathBuf) -> Harness {
    let source_id = NetworkSourceId(Uuid::new_v4());
    let port = free_loopback_port();
    let mut registry = ResourceRegistry::new();
    registry.register_network_source(source_id);
    let events = Arc::new(RuntimeEventLog::new());
    let supervisor = Arc::new(Mutex::new(Supervisor::new(
        RestartPolicy::default(),
        events.clone(),
    )));
    let leases: Arc<dyn LeaseManager> = Arc::new(InMemoryLeaseManager::new());
    let backend = Arc::new(FFmpegBackend::with_binary(binary));
    let media_backend: Arc<dyn MediaBackend> = backend.clone();
    let manager = Arc::new(SessionManager::new(
        SharedResourceRegistry::new(registry),
        leases,
        supervisor,
        media_backend,
        Arc::new(Vec::new()),
        Arc::new(HashMap::new()),
        None,
        None,
        MaterializeMode::Diagnostic,
        SessionTuning::default(),
        events,
    ));
    Harness {
        backend,
        manager,
        source_id,
        port,
    }
}

fn start_via_single_connection_rpc(harness: &Harness) -> serde_json::Value {
    let events = Arc::new(RuntimeEventLog::new());
    let ctx = InternalControlContext {
        events: events.clone(),
        agent_state: Arc::new(Mutex::new(AgentState::Ready)),
        device_count: 0,
        query: Some(Arc::new(RuntimeQuery::new(harness.manager.clone()))),
        idem: Some(Arc::new(CommandIdempotency::new(harness.manager.clone()))),
        switch_readback: None,
        ffmpeg_frames: None,
    };
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", harness.port)
        .parse()
        .expect("socket addr");
    let server = spawn_single_connection_server(ctx, addr);
    let response = post_rpc(addr, &rpc_body(intent(harness.source_id, harness.port)));
    server
        .join()
        .expect("server thread joins connection thread");
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or_else(|| panic!("no HTTP body in response: {response}"));
    serde_json::from_str(body).expect("JSON-RPC response")
}

fn assert_running_session_and_child_alive(harness: &Harness, rpc: &serde_json::Value) -> u32 {
    assert_eq!(
        rpc["result"]["status"]["status"], "executed",
        "start RPC must execute: {rpc}"
    );
    let sessions = harness.manager.list();
    let session = sessions
        .iter()
        .find(|s| format!("{:?}", s.phase).eq("Running"))
        .unwrap_or_else(|| panic!("no Running session after RPC: {sessions:?}"));
    let handle = session.inputs[0].handle;
    assert!(
        harness.backend.observe(&handle).is_empty(),
        "ffmpeg child exited after the RPC connection thread returned"
    );
    harness
        .backend
        .running_child_pid(&handle)
        .expect("ffmpeg child must still be owned by the backend")
}

fn cleanup(harness: &Harness) {
    for session in harness.manager.list() {
        let _ = harness.manager.stop(&session.session_id);
        let _ = harness.manager.close(&session.session_id);
    }
}

fn fake_ffmpeg_that_ignores_args() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "vbmf-w2-process-01-sleep-{}-{}.sh",
        std::process::id(),
        Uuid::new_v4()
    ));
    std::fs::write(&path, "#!/bin/sh\nexec /bin/sleep 1000\n").expect("write fake binary");
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
        .expect("chmod fake binary");
    path
}

/// Red before the fix: the connection thread exits right after writing the RPC
/// response, and PDEATHSIG(SIGKILL) kills the ffmpeg child it spawned.
#[test]
fn rpc_connection_thread_exit_must_not_kill_ffmpeg_child() {
    let fake = fake_ffmpeg_that_ignores_args();
    let harness = harness_with_binary(fake.clone());
    let rpc = start_via_single_connection_rpc(&harness);
    std::thread::sleep(Duration::from_millis(250));
    let pid = assert_running_session_and_child_alive(&harness, &rpc);
    assert!(pid > 0);
    cleanup(&harness);
    let _ = std::fs::remove_file(fake);
}

/// Recovery used to run on the session-scoped monitor thread. A transient
/// monitor/thread exit must not shoot the newly recovered child either.
#[test]
fn recovery_from_short_lived_thread_keeps_new_child_alive() {
    let fake = fake_ffmpeg_that_ignores_args();
    let harness = harness_with_binary(fake.clone());
    let rpc = start_via_single_connection_rpc(&harness);
    let _ = assert_running_session_and_child_alive(&harness, &rpc);
    let session = harness.manager.list().into_iter().next().expect("session");
    let handle = session.inputs[0].handle;
    let old_pid = harness
        .backend
        .running_child_pid(&handle)
        .expect("old child");

    let backend = harness.backend.clone();
    let recovery = std::thread::Builder::new()
        .name("vbmf-recovery-monitor-test".into())
        .spawn(move || backend.recover(&handle))
        .expect("spawn transient recovery thread");
    recovery
        .join()
        .expect("recovery thread")
        .expect("recover succeeds");

    std::thread::sleep(Duration::from_millis(250));
    assert!(
        harness.backend.observe(&handle).is_empty(),
        "recovered ffmpeg child died when the recovery thread exited"
    );
    let new_pid = harness
        .backend
        .running_child_pid(&handle)
        .expect("new child must remain owned");
    assert_ne!(new_pid, old_pid, "recover must start a new generation");
    cleanup(&harness);
    let _ = std::fs::remove_file(fake);
}

/// Stop must confirm child death before returning; afterwards no owned process
/// and no zombie may remain.
#[test]
fn stop_confirms_child_death_before_releasing() {
    let fake = fake_ffmpeg_that_ignores_args();
    let harness = harness_with_binary(fake.clone());
    let rpc = start_via_single_connection_rpc(&harness);
    let pid = assert_running_session_and_child_alive(&harness, &rpc);
    let session = harness.manager.list().into_iter().next().expect("session");
    harness
        .manager
        .stop(&session.session_id)
        .expect("stop confirms death");
    assert_eq!(
        harness
            .manager
            .status(&session.session_id)
            .expect("status")
            .phase,
        media_agent::session::SessionPhase::Released
    );
    #[cfg(target_os = "linux")]
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "stop released resources while pid {pid} still exists"
    );
    harness
        .manager
        .close(&session.session_id)
        .expect("close released session");
    let _ = std::fs::remove_file(fake);
}

/// Real ffmpeg end-to-end: the RTMP listener must stay alive after the control
/// connection closes, and real frames must keep advancing once a publisher
/// connects. Ignored by default because it needs an ffmpeg binary with RTMP.
#[test]
#[ignore = "requires a real ffmpeg binary with RTMP support"]
fn rpc_connection_thread_exit_keeps_real_ffmpeg_frames_advancing() {
    let harness = harness_with_binary(PathBuf::from("ffmpeg"));
    let rpc = start_via_single_connection_rpc(&harness);
    std::thread::sleep(Duration::from_millis(500));
    let first_pid = assert_running_session_and_child_alive(&harness, &rpc);
    let handle = harness
        .manager
        .list()
        .first()
        .and_then(|s| s.inputs.first().map(|i| i.handle))
        .expect("running input handle");
    let url = format!("rtmp://127.0.0.1:{}/live/source", harness.port);

    let mut publisher = spawn_publisher(&url);
    assert!(
        wait_for_frames(&harness, handle, 10, Duration::from_secs(10)),
        "generation 1 frames must advance"
    );
    assert!(
        harness.backend.observe(&handle).is_empty(),
        "ffmpeg listener must still be alive after frames advanced"
    );

    let _ = publisher.kill();
    let _ = publisher.wait();

    // Generation boundary: recover from a short-lived (monitor-like) thread.
    let backend = harness.backend.clone();
    std::thread::Builder::new()
        .name("vbmf-recovery-monitor-test".into())
        .spawn(move || backend.recover(&handle))
        .expect("spawn transient recovery thread")
        .join()
        .expect("recovery thread")
        .expect("recover succeeds");

    assert!(
        harness.backend.observe(&handle).is_empty(),
        "recovered listener died with its recovery thread"
    );
    let second_pid = harness
        .backend
        .running_child_pid(&handle)
        .expect("recovered child");
    assert_ne!(first_pid, second_pid, "recover must replace the process");
    assert_eq!(
        frames_of(&harness, handle),
        0,
        "new generation frame evidence must reset"
    );
    #[cfg(target_os = "linux")]
    assert!(
        !std::path::Path::new(&format!("/proc/{first_pid}")).exists(),
        "old generation pid must be gone before evidence can advance"
    );

    // New generation must accept a fresh publisher and advance frames again.
    let mut publisher = spawn_publisher(&url);
    assert!(
        wait_for_frames(&harness, handle, 10, Duration::from_secs(10)),
        "generation 2 frames must advance"
    );
    assert!(
        harness.backend.observe(&handle).is_empty(),
        "recovered listener must stay alive after frames advanced"
    );

    let _ = publisher.kill();
    let _ = publisher.wait();
    cleanup(&harness);
}

fn spawn_publisher(url: &str) -> std::process::Child {
    std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25",
            "-c:v",
            "flv1",
            "-f",
            "flv",
            url,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn RTMP publisher")
}

fn frames_of(harness: &Harness, handle: media_agent::pipeline::PipelineHandle) -> u64 {
    harness
        .backend
        .frame_progress()
        .snapshot()
        .into_iter()
        .find(|(h, _)| *h == handle)
        .map(|(_, frames)| frames)
        .unwrap_or(0)
}

fn wait_for_frames(
    harness: &Harness,
    handle: media_agent::pipeline::PipelineHandle,
    target: u64,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if frames_of(harness, handle) >= target {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}
