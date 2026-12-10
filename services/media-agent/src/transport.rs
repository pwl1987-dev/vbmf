//! Phase 0.7C-8: Transport 实现 — **API Boundary Model → wire 的序列化边界**。
//!
//! 0.7C-7 终审 + Contract Probe 锁定:
//! - **std-only 纪律**: 仅 std + serde_json + uuid, 零新 transport 依赖 (禁 axum/hyper/tower)。
//! - **五端点不发明**: `GET /health` (行为不变, 回归锚点) / `GET /api/v1/runtime` /
//!   `POST /api/v1/commands` / `GET /api/v1/events/projection` /
//!   `GET /api/v1/idempotency/boundary`; 未知 404 / 方法错 405 / 无 mgr 503。
//! - **无持久连接**: 每连接一请求后关闭 (协议模型不变, 不偷升级)。
//!   **R63-B1 并发契约修订（2026-09-06 显式修订·B0 契约）**: accept →
//!   per-connection std thread（`serve_forever`）——连接并发 ≠ 切换并发:
//!   查询端点可并发, 切换命令经 `ProgramExecutionRuntime::inner` 既有串行
//!   边界（零新全局锁）; std-only 维持; 慢读者只占自身连接线程
//!   （10s read timeout 不再冻结整个管理面——R62 实测 10.175s 的修复）。
//!   残留如实: 无连接数上限（诊断 127.0.0.1 回环前提·正式化归反向代理层）。
//! - **零触碰**: api_boundary / command / idempotency / runtime_query / event_projection /
//!   rpc 契约零改动; 本模块只做纯函数映射 + 路由 + 序列化。
//!
//! **v0.2 契约修订（R60 探针 §2.3/§7 + 用户六点裁决, 2026-09-06 显式修订——
//! 非静默扩面）**: ①命令词表增第 4 命令 `switch_program`（经
//! `SwitchDispatchPlane` 执行通道·架构评审=R60 裁决①）; ②`GET /api/v1/runtime`
//! 增顶层 `program_switch` 可选投影块（数据源唯一绑定 `observe_execution`·
//! 裁决③）。端点集合不变; 其余 0.7C 纪律（三平面分离/不可执行性/503 契约）
//! 原样维持。
//!
//! 红线: Observation≠Configuration / Semantic Intent≠Execution Plan / 0.7C-3 不可执行性
//! (map_command_request 零执行字段) / 0.7C-5 三平面分离 (status+classification 独立) /
//! 0.7C-7 NOTE (snapshot_kind 守门 / API 模型独立 / 不暴露 serde tag)。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use crate::api_boundary::{
    default_idempotency_boundary, to_api_query_snapshot, ApiCommandRequest, ApiCommandResponse,
    ApiErrorClass, ApiProjectionResponse, ApiQuerySnapshot,
};
use crate::command::{CommandEnvelope, CommandKind, CommandTarget};
use crate::graph_intent::GraphRuntimeIntent;
use crate::idempotency::{CommandIdempotency, IdempotentDispatch};
use crate::runtime_query::RuntimeQuery;
use crate::session::SessionId;

/// 请求体限长 (1 MiB, 防内存放大)。
pub const MAX_REQUEST_BYTES: usize = 1_048_576;

/// 管理面并发连接上限（防线程/FD 耗尽；无认证管理面的资源兜底）。
const MAX_CONCURRENT_CONNECTIONS: usize = 128;
/// 单请求总读时限（防 slowloris 逐字节拖死连接线程——每读 10s 超时挡不住持续微流）。
pub(crate) const MAX_REQUEST_DURATION: std::time::Duration = std::time::Duration::from_secs(30);
static ACTIVE_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

/// 连接计数守卫：线程退出（含 panic unwind）时归还计数。
struct ActiveConnGuard;
impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 非 UUID 字符串 command_id 的确定性 v5 派生命名空间 (幂等键稳定)。
/// 固定 128-bit 常量 (8-4-4-4-12 形态, 32 hex 数字)。
pub const COMMAND_ID_NAMESPACE: Uuid = Uuid::from_u128(0x62b79f8c_1a2e_4c3d_9f0b_5d6e7a8b9c0d);

/// Backend-neutral FFmpeg per-handle frame snapshot (handle, frame= counter).
pub type FfmpegFrameSnapshot = Arc<dyn Fn() -> Vec<(u64, u64)> + Send + Sync>;

/// Transport 依赖上下文。Query/Command 持 Option (生产路径无 mgr → 503 契约诚实);
/// events/agent_state/device_count 全路径可用。
#[derive(Clone)]
pub struct TransportContext {
    pub events: Arc<crate::events::RuntimeEventLog>,
    pub agent_state: Arc<Mutex<crate::health::AgentState>>,
    pub device_count: usize,
    pub query: Option<Arc<RuntimeQuery>>,
    pub idem: Option<Arc<CommandIdempotency>>,
    /// P1b: HLS 分片目录（A 方案静态文件面; 诊断路径自 `VBMF_OUTPUT_HLS_DIR` 接线,
    /// 生产/未配置 = None ⇒ `GET /hls/*` 503 契约诚实）。
    pub hls_dir: Option<String>,
    /// v0.2（R60 裁决③）: program_switch 事实回读平面——Query Plane 通道
    /// （只读 observe_execution; 命令执行通道在 CommandIdempotency 的
    /// dispatch plane 内, 两平面类型级隔离不互通）。None = 无活跃执行
    /// 平面 ⇒ runtime 投影块缺席（诚实缺席, 非 false）。
    pub switch_readback: Option<Arc<dyn crate::switch_dispatch_plane::SwitchReadbackPlane>>,
    /// W1 audit: FFmpeg lane per-handle frame snapshot (backend-neutral closure;
    /// the FFmpeg backend never registers HEALTH_ARCS entries). None for
    /// GStreamer/diagnostic contexts.
    pub ffmpeg_frames: Option<FfmpegFrameSnapshot>,
}

/// 请求解析结果 (method, path, body)。
pub struct ParsedRequest {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

/// **纯函数**: 从原始字节解析 HTTP 请求 (请求行 + Content-Length + body 限长)。
/// 畸形/超限/方法非 GET|POST → None (serve_connection 回 400)。
pub fn parse_request(buf: &[u8]) -> Option<ParsedRequest> {
    // 头部终止符 CRLFCRLF。
    let header_end = find_subslice(buf, b"\r\n\r\n")?;
    let head = std::str::from_utf8(&buf[..header_end]).ok()?;
    let lines: Vec<&str> = head.split("\r\n").collect();
    let request_line = lines.first()?.trim_end();
    let mut parts = request_line.splitn(3, ' ');
    let method = parts.next()?.to_ascii_uppercase();
    let path = parts.next()?.to_string();
    let _version = parts.next()?;
    if method != "GET" && method != "POST" {
        return None;
    }
    if path.is_empty() || !path.starts_with('/') {
        return None;
    }
    // Content-Length / Transfer-Encoding 严格解析（防请求走私，P2 / 2026-12-09 复核）：
    // - 重复 Content-Length（无论值是否相同）⇒ 拒绝（绝不「后者覆盖」）；
    // - 任何 Transfer-Encoding ⇒ 拒绝（本服务器不支持 chunked，绝不让 CL+TE 歧义进下游）；
    // - 非数字 / 超限 ⇒ 拒绝。
    let mut content_length: Option<usize> = None;
    let mut saw_transfer_encoding = false;
    for line in lines.iter().skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if name.eq_ignore_ascii_case("content-length") {
                if content_length.is_some() {
                    return None; // 重复 Content-Length ⇒ 走私风险，拒绝
                }
                content_length = Some(value.trim().parse::<usize>().ok()?);
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                saw_transfer_encoding = true;
            }
        }
    }
    if saw_transfer_encoding {
        return None; // 不支持 chunked：拒绝而非歧义解析
    }
    let content_length = content_length.unwrap_or(0);
    if content_length > MAX_REQUEST_BYTES {
        return None;
    }
    let body_start = header_end + 4;
    let body_part = &buf[body_start..];
    if body_part.len() < content_length {
        return None; // body 不完整 (单读模型: 视为畸形)。
    }
    Some(ParsedRequest {
        method,
        path,
        body: body_part[..content_length].to_vec(),
    })
}

/// **纯函数**: command_id 字符串 → CommandId (合法 UUID 直用; 否则确定性 v5 派生)。
pub fn command_id_from_string(s: &str) -> crate::command::CommandId {
    match Uuid::parse_str(s) {
        Ok(u) => crate::command::CommandId(u),
        Err(_) => crate::command::CommandId(Uuid::new_v5(&COMMAND_ID_NAMESPACE, s.as_bytes())),
    }
}

/// **纯函数**: ApiCommandRequest → CommandEnvelope (形状映射, 零执行字段)。
/// Err = 400 detail (未触 Runtime); 形状对但语义拒绝由 dispatch 平面表达 (200+Rejected)。
pub fn map_command_request(req: &ApiCommandRequest) -> Result<CommandEnvelope, String> {
    // 封闭词表守卫 (0.7C-3 不可执行性: 形状层拒绝, 未触 Runtime)。
    // v0.2（R60 裁决①）: 第 4 命令 switch_program 经显式契约修订加入。
    const KIND_VOCAB: &str = "start_session/stop_session/release_session/switch_program";
    if !matches!(
        req.kind.as_str(),
        "start_session" | "stop_session" | "release_session" | "switch_program"
    ) {
        return Err(format!(
            "unknown_command_kind: {} (封闭词表: {KIND_VOCAB})",
            req.kind
        ));
    }
    let kind = match req.kind.as_str() {
        "start_session" => CommandKind::StartSession,
        "stop_session" => CommandKind::StopSession,
        "switch_program" => CommandKind::SwitchProgram,
        _ => CommandKind::ReleaseSession, // 守卫已排除未知值, 此处必为 release_session
    };
    let target = match &req.target {
        crate::api_boundary::ApiCommandTarget::SessionById { session_id } => {
            let u = Uuid::parse_str(session_id)
                .map_err(|_| format!("invalid_session_id: {session_id} (须 canonical UUID)"))?;
            CommandTarget::SessionById {
                session_id: SessionId(u),
            }
        }
        crate::api_boundary::ApiCommandTarget::Session { intent } => {
            let intent = serde_json::from_value::<GraphRuntimeIntent>(intent.clone())
                .map_err(|e| format!("invalid_intent: {e}"))?;
            CommandTarget::Session { intent }
        }
        crate::api_boundary::ApiCommandTarget::SwitchProgram {
            session_id,
            target_device,
        } => {
            let sid = Uuid::parse_str(session_id)
                .map_err(|_| format!("invalid_session_id: {session_id} (须 canonical UUID)"))?;
            let dev = Uuid::parse_str(target_device).map_err(|_| {
                format!("invalid_target_device: {target_device} (须 canonical UUID)")
            })?;
            CommandTarget::SwitchProgram {
                session_id: SessionId(sid),
                target_device: dev,
            }
        }
    };
    Ok(CommandEnvelope {
        command_id: command_id_from_string(&req.command_id),
        kind,
        target,
        issued_at_ms: 0,
        requested_by: req.requested_by.clone(),
    })
}

/// **纯函数**: IdempotentDispatch → ApiCommandResponse (四出口封闭, **不暴露 Failed**;
/// 失败归因经 classification 传达 — 0.7C-5 三平面分离 + 0.7C-7 NOTE-2)。
pub fn map_dispatch(d: &IdempotentDispatch) -> ApiCommandResponse {
    let kind_str = |k: &CommandKind| match k {
        CommandKind::StartSession => "start_session",
        CommandKind::StopSession => "stop_session",
        CommandKind::ReleaseSession => "release_session",
        CommandKind::SwitchProgram => "switch_program",
    };
    match d {
        IdempotentDispatch::Executed(o) => ApiCommandResponse {
            command_id: o.command_id.0.to_string(),
            status: crate::api_boundary::ApiCommandStatus::Executed,
            kind: kind_str(&o.kind).into(),
            classification: o.classification.as_ref().map(ApiErrorClass::from),
            detail: o.detail.clone(),
        },
        IdempotentDispatch::Replayed(o) => ApiCommandResponse {
            command_id: o.command_id.0.to_string(),
            status: crate::api_boundary::ApiCommandStatus::Replayed,
            kind: kind_str(&o.kind).into(),
            classification: o.classification.as_ref().map(ApiErrorClass::from),
            detail: o.detail.clone(),
        },
        IdempotentDispatch::Conflict { .. } => ApiCommandResponse {
            command_id: String::new(),
            status: crate::api_boundary::ApiCommandStatus::Conflict,
            kind: String::new(),
            classification: Some(crate::api_boundary::ApiErrorClass::Conflict),
            detail: Some("same command_id with different payload".into()),
        },
        IdempotentDispatch::Rejected(r) => ApiCommandResponse {
            command_id: String::new(),
            status: crate::api_boundary::ApiCommandStatus::Rejected,
            kind: String::new(),
            classification: Some(crate::api_boundary::ApiErrorClass::Rejected),
            detail: Some(format!("{}: {}", r.code, r.detail)),
        },
    }
}

/// **路由**: (method, path, body) → (status, json_body)。纯逻辑, 注入 ctx 可测。
pub fn route(method: &str, path: &str, body: &[u8], ctx: &TransportContext) -> (u16, String) {
    match (method, path) {
        ("GET", "/health") => {
            let json = health_snapshot_json(
                &ctx.agent_state,
                ctx.device_count,
                ctx.ffmpeg_frames.as_ref().map(|f| f()).unwrap_or_default(),
            );
            (200, json.to_string())
        }
        ("GET", "/api/v1/runtime") => {
            let Some(query) = &ctx.query else {
                return not_available("runtime");
            };
            let mut snap: ApiQuerySnapshot = to_api_query_snapshot(&query.get_runtime_state());
            apply_program_switch(&mut snap, ctx.switch_readback.as_deref());
            (200, serde_json::to_string(&snap).unwrap_or_default())
        }
        ("POST", "/api/v1/commands") => {
            let Some(idem) = &ctx.idem else {
                return not_available("commands");
            };
            let req: ApiCommandRequest = match serde_json::from_slice(body) {
                Ok(r) => r,
                Err(e) => return (400, error_body(&format!("malformed_command_request: {e}"))),
            };
            let env = match map_command_request(&req) {
                Ok(env) => env,
                Err(detail) => return (400, error_body(&detail)),
            };
            let dispatch = idem.dispatch(&env);
            let resp = map_dispatch(&dispatch);
            (200, serde_json::to_string(&resp).unwrap_or_default())
        }
        ("GET", "/api/v1/events/projection") => {
            let drained = ctx.events.drain();
            let proj = crate::event_projection::project(&drained);
            let resp: ApiProjectionResponse = (&proj).into();
            (200, serde_json::to_string(&resp).unwrap_or_default())
        }
        ("GET", "/api/v1/idempotency/boundary") => {
            let boundary = default_idempotency_boundary();
            (200, serde_json::to_string(&boundary).unwrap_or_default())
        }
        // 已知 path 错误 method → 405。
        (_, "/health")
        | (_, "/api/v1/runtime")
        | (_, "/api/v1/events/projection")
        | (_, "/api/v1/idempotency/boundary") => (405, error_body("method_not_allowed")),
        ("GET", "/api/v1/commands") => (405, error_body("method_not_allowed")),
        _ => (404, error_body("not_found")),
    }
}

fn not_available(endpoint: &str) -> (u16, String) {
    (
        503,
        error_body(&format!(
            "service_unavailable: {endpoint} (session runtime not active)"
        )),
    )
}

/// /health 载荷单源（RCE-01A: prototype `/health` 与 internal control
/// `agent.health` 共用, 防两处漂移; 字段逐项不变——wire 回归锚点锁定）。
pub(crate) fn health_snapshot_json(
    agent_state: &Arc<Mutex<crate::health::AgentState>>,
    device_count: usize,
    ffmpeg_frames: Vec<(u64, u64)>,
) -> serde_json::Value {
    let st = *agent_state.lock().unwrap();
    let dropped = crate::pipeline::dropped_bus_events();
    // P1-6: per-pipeline observability (drop/clock-lost attribution). Additive
    // wire field; process-wide counters above stay for compatibility.
    let mut pipelines: Vec<serde_json::Value> = Vec::new();
    // Handles are per-backend identities: a GStreamer handle N and an FFmpeg
    // handle N are different pipelines. Dedupe on (backend, handle), never on
    // the numeric value alone (parallel sessions made the latter drop the
    // FFmpeg row whenever a GStreamer pipeline used the same handle).
    let mut seen: std::collections::HashSet<(&'static str, u64)> = std::collections::HashSet::new();
    for (handle, health) in crate::pipeline_events::per_pipeline_health() {
        seen.insert(("gstreamer", handle.0));
        pipelines.push(serde_json::json!({
            "handle": handle.0,
            "backend": "gstreamer",
            "dropped_bus_events": health.dropped_bus_events,
            "clock_lost_events": health.clock_lost_events,
            "video_frame_count": health.video_frame_count,
            "audio_frame_count": health.audio_frame_count,
        }));
    }
    // FFmpeg lane: frame= counters are the only per-pipeline observation. Bus
    // drop/clock-lost are GStreamer-specific metrics; report 0 for FFmpeg and
    // label the backend so operators do not read them as global truth.
    for (handle, frames) in ffmpeg_frames {
        if seen.insert(("ffmpeg", handle)) {
            pipelines.push(serde_json::json!({
                "handle": handle,
                "backend": "ffmpeg",
                "dropped_bus_events": 0,
                "clock_lost_events": 0,
                "video_frame_count": frames,
                "audio_frame_count": 0,
                "frames": frames,
            }));
        }
    }
    let active = pipelines.len();
    serde_json::json!({
        "state": st,
        "devices": device_count,
        "active_pipelines": active,
        "dropped_bus_events": dropped,
        "clock_lost_events": crate::pipeline::clock_lost_events(),
        "pipelines": pipelines,
    })
}

/// v0.2（R60 裁决③）: `program_switch` 投影合并——Query Plane 事实回读
/// （只读 observe_execution; canonical 状态面不携带）。平面缺席/已
/// teardown（observe None）⇒ 块保持 null（诚实缺席, 非 false）。
/// pub(crate)（RCE-01A）: internal control `runtime.query` 复用同一合并逻辑。
pub(crate) fn apply_program_switch(
    snap: &mut ApiQuerySnapshot,
    plane: Option<&dyn crate::switch_dispatch_plane::SwitchReadbackPlane>,
) {
    if let Some(plane) = plane {
        if let Some(obs) = plane.observe() {
            snap.program_switch = Some(crate::api_boundary::to_api_program_switch(
                &plane.session_id(),
                &obs,
            ));
        }
    }
}

fn error_body(msg: &str) -> String {
    serde_json::json!({ "error": msg }).to_string()
}

// === P1b: 静态文件面前置层（A 方案裁定） ======================================

/// 最小 Web Console 页（内嵌 const, 无构建链/无磁盘依赖）。
/// 状态全部来自 1s 活轮询（/health + /api/v1/runtime）——诚实状态红线:
/// 输出停止后 phase/outputs 如实变化, 绝不虚报 RUNNING/READY。
/// Start/Stop 全走既有 POST /api/v1/commands（零新 API）; sink kind 由
/// /hls/index.m3u8 可达性诚实推导（页面看不到 env）。
const INDEX_HTML: &str = r#"<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8">
<title>VBMF Prototype Console</title>
<script src="https://cdn.jsdelivr.net/npm/hls.js@1.5.20/dist/hls.min.js"></script>
<style>
 body{font-family:Consolas,monospace;background:#111;color:#ddd;margin:0;padding:16px}
 h1{font-size:18px;color:#7fd} .row{margin:4px 0} .ok{color:#7f7} .bad{color:#f77}
 video{background:#000;width:640px;max-width:100%} button{margin-right:8px;padding:6px 18px}
 #vid_err{color:#f77;display:none} pre{color:#888;font-size:11px}
</style></head><body>
<h1>VBMF Prototype — CH01</h1>
<div class="row">AGENT <span id="agent">…</span> | DEVICES <span id="devices">…</span></div>
<div class="row">SDI <span id="sdi">…</span> | SESSION <span id="phase">…</span> | OUTPUT <span id="outputs">…</span></div>
<div class="row" id="inputs">…</div>
<div class="row"><button id="btn_start">Start</button><button id="btn_stop">Stop</button>
 <span id="cmd"> </span></div>
<video id="video" controls muted autoplay></video>
<div id="vid_err">HLS UNAVAILABLE</div>
<pre>Video 1080p H.264/AAC · HLS live window · Start/Stop = Session 生命周期</pre>
<script>
const $=id=>document.getElementById(id);
let sinkKind="hls";
// UUID: crypto.randomUUID 仅安全上下文（LAN plain HTTP 不可用）→ getRandomValues v4 回退。
function uuid(){
 if(crypto.randomUUID)return crypto.randomUUID();
 const b=crypto.getRandomValues(new Uint8Array(16));b[6]=b[6]&0x0f|0x40;b[8]=b[8]&0x3f|0x80;
 const x=[...b].map(n=>n.toString(16).padStart(2,"0")).join("");
 return `${x.slice(0,8)}-${x.slice(8,12)}-${x.slice(12,16)}-${x.slice(16,20)}-${x.slice(20)}`;
}
async function cmd(kind,body){
 $("btn_start").disabled=true;$("btn_stop").disabled=true;
 try{const c=await(await fetch("/api/v1/commands",{method:"POST",
  headers:{"Content-Type":"application/json"},body:JSON.stringify(body)})).json();
  $("cmd").textContent=kind+": "+JSON.stringify(c);
 }catch(e){$("cmd").textContent=kind+" err";}
 $("btn_start").disabled=false;$("btn_stop").disabled=false;
}
async function poll(){
 try{
  const h=await(await fetch("/health")).json();
  const r=await(await fetch("/api/v1/runtime")).json();
  const st=(h.state||"?").toLowerCase(); // wire 值 "Ready"/"Capturing" 首字母大写（serde 默认）
  $("agent").textContent=h.state||"?";$("agent").className=st==="ready"||st==="capturing"?"ok":"bad";
  $("devices").textContent=(r.devices||[]).length;
  const ss=r.sessions||[];
  const s=ss.find(x=>x.phase==="running")||ss[0]; // 优先活动会话（HashMap 无序——绝不依赖列表序）
  $("phase").textContent=s?s.phase:"none";
  $("phase").className=s&&s.phase==="running"?"ok":"bad";
  const outs=(s&&s.outputs)||[];
  // Alpha-1: 输入行（多输入可见性; 序保持; 显示 uuid 前 8 位——Channel 聚合色/期望数
  // 对比属 Alpha-2 Switch 阶段, 本期只如实逐行呈现）
  const ins=(s&&s.inputs)||[];
  $("inputs").textContent=ins.length
    ?ins.map((x,i)=>`IN${i+1} dev-${x.id.slice(0,8)} h${x.handle}`).join(" | ")
    :"INPUTS: none";
  $("outputs").textContent=outs.length?outs.join("+").toUpperCase():"ANALYSIS-ONLY";
  // 物化历史与会话并存: 仅活动会话的输出亮绿, 停止后调暗（不误导"正在输出"）
  $("outputs").className=outs.length&&s&&s.phase==="running"?"ok":"bad";
  $("sdi").textContent=st==="ready"?"● LOCKED":"○ "+(h.state||"?");
  $("sdi").className=st==="ready"?"ok":"bad";
 }catch(e){$("agent").textContent="API ERR";$("agent").className="bad";}
}
async function probeHls(){try{const q=await fetch("/hls/index.m3u8");sinkKind=q.ok?"hls":"rtmp";}catch(e){sinkKind="rtmp";}}
async function start(){
 const r=await(await fetch("/api/v1/runtime")).json();
 const dev=(r.devices||[])[0]; if(!dev){$("cmd").textContent="no device";return;}
 await cmd("start",{command_id:uuid(),kind:"start_session",requested_by:"p1b-console",
  target:{target_type:"session",intent:{version:"1.0",devices:[{device_id:dev.id,role:"CAPTURE",
  pipeline:{source:{kind:"decklink",device_id:dev.id},sink:{kind:sinkKind}}}]}}});
}
async function stop(){
 const r=await(await fetch("/api/v1/runtime")).json();
 const ss=r.sessions||[];
 const s=ss.find(x=>x.phase==="running"); if(!s){$("cmd").textContent="no running session";return;}
 // wire id "session-<hex32>" → canonical dashed UUID（commands 平面要求）
 const h=s.id.replace("session-","");
 const sid=h.length===32?`${h.slice(0,8)}-${h.slice(8,12)}-${h.slice(12,16)}-${h.slice(16,20)}-${h.slice(20)}`:s.id;
 await cmd("stop",{command_id:uuid(),kind:"stop_session",requested_by:"p1b-console",
  target:{target_type:"session_by_id",session_id:sid}});
}
function initVideo(){
 const v=$("video");
 if(v.canPlayType("application/vnd.apple.mpegurl")){v.src="/hls/index.m3u8";return;}
 if(window.Hls&&Hls.isSupported()){
  const h=new Hls({liveDurationInfinity:true});
  h.loadSource("/hls/index.m3u8");h.attachMedia(v);
  h.on(Hls.Events.ERROR,(_,d)=>{if(d.fatal){$("vid_err").style.display="block";}});
 }else{$("vid_err").style.display="block";}
}
$("btn_start").onclick=start;$("btn_stop").onclick=stop;
probeHls().then(initVideo);setInterval(poll,1000);poll();
</script></body></html>"#;

/// P1b: 静态文件面前置层 —— 在既有 `route()` **之前**拦截（A 方案裁定）。
///
/// 仅处理 `GET /`（内嵌控制台页）与 `GET /hls/{单文件名}`（分片服务）;
/// 其余返回 `None` 落回既有五端点 route 表（冻结语义逐字节不变）。
/// 静态文件面**不是 API 资源**（无幂等/无命令; 生产 hls_dir=None ⇒ 503 契约诚实）。
fn static_response(
    method: &str,
    path: &str,
    hls_dir: Option<&str>,
) -> Option<(u16, &'static str, Vec<u8>)> {
    let json_err =
        |code: u16, msg: &str| Some((code, "application/json", error_body(msg).into_bytes()));
    match path {
        "/" => {
            if method == "GET" {
                Some((
                    200,
                    "text/html; charset=utf-8",
                    INDEX_HTML.as_bytes().to_vec(),
                ))
            } else {
                json_err(405, "method_not_allowed")
            }
        }
        p if p == "/hls" || p.starts_with("/hls/") => {
            if method != "GET" {
                return json_err(405, "method_not_allowed");
            }
            let Some(dir) = hls_dir else {
                return json_err(503, "service_unavailable: /hls/* (hls_dir not configured)");
            };
            let name = p.strip_prefix("/hls/").unwrap_or("");
            serve_hls_file(dir, name, json_err)
        }
        _ => None,
    }
}

/// 分片服务: 仅单文件名 + 白名单字符集（`[A-Za-z0-9._-]`, 首字符非 `.`）——
/// 拒绝穿越/子目录/绝对路径/编码花招; MIME 仅 `.m3u8`/`.ts`（不发明通用文件服务）。
fn serve_hls_file(
    dir: &str,
    name: &str,
    json_err: impl Fn(u16, &str) -> Option<(u16, &'static str, Vec<u8>)>,
) -> Option<(u16, &'static str, Vec<u8>)> {
    let name_ok = !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !name_ok {
        return json_err(404, "not_found");
    }
    let mime = if name.ends_with(".m3u8") {
        "application/vnd.apple.mpegurl"
    } else if name.ends_with(".ts") {
        "video/mp2t"
    } else {
        return json_err(404, "not_found");
    };
    match std::fs::read(std::path::Path::new(dir).join(name)) {
        Ok(bytes) => Some((200, mime, bytes)),
        Err(_) => json_err(404, "not_found"),
    }
}

/// 连接处理: 读→解析→路由→写 (无持久连接, 处理完关闭)。
/// 读模型: 累积至 `parse_request` 成功 (头部+body 完整) 或连接关闭/超限;
/// 由 `serve_forever` 在每连接一线程内调用（R63-B1——慢读者只阻塞自身）。
pub fn serve_connection(mut stream: TcpStream, ctx: &TransportContext) {
    let started = std::time::Instant::now();
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut parsed: Option<ParsedRequest> = None;
    loop {
        // 总请求时限：slowloris 每 9s 发 1 字节可绕过单次 10s read timeout，必须有总量上限。
        if started.elapsed() > MAX_REQUEST_DURATION {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break, // 对端关闭。
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_REQUEST_BYTES + 8192 {
                    break; // 超限 (含头部), 防内存放大。
                }
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    if let Some(req) = parse_request(&buf) {
                        parsed = Some(req);
                        break;
                    }
                    // 头部完整但 body 未齐 (或畸形): 继续读至完整/关闭/超限。
                }
            }
            Err(_) => break,
        }
    }
    let (status, ctype, body): (u16, &str, Vec<u8>) = match parsed {
        Some(req) => {
            // P1b: 静态文件面前置层先行; None ⇒ 既有 route()（五端点冻结）。
            if let Some((s, ct, b)) =
                static_response(&req.method, &req.path, ctx.hls_dir.as_deref())
            {
                (s, ct, b)
            } else {
                let (s, b) = route(&req.method, &req.path, &req.body, ctx);
                (s, "application/json", b.into_bytes())
            }
        }
        None if buf.is_empty() => (
            400,
            "application/json",
            error_body("empty_request").into_bytes(),
        ),
        None => (
            400,
            "application/json",
            error_body("malformed_request").into_bytes(),
        ),
    };
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let mut resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    resp.extend_from_slice(&body);
    let _ = stream.write_all(&resp);
    let _ = stream.flush();
}

/// R63-B1: accept → per-connection std::thread（B0 契约 §2）。
/// **HTTP 连接并发 ≠ 切换并发**: 查询端点（/health·/runtime·/events）并发
/// 服务; POST 切换命令经 idempotency→plane→`ProgramExecutionRuntime::inner`
/// 既有串行边界（零新全局锁）。std-only（无 tokio/axum/hyper/tower）;
/// `Connection: close` 协议模型不变。socket 超时（读 10s/写 30s）只约束
/// 单个连接——停滞读者占住自身线程, 不再冻结管理面（R62 实测 10.175s
/// 单 accept 铁证的修复）。残留如实: 无连接数上限（诊断 127.0.0.1 回环
/// 绑定前提; 正式化归反向代理层）。
pub fn serve_forever(listener: TcpListener, ctx: TransportContext) {
    loop {
        // 2026-12-10 复核：`incoming().flatten()` 会静默丢弃 accept 错误并立即
        // 重试——EMFILE/ENFILE 下管理面线程 100% CPU 自旋。显式记录并退避。
        let (stream, _peer) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(e) => {
                tracing::error!(error = %e, "管理面 accept 失败 (退避 100ms)");
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
        };
        // 并发连接上限：超限直接关闭（不 spawn 线程），防线程/FD 耗尽。
        if ACTIVE_CONNECTIONS.load(Ordering::SeqCst) >= MAX_CONCURRENT_CONNECTIONS {
            tracing::warn!(
                limit = MAX_CONCURRENT_CONNECTIONS,
                "管理面连接数达上限，拒绝新连接"
            );
            drop(stream);
            continue;
        }
        // P1b: socket 超时（review Important#4）——每连接线程内防停滞读者
        // /空闲连接永久占用（原型级加固; 正式化记档 §7）。
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(30)));
        ACTIVE_CONNECTIONS.fetch_add(1, Ordering::SeqCst);
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("vbmf-transport-conn".into())
            .spawn(move || {
                let _guard = ActiveConnGuard;
                serve_connection(stream, &ctx);
            });
        if let Err(e) = spawned {
            // spawn 失败时闭包（含 stream）被丢弃 → 连接关闭；归还计数。
            ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
            tracing::error!(error = %e, "transport connection thread spawn failed");
        }
    }
}

/// 子串查找 (避免引入 memchr 依赖; 数据量小, 线性扫描足够)。
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

// === 单元测试 (feature 无关: 纯函数级) ========================================

#[cfg(test)]
mod tests {
    use super::*;

    // ── P1b: 静态文件面前置层（A 方案裁定; 五端点 route 表不动） ────────────────

    #[test]
    fn transport_rt_01_static_root_serves_console() {
        let (code, ctype, body) = static_response("GET", "/", None).expect("GET / 必须命中静态层");
        assert_eq!(code, 200);
        assert_eq!(ctype, "text/html; charset=utf-8");
        let html = String::from_utf8(body).unwrap();
        assert!(html.contains("VBMF"), "页面必须是 VBMF 控制台");
        assert!(html.contains("/api/v1/runtime"), "页面轮询既有 API");
    }

    #[test]
    fn transport_rt_01_static_root_wrong_method_405() {
        let (code, _, _) = static_response("POST", "/", None).expect("命中静态层");
        assert_eq!(code, 405);
    }

    #[test]
    fn transport_rt_01_hls_without_dir_503() {
        let (code, _, body) = static_response("GET", "/hls/index.m3u8", None).expect("命中静态层");
        assert_eq!(code, 503, "hls_dir 未配置 ⇒ 契约诚实 503");
        assert!(String::from_utf8(body).unwrap().contains("hls_dir"));
    }

    #[test]
    fn transport_rt_01_hls_traversal_rejected() {
        for path in [
            "/hls/..",
            "/hls/../secret",
            "/hls/a/b",
            "/hls/",
            "/hls/.hidden",
            "/hls/%2e%2e",
            "/hls/x;rm",
        ] {
            let resp = static_response("GET", path, Some("/tmp"));
            let (code, _, _) = resp.unwrap_or_else(|| panic!("{path} 应命中静态层"));
            assert_ne!(code, 200, "{path} 穿越样本必须拒绝");
        }
    }

    #[test]
    fn transport_rt_01_hls_serves_file_with_mime() {
        let dir = std::env::temp_dir().join("p1b_hls_test_mime");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.m3u8"), b"#EXTM3U\n").unwrap();
        std::fs::write(dir.join("seg00001.ts"), [0x47u8, 0x40, 0x00, 0x10]).unwrap();
        let d = dir.to_str().unwrap();

        let (code, ctype, body) = static_response("GET", "/hls/index.m3u8", Some(d)).expect("命中");
        assert_eq!((code, ctype), (200, "application/vnd.apple.mpegurl"));
        assert_eq!(body, b"#EXTM3U\n");

        let (code, ctype, body) =
            static_response("GET", "/hls/seg00001.ts", Some(d)).expect("命中");
        assert_eq!((code, ctype), (200, "video/mp2t"));
        assert_eq!(body, vec![0x47u8, 0x40, 0x00, 0x10], "分片字节与磁盘一致");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transport_rt_01_hls_unknown_extension_404() {
        let dir = std::env::temp_dir().join("p1b_hls_test_ext");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("evil.sh"), b"#!/bin/sh\n").unwrap();
        let (code, _, _) =
            static_response("GET", "/hls/evil.sh", Some(dir.to_str().unwrap())).expect("命中");
        assert_eq!(code, 404, "不发明通用文件服务: 仅 m3u8/ts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transport_rt_01_static_other_paths_fall_through() {
        for p in ["/health", "/api/v1/runtime", "/api/v1/commands", "/nope"] {
            assert!(
                static_response("GET", p, Some("/tmp")).is_none(),
                "{p} 必须落回既有 route()（五端点冻结）"
            );
        }
    }

    /// review Important#1 锚: /health 的 `state` wire 值为 **首字母大写**
    /// （serde 默认, "Ready"/"Capturing"）——页面 JS 按小写比较, 此锚防大小写漂移复发。
    #[test]
    fn transport_rt_01_health_state_wire_casing_anchor() {
        let ctx = TransportContext {
            events: Arc::new(crate::events::RuntimeEventLog::new()),
            agent_state: Arc::new(Mutex::new(crate::health::AgentState::Ready)),
            device_count: 1,
            query: None,
            idem: None,
            hls_dir: None,
            switch_readback: None,
            ffmpeg_frames: None,
        };
        let (code, body) = route("GET", "/health", &[], &ctx);
        assert_eq!(code, 200);
        assert!(
            body.contains("\"state\":\"Ready\""),
            "wire 大小写锚失效: {body}"
        );
    }

    /// parse_request: 合法 GET (无 body) / 合法 POST + body / 无 Content-Length /
    /// 超限 / 畸形请求行 / 未知方法。
    #[test]
    fn transport_rt_01_parse_request_shapes() {
        let get = b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n";
        let r = parse_request(get).expect("GET 应解析");
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/health");
        assert!(r.body.is_empty());

        let body = b"\"hello\"";
        let post = format!(
            "POST /api/v1/commands HTTP/1.1\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            std::str::from_utf8(body).unwrap()
        );
        let r = parse_request(post.as_bytes()).expect("POST+body 应解析");
        assert_eq!(r.method, "POST");
        assert_eq!(r.path, "/api/v1/commands");
        assert_eq!(r.body, body);

        // body 不完整 (Content-Length 声明大于实际) → None。
        let short = b"POST /x HTTP/1.1\r\nContent-Length: 100\r\n\r\n\"ab\"";
        assert!(parse_request(short).is_none());

        // 超限 Content-Length → None。
        let huge = format!(
            "POST /x HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_REQUEST_BYTES + 1
        );
        assert!(parse_request(huge.as_bytes()).is_none());

        // 无头部终止符 → None。
        assert!(parse_request(b"GET /health HTTP/1.1").is_none());

        // 未知方法 → None。
        let del = b"DELETE /health HTTP/1.1\r\n\r\n";
        assert!(parse_request(del).is_none());

        // 空 path → None。
        let nopath = b"GET  HTTP/1.1\r\n\r\n";
        assert!(parse_request(nopath).is_none());
    }

    /// command_id 字符串映射: 合法 UUID 直用 (确定性) / 非法 v5 派生 (同串同值, 幂等稳定)。
    #[test]
    fn transport_rt_01_command_id_mapping_deterministic() {
        let a = command_id_from_string("6f9d1c2e-3b4a-5c6d-7e8f-9a0b1c2d3e4f");
        let b = command_id_from_string("6f9d1c2e-3b4a-5c6d-7e8f-9a0b1c2d3e4f");
        assert_eq!(a.0, b.0, "同串同值 (幂等键稳定)");
        // 非法 UUID → v5 派生 (非 nil, 确定性)。
        let c = command_id_from_string("client-abc-123");
        let d = command_id_from_string("client-abc-123");
        assert_eq!(c.0, d.0);
        assert_ne!(c.0, Uuid::nil());
        // 合法与派生不同值。
        assert_ne!(a.0, c.0);
    }

    /// map_command_request: kind 三词表封闭 (未知→Err) / target 二选一 /
    /// SessionById UUID 非法→Err / Session intent 反序列化失败→Err / 合法全链。
    #[test]
    fn transport_rt_01_map_command_request() {
        let ok_by_id = ApiCommandRequest {
            command_id: "client-1".into(),
            kind: "stop_session".into(),
            target: crate::api_boundary::ApiCommandTarget::SessionById {
                session_id: "6f9d1c2e-3b4a-5c6d-7e8f-9a0b1c2d3e4f".into(),
            },
            requested_by: "ops".into(),
        };
        let env = map_command_request(&ok_by_id).expect("合法 SessionById 应成功");
        assert_eq!(env.kind, CommandKind::StopSession);

        let ok_session = ApiCommandRequest {
            command_id: "client-2".into(),
            kind: "start_session".into(),
            target: crate::api_boundary::ApiCommandTarget::Session {
                intent: serde_json::json!({"version": "1.0", "devices": []}),
            },
            requested_by: "ops".into(),
        };
        let env2 = map_command_request(&ok_session).expect("合法 Session 应成功");
        assert_eq!(env2.kind, CommandKind::StartSession);

        // 未知 kind → Err (400)。
        let bad_kind = ApiCommandRequest {
            command_id: "x".into(),
            kind: "delete_session".into(),
            target: crate::api_boundary::ApiCommandTarget::SessionById {
                session_id: "6f9d1c2e-3b4a-5c6d-7e8f-9a0b1c2d3e4f".into(),
            },
            requested_by: "ops".into(),
        };
        assert!(map_command_request(&bad_kind).is_err());

        // SessionById UUID 非法 → Err。
        let bad_sid = ApiCommandRequest {
            command_id: "x".into(),
            kind: "stop_session".into(),
            target: crate::api_boundary::ApiCommandTarget::SessionById {
                session_id: "not-a-uuid".into(),
            },
            requested_by: "ops".into(),
        };
        assert!(map_command_request(&bad_sid).is_err());
    }

    /// map_dispatch: 四出口封闭 (Executed/Replayed/Conflict/Rejected) +
    /// classification 映射 + 不暴露 failed (serde 断言)。
    #[test]
    fn transport_rt_01_map_dispatch_four_exits() {
        let outcome = crate::command::CommandOutcome {
            command_id: crate::command::CommandId(Uuid::nil()),
            kind: CommandKind::StopSession,
            status: crate::command::CommandStatus::Executed,
            detail: None,
            classification: None,
        };
        let resp = map_dispatch(&IdempotentDispatch::Executed(outcome.clone()));
        assert_eq!(resp.status, crate::api_boundary::ApiCommandStatus::Executed);
        let json = serde_json::to_string(&resp).unwrap();
        assert!(!json.contains("\"failed\""), "不暴露 failed");

        let resp_replayed = map_dispatch(&IdempotentDispatch::Replayed(outcome.clone()));
        assert_eq!(
            resp_replayed.status,
            crate::api_boundary::ApiCommandStatus::Replayed
        );

        let resp_conflict = map_dispatch(&IdempotentDispatch::Conflict {
            command_id: crate::command::CommandId(Uuid::nil()),
            expected: crate::idempotency::CommandFingerprint("a".into()),
            actual: crate::idempotency::CommandFingerprint("b".into()),
        });
        assert_eq!(
            resp_conflict.status,
            crate::api_boundary::ApiCommandStatus::Conflict
        );
        assert_eq!(
            resp_conflict.classification,
            Some(crate::api_boundary::ApiErrorClass::Conflict)
        );

        let resp_rejected = map_dispatch(&IdempotentDispatch::Rejected(
            crate::command::CommandRejection {
                code: "empty_requester".into(),
                detail: "requested_by 不得为空".into(),
            },
        ));
        assert_eq!(
            resp_rejected.status,
            crate::api_boundary::ApiCommandStatus::Rejected
        );
    }

    /// route 路由表: 404 未知 / 405 方法错 / 503 无 mgr (query/idem None) /
    /// 200 /health 形状不变 / 200 boundary。
    #[test]
    fn transport_rt_01_route_table() {
        let ctx = TransportContext {
            events: Arc::new(crate::events::RuntimeEventLog::new()),
            agent_state: Arc::new(Mutex::new(crate::health::AgentState::Ready)),
            device_count: 3,
            query: None,
            idem: None,
            hls_dir: None,
            switch_readback: None,
            ffmpeg_frames: None,
        };
        // 404 未知。
        let (code, body) = route("GET", "/nope", &[], &ctx);
        assert_eq!(code, 404);
        assert!(body.contains("not_found"));

        // 405 方法错 (POST /health)。
        let (code, _) = route("POST", "/health", &[], &ctx);
        assert_eq!(code, 405);

        // 503 无 mgr (runtime/commands)。
        let (code, body) = route("GET", "/api/v1/runtime", &[], &ctx);
        assert_eq!(code, 503);
        assert!(body.contains("service_unavailable"));
        let (code, _) = route("POST", "/api/v1/commands", b"{}", &ctx);
        assert_eq!(code, 503);

        // 200 /health 形状不变 (回归锚点: 五字段齐全)。
        let (code, body) = route("GET", "/health", &[], &ctx);
        assert_eq!(code, 200);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(v.get("state").is_some());
        assert!(v.get("devices").is_some());
        assert_eq!(v["devices"], 3);
        assert!(v.get("active_pipelines").is_some());
        assert!(v.get("dropped_bus_events").is_some());
        assert!(v.get("clock_lost_events").is_some());
        assert!(
            v.get("pipelines").is_some_and(|p| p.is_array()),
            "P1-6: per-pipeline health snapshot present"
        );

        // 200 boundary (全路径, 无 mgr 依赖)。
        let (code, body) = route("GET", "/api/v1/idempotency/boundary", &[], &ctx);
        assert_eq!(code, 200);
        assert!(body.contains("process_local"));
    }

    /// TRANSPORT-RT-01 Simulation 层: serve_connection 端到端 (真实 loopback TCP) —
    /// bind 127.0.0.1:0 (临时端口) → accept 单连接 → 客户端发 GET /health →
    /// 断言 200 + Content-Type + 响应体五字段齐全 (/health 回归锚点, 无硬件依赖)。
    #[test]
    fn transport_rt_01_loopback_http() {
        use std::io::{Read, Write};
        // 临时端口 (127.0.0.1:0 → 内核分配), 避免端口冲突。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local_addr");
        let ctx = TransportContext {
            events: Arc::new(crate::events::RuntimeEventLog::new()),
            agent_state: Arc::new(Mutex::new(crate::health::AgentState::Ready)),
            device_count: 42,
            query: None,
            idem: None,
            hls_dir: None,
            switch_readback: None,
            ffmpeg_frames: None,
        };
        // 服务端: accept 单连接 → serve_connection (处理完关闭, 无持久连接)。
        let server = std::thread::spawn(move || {
            let (stream, _peer) = listener.accept().expect("accept");
            serve_connection(stream, &ctx);
        });
        // 客户端: 连接 → 发 GET /health → 读至 EOF (服务端写完关闭)。
        let mut client = std::net::TcpStream::connect(addr).expect("connect");
        client
            .write_all(b"GET /health HTTP/1.1\r\nHost: loopback-test\r\n\r\n")
            .expect("write request");
        let mut resp = String::new();
        client.read_to_string(&mut resp).expect("read response");
        // 状态行 200 + JSON Content-Type。
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "应 200: {resp}");
        assert!(resp.contains("Content-Type: application/json"));
        // 响应体 (CRLFCRLF 之后) 五字段齐全 (回归锚点)。
        let body = resp.split("\r\n\r\n").nth(1).expect("response body 存在");
        let v: serde_json::Value = serde_json::from_str(body).expect("body 可解析 JSON");
        assert!(v.get("state").is_some());
        assert_eq!(v["devices"], 42);
        assert!(v.get("active_pipelines").is_some());
        assert!(v.get("dropped_bus_events").is_some());
        assert!(v.get("clock_lost_events").is_some());
        let _ = server.join();
    }

    #[test]
    fn transport_rt_01_health_includes_ffmpeg_pipeline_snapshot() {
        // FFmpeg pipelines never register HEALTH_ARCS; /health must still show
        // them (backend label + frame= counter), otherwise active_pipelines=0
        // while Capturing (3am operator blind spot).
        let ctx = TransportContext {
            events: Arc::new(crate::events::RuntimeEventLog::new()),
            agent_state: Arc::new(Mutex::new(crate::health::AgentState::Capturing)),
            device_count: 1,
            query: None,
            idem: None,
            hls_dir: None,
            switch_readback: None,
            ffmpeg_frames: Some(Arc::new(|| vec![(42u64, 100u64)]) as FfmpegFrameSnapshot),
        };
        let (code, body) = route("GET", "/health", &[], &ctx);
        assert_eq!(code, 200);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let pipelines = v["pipelines"].as_array().expect("pipelines array");
        assert!(pipelines
            .iter()
            .any(|p| { p["backend"] == "ffmpeg" && p["handle"] == 42 && p["frames"] == 100 }));
        assert_eq!(
            v["active_pipelines"].as_u64().unwrap() as usize,
            pipelines.len(),
            "active_pipelines counts both backends"
        );
    }

    /// Backend identity is part of the pipeline identity: a GStreamer handle and
    /// an FFmpeg handle with the same numeric value are different pipelines. The
    /// health projection must keep both rows (old dedupe dropped FFmpeg when a
    /// GStreamer test/session happened to use the same number).
    #[test]
    fn transport_rt_01_health_keeps_ffmpeg_row_on_handle_collision() {
        let handle = 424_242u64;
        crate::pipeline_events::HEALTH_ARCS.lock().unwrap().insert(
            crate::pipeline::PipelineHandle(handle),
            Arc::new(Mutex::new(crate::pipeline::PipelineHealth::default())),
        );
        let ctx = TransportContext {
            events: Arc::new(crate::events::RuntimeEventLog::new()),
            agent_state: Arc::new(Mutex::new(crate::health::AgentState::Capturing)),
            device_count: 1,
            query: None,
            idem: None,
            hls_dir: None,
            switch_readback: None,
            ffmpeg_frames: Some(Arc::new(move || vec![(handle, 7u64)]) as FfmpegFrameSnapshot),
        };
        let (code, body) = route("GET", "/health", &[], &ctx);
        assert_eq!(code, 200);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let pipelines = v["pipelines"].as_array().expect("pipelines array");
        assert!(
            pipelines
                .iter()
                .any(|p| p["backend"] == "gstreamer" && p["handle"] == handle),
            "gstreamer row missing: {pipelines:?}"
        );
        assert!(
            pipelines
                .iter()
                .any(|p| p["backend"] == "ffmpeg" && p["handle"] == handle && p["frames"] == 7),
            "ffmpeg row must survive numeric handle collision: {pipelines:?}"
        );
        assert_eq!(
            v["active_pipelines"].as_u64().unwrap() as usize,
            pipelines.len(),
            "both backends count as distinct active pipelines"
        );
        crate::pipeline_events::HEALTH_ARCS
            .lock()
            .unwrap()
            .remove(&crate::pipeline::PipelineHandle(handle));
    }

    // ── v0.2 Control Plane Expansion（R60 裁决①③）──────────────────────────

    /// 假读回平面（Query Plane 通道测试——命令面 Fake 见 idempotency 测试）。
    struct FakeReadback {
        sid: crate::session::SessionId,
        obs: Option<crate::contracts::switch::ProgramExecutionObservation>,
    }
    impl crate::switch_dispatch_plane::SwitchReadbackPlane for FakeReadback {
        fn observe(&self) -> Option<crate::contracts::switch::ProgramExecutionObservation> {
            self.obs.clone()
        }
        fn session_id(&self) -> crate::session::SessionId {
            self.sid
        }
    }

    fn empty_observation(
        active: Option<uuid::Uuid>,
    ) -> crate::contracts::switch::ProgramExecutionObservation {
        crate::contracts::switch::ProgramExecutionObservation {
            program: crate::contracts::switch::ProgramObservation {
                observed_active: active,
                video_active: active,
                audio_active: active,
                switch_epoch: 1,
                input_pts: Vec::new(),
                program_video_pts: None,
                program_audio_pts: None,
                program_video_pts_state: crate::pipeline::PtsMonotonicity::Unknown,
                program_audio_pts_state: crate::pipeline::PtsMonotonicity::Unknown,
                program_video_frames: 0,
                program_audio_frames: 0,
            },
            timeline: crate::program_timeline::TimelineObservation::no_evidence(
                crate::program_timeline::ProgramEpoch(0),
                0,
            ),
        }
    }

    /// 词表守卫: switch_program 过形状层; 未知 kind 报四词封闭词表。
    #[test]
    fn transport_rt_01_switch_program_wire_mapping() {
        let sid = uuid::Uuid::new_v4();
        let dev = uuid::Uuid::new_v4();
        let req = ApiCommandRequest {
            command_id: "switch-1".into(),
            kind: "switch_program".into(),
            target: crate::api_boundary::ApiCommandTarget::SwitchProgram {
                session_id: sid.to_string(),
                target_device: dev.to_string(),
            },
            requested_by: "t".into(),
        };
        let env = map_command_request(&req).expect("switch_program 映射");
        assert_eq!(env.kind, CommandKind::SwitchProgram);
        match &env.target {
            CommandTarget::SwitchProgram {
                session_id,
                target_device,
            } => {
                assert_eq!(session_id.0, sid);
                assert_eq!(*target_device, dev);
            }
            other => panic!("target 形状失配: {other:?}"),
        }
        // 非法 target_device → 400 detail（形状层, 未触 Runtime）。
        let mut bad = req.clone();
        bad.target = crate::api_boundary::ApiCommandTarget::SwitchProgram {
            session_id: sid.to_string(),
            target_device: "not-a-uuid".into(),
        };
        assert!(map_command_request(&bad)
            .unwrap_err()
            .contains("invalid_target_device"));
        // 未知 kind 报四词词表（v0.2 快照）。
        let mut unknown = req;
        unknown.kind = "reboot".into();
        let err = map_command_request(&unknown).unwrap_err();
        assert!(err.contains("unknown_command_kind"));
        assert!(err.contains("switch_program"), "词表含第 4 命令: {err}");
    }

    /// 投影合并: 平面在位+有观测 → 块填充; observe None → 诚实缺席;
    /// 平面缺席 → 保持 null; query 缺席 → 503（投影不足以救活 runtime 面）。
    #[test]
    fn transport_rt_01_program_switch_projection_merge() {
        let sid = crate::session::SessionId(uuid::Uuid::new_v4());
        let dev = uuid::Uuid::new_v4();
        let mut snap = to_api_query_snapshot(&empty_canonical());
        assert_eq!(snap.program_switch, None, "canonical 恒不携带");
        // 在位 + 有观测 → 填充。
        let live = FakeReadback {
            sid,
            obs: Some(empty_observation(Some(dev))),
        };
        apply_program_switch(&mut snap, Some(&live));
        let block = snap.program_switch.as_ref().expect("块填充");
        assert_eq!(block.session_id, sid.0.to_string());
        assert_eq!(
            block.observed_active.as_deref(),
            Some(dev.to_string().as_str())
        );
        assert_eq!(block.timeline.program_epoch, 0);
        // teardown（observe None）→ 诚实缺席（从新鲜快照起测——投影只增不改）。
        let mut torn = to_api_query_snapshot(&empty_canonical());
        apply_program_switch(&mut torn, Some(&FakeReadback { sid, obs: None }));
        assert_eq!(torn.program_switch, None);
        // 平面缺席 → null; 且 query None 时 runtime 仍 503（平面不越权）。
        let ctx = TransportContext {
            events: Arc::new(crate::events::RuntimeEventLog::new()),
            agent_state: Arc::new(Mutex::new(crate::health::AgentState::Ready)),
            device_count: 1,
            query: None,
            idem: None,
            hls_dir: None,
            switch_readback: Some(Arc::new(live)),
            ffmpeg_frames: None,
        };
        let (code, body) = route("GET", "/api/v1/runtime", &[], &ctx);
        assert_eq!(code, 503);
        assert!(body.contains("service_unavailable"));
    }

    /// 最小 canonical 状态（投影合并测试只关心 program_switch 字段）。
    fn empty_canonical() -> crate::runtime_state::CanonicalRuntimeState {
        crate::runtime_state::CanonicalRuntimeState {
            devices: Vec::new(),
            ports: Vec::new(),
            resources: Vec::new(),
            sessions: Vec::new(),
            media_semantics: Vec::new(),
            generated_at_ms: 0,
            observation_revision: 0,
            observation_lineage: uuid::Uuid::nil(),
        }
    }

    // ── 请求走私防护（2026-12-09 复核 P2）──────────────────────────────────

    #[test]
    fn parse_request_rejects_duplicate_content_length() {
        let dup_same =
            b"POST /api/v1/runtime HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nhi";
        assert!(parse_request(dup_same).is_none(), "重复同值 CL 必须拒绝");
        let dup_diff =
            b"POST /api/v1/runtime HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\nhi!";
        assert!(parse_request(dup_diff).is_none(), "重复异值 CL 必须拒绝");
    }

    #[test]
    fn parse_request_rejects_transfer_encoding() {
        let te = b"POST /api/v1/runtime HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
        assert!(parse_request(te).is_none(), "Transfer-Encoding 必须拒绝");
    }

    #[test]
    fn parse_request_accepts_single_content_length() {
        let ok = b"POST /api/v1/runtime HTTP/1.1\r\nContent-Length: 2\r\n\r\nhi";
        let req = parse_request(ok).expect("合法单 CL 必须解析");
        assert_eq!(req.method, "POST");
        assert_eq!(req.body, b"hi".to_vec());
    }
}
