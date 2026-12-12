#!/usr/bin/env bash
# PR-STAB-01-FF v1 base driver — FFmpeg production lane counterpart of the
# byte-frozen r64-stability-long.sh (GStreamer diagnostic lane; that file and
# its v3 wrapper/collector/analyzer stay byte-unchanged).
#
# Lane mapping (full table: r64-probe/FFMPEG-LANE-V1.md):
# - The production FFmpeg composition has NO switch plane: switch_program is
#   rejected as unavailable and the program_switch readback is honestly
#   absent. The v3 resident-session switch cycle therefore maps to this lane's
#   real business journey: ONE FULL SESSION LIFECYCLE PER CYCLE
#   (start_session → dwell with advancing FFmpeg frames → stop_session →
#   released, zero residue).
# - Commands/runtime/events go through the production internal control face
#   (JSON-RPC POST http://127.0.0.1:$RPC_BIND/internal/v1/agent). The
#   diagnostic HTTP /api/v1/* command/query surface returns 503 in production
#   mode by contract (诚实缺席), so it must not be used here.
# - /health stays on HTTP 127.0.0.1:8080 (same wire shape; pipelines[] carries
#   per-handle FFmpeg frame counters).
# - No build step: the binary under test is the hash-pinned release candidate
#   (wrapper asserts its sha256 before boot; header.txt records it).
# - MODE=probe runs ONE lifecycle and writes probe-topology.json, which pins
#   the analyzer's REQUIRED --expected-topology-json for qualification rungs.
# - MODE=continuous (W2-BMD-01 v1.1) runs ONE session for CONT_SECONDS:
#   sustained-media acceptance. No start/stop cycles, no replays — the same
#   media session must hold the whole rung. Soak-phase anomalies are recorded
#   to continuity-events.jsonl and sampling CONTINUES (never resets the stats
#   window); the analyzer judges the full window under frozen rules.
# - This driver is an evidence producer only: every acceptance predicate lives
#   in analyze-long-ffmpeg-v1.py (threshold values copied verbatim from v3).
# - The FF lane has no execution-group watchdog (GStreamer-only construct), so
#   no watchdog tick lines exist to count; liveness is gated by the analyzer's
#   dual-face continuity gates instead.
set -u

MODE="${MODE:-rung}"
CYCLES="${CYCLES:-60}"
DWELL="${DWELL:-28}"
REPLAY_EVERY="${REPLAY_EVERY:-5}"
REQBY="r64-stability-ffmpeg-v1"
RPC_BIND="${RPC_BIND:-127.0.0.1:50051}"
EV="${EV:?EV evidence directory is required}"
VBMF_FF_BIN="${VBMF_FF_BIN:?VBMF_FF_BIN is required}"
FF_BINDING_MANIFEST="${FF_BINDING_MANIFEST:?FF_BINDING_MANIFEST is required}"
VBMF_MACHINE_ID="${VBMF_MACHINE_ID:?VBMF_MACHINE_ID is required}"
SOURCE_COMMIT="${SOURCE_COMMIT:?SOURCE_COMMIT is required}"
FF_BIN_SHA256="${FF_BIN_SHA256:?FF_BIN_SHA256 is required}"
FF_MANIFEST_SHA256="${FF_MANIFEST_SHA256:?FF_MANIFEST_SHA256 is required}"
PROTECTED_PID="${PROTECTED_PID:?PROTECTED_PID is required (real protected device-2 output process)}"

[ -d "$EV" ] || { echo "evidence dir missing: $EV" >&2; exit 2; }
[ -x "$VBMF_FF_BIN" ] || { echo "binary not executable: $VBMF_FF_BIN" >&2; exit 2; }
[ -r "$FF_BINDING_MANIFEST" ] || { echo "manifest not readable: $FF_BINDING_MANIFEST" >&2; exit 2; }
if [ "$MODE" = "probe" ]; then
  :
elif [ "$MODE" = "continuous" ]; then
  : "${CONT_SECONDS:?CONT_SECONDS is required in continuous mode}"
  case "$CONT_SECONDS" in ''|*[!0-9]*) echo "bad CONT_SECONDS=$CONT_SECONDS" >&2; exit 2;; esac
  case "$DWELL" in ''|*[!0-9]*) echo "bad DWELL=$DWELL" >&2; exit 2;; esac
  [ "$CONT_SECONDS" -ge 120 ] || { echo "CONT_SECONDS>=120 required" >&2; exit 2; }
else
  # Any other MODE value is a churn rung (rung/smoke/2h/8h/24h — the wrapper
  # exports MODE=$RUNG; only probe/continuous are special).
  case "$CYCLES" in ''|*[!0-9]*) echo "bad CYCLES=$CYCLES" >&2; exit 2;; esac
  case "$DWELL" in ''|*[!0-9]*) echo "bad DWELL=$DWELL" >&2; exit 2;; esac
  case "$REPLAY_EVERY" in ''|*[!0-9]*) echo "bad REPLAY_EVERY=$REPLAY_EVERY" >&2; exit 2;; esac
  [ "$CYCLES" -ge 6 ] || { echo "CYCLES>=6 required" >&2; exit 2; }
  [ "$REPLAY_EVERY" -ge 1 ] || { echo "REPLAY_EVERY>=1 required" >&2; exit 2; }
fi

# ── 0. 双层 fail-closed: wrapper 与 driver 各自独立检查端口与 protected 输出 ──
# （防止绕过 wrapper 直接调驱动把候选实例拉进生产端口冲突; 生产运行中 ⇒ 拒绝启动）
if ! command -v ss >/dev/null 2>&1; then
  echo "driver preflight failed: ss unavailable, cannot verify 8080/50051 are free (fail-closed)" >&2
  exit 2
fi
PORTS_LISTEN="$(ss -ltn)" || { echo "driver preflight failed: ss -ltn failed (fail-closed)" >&2; exit 2; }
# shellcheck disable=SC2254  # 需要逐项匹配 8080/50051 监听形态
if [[ "$PORTS_LISTEN" =~ :(8080|50051)([[:space:]]|$) ]]; then
  echo "driver preflight failed: 8080/50051 already listening (production must be stopped)" >&2
  exit 2
fi
test -r "/proc/$PROTECTED_PID/cmdline" || { echo "protected device pid missing: $PROTECTED_PID" >&2; exit 2; }
PROTECTED_CMD="$(tr '\0' ' ' < "/proc/$PROTECTED_PID/cmdline")"
case "$PROTECTED_CMD" in
  *decklinkvideosink*device-number=2*) ;;
  *) echo "protected pid identity mismatch: $PROTECTED_CMD" >&2; exit 2 ;;
esac

# ── 0b. 身份钉扎（无构建步骤: binary 由 wrapper 断言 sha256; 此处如实入档）──
{
  echo "date=$(date -Is)"
  echo "mode=$MODE"
  echo "source_commit=$SOURCE_COMMIT"
  echo "bin_path=$VBMF_FF_BIN"
  echo "bin_sha256=$FF_BIN_SHA256"
  echo "manifest_path=$FF_BINDING_MANIFEST"
  echo "manifest_sha256=$FF_MANIFEST_SHA256"
  echo "machine_id=$VBMF_MACHINE_ID"
  echo "rpc_bind=$RPC_BIND"
  echo "cycles=$CYCLES dwell=${DWELL}s replay_every=$REPLAY_EVERY"
  echo "cont_seconds=${CONT_SECONDS:-n/a} (continuous mode holds ONE session for this many seconds)"
  echo "protected_pid=$PROTECTED_PID"
  echo "predicate=acceptance lives in analyze-long-ffmpeg-v1.py (thresholds copied verbatim from v3); driver is evidence-producer only"
} > "$EV/header.txt"

# ── RPC helper: production internal control face (JSON-RPC 2.0) ──
rpc_query() { # rpc_query <outfile> — runtime.query snapshot（紧凑 json，供 grep 相位）
  python3 - "$RPC_BIND" "$1" <<'PYEOF'
import json, sys, urllib.request
rpc_bind, out = sys.argv[1], sys.argv[2]
body = json.dumps({"jsonrpc": "2.0", "method": "runtime.query", "id": 1}).encode()
req = urllib.request.Request(f"http://{rpc_bind}/internal/v1/agent", data=body,
                             headers={"Content-Type": "application/json"}, method="POST")
try:
    with urllib.request.urlopen(req, timeout=30) as r:
        resp = json.load(r)
    snap = resp.get("result")
    if snap is None:
        raise SystemExit(f"rpc error: {resp.get('error')}")
    open(out, "w").write(json.dumps(snap, separators=(",", ":")))
except Exception as e:
    raise SystemExit(f"runtime.query failed: {e}")
PYEOF
}

RESP_LAST=""
dispatch() { # dispatch <command_id> <kind> <target-json> → response json in $RESP_LAST
  python3 - "$1" "$2" "$3" "$RPC_BIND" "$REQBY" <<'PYEOF' > "$EV/.dispatch-out.json"
import json, sys, urllib.request
cid, kind, target, rpc_bind, reqby = sys.argv[1:6]
body = json.dumps({"jsonrpc": "2.0", "method": "command.dispatch", "id": 1,
                   "params": {"command_id": cid, "kind": kind,
                              "target": json.loads(target),
                              "requested_by": reqby}}).encode()
req = urllib.request.Request(f"http://{rpc_bind}/internal/v1/agent", data=body,
                             headers={"Content-Type": "application/json"}, method="POST")
try:
    with urllib.request.urlopen(req, timeout=60) as r:
        resp = json.load(r)
    out = resp.get("result") if "result" in resp else {"rpc_error": resp.get("error")}
except Exception as e:
    out = {"rpc_error": str(e)}
print(json.dumps(out))
PYEOF
  RESP_LAST=$(cat "$EV/.dispatch-out.json")
}

status_of() { # status_of <response-json> → status.status string
  printf '%s' "$1" | python3 -c 'import json,sys;print((json.load(sys.stdin).get("status") or {}).get("status",""))'
}

health_frames() { # sum of pipelines[].frames from /health
  curl -s --max-time 5 "http://127.0.0.1:8080/health" | python3 -c '
import json, sys
try:
    j = json.load(sys.stdin)
except Exception:
    print(0)
    raise SystemExit
total = 0
for p in j.get("pipelines") or []:
    if isinstance(p, dict):
        try:
            total += int(p.get("frames") or 0)
        except (TypeError, ValueError):
            pass
print(total)'
}

health_field() { # health_field <key>
  curl -s --max-time 5 "http://127.0.0.1:8080/health" | python3 -c "
import json, sys
try:
    print(json.load(sys.stdin).get('$1'))
except Exception:
    print('')"
}

ff_children() { # direct ffmpeg children of the runtime pid
  pgrep -P "${SVC_PID}" -x ffmpeg 2>/dev/null | wc -l | tr -d ' '
}

protected_cmdline() {
  # trailing whitespace normalized (strip) so before/after captures compare
  # equal — residue_record's python side strips; the bash tr side previously
  # kept cmdline's final NUL as a trailing space and the string compare
  # always mismatched (W2-BMD-01 probe r2 first-run defect).
  [ -r "/proc/$1/cmdline" ] && tr '\0' ' ' < "/proc/$1/cmdline" | sed -e 's/[[:space:]]*$//' || true
}

wait_phase() { # wait_phase <phase> <timeout_s> → 0 on reached
  local want="$1" timeout_s="$2"
  local deadline=$((SECONDS + timeout_s))
  while [ "$SECONDS" -lt "$deadline" ]; do
    if rpc_query "$EV/.phase-probe.json" \
       && grep -Eq "\"phase\":\"$want\"" "$EV/.phase-probe.json" 2>/dev/null; then
      return 0
    fi
    sleep 1
  done
  return 1
}

active_session_uuid() { # canonical UUID of the (single) active session
  python3 - "$EV/.phase-probe.json" <<'PYEOF'
import json, sys, uuid
snap = json.load(open(sys.argv[1]))
active = {"requested", "provisioning", "binding", "leased", "starting", "running", "stopping"}
for s in snap.get("sessions") or []:
    if s.get("phase") in active:
        raw = s["id"].replace("session-", "").replace("-", "")
        print(str(uuid.UUID(raw)))
        raise SystemExit(0)
raise SystemExit(1)
PYEOF
}

sessions_active_count() {
  python3 - "$EV/.phase-probe.json" <<'PYEOF'
import json, sys
snap = json.load(open(sys.argv[1]))
active = {"requested", "provisioning", "binding", "leased", "starting", "running", "stopping"}
print(sum(1 for s in snap.get("sessions") or [] if s.get("phase") in active))
PYEOF
}

resources_all_available() {
  python3 - "$EV/.phase-probe.json" <<'PYEOF'
import json, sys
snap = json.load(open(sys.argv[1]))
rs = snap.get("resources") or []
print(1 if rs and all(r.get("state") == "available" for r in rs) else 0)
PYEOF
}

INTENT_TARGET=''

EVAPPS=''  # set per mode before sampling begins

sample_events() { # sparse /events projection sample → $EVAPPS (destructive drain is honest)
  python3 - "$RPC_BIND" >> "$EVAPPS" <<'PYEOF'
import json, time, urllib.request
body = json.dumps({"jsonrpc": "2.0", "method": "events.projection", "id": 9}).encode()
req = urllib.request.Request(f"http://{sys.argv[1]}/internal/v1/agent", data=body,
                             headers={"Content-Type": "application/json"}, method="POST")
try:
    with urllib.request.urlopen(req, timeout=30) as r:
        j = json.load(r).get("result") or {}
except Exception as e:
    j = {"error": str(e)}
print("t=%s total=%s critical=%s kinds=%s" % (time.strftime("%H:%M:%S"),
      j.get("total"), j.get("has_critical"), json.dumps(j.get("kind_counts"), ensure_ascii=False)))
PYEOF
}

cont_event() { # cont_event <kind> <detail> → continuity-events.jsonl (soak anomaly record; never resets sampling)
  printf '{"ts":%s,"event":"%s","detail":"%s"}\n' "$(date +%s)" "$1" "$2" >> "${CONT_EVENTS:?CONT_EVENTS required}"
}

build_intent_target() { # deterministic dual-input intent (identical bytes on replay)
  INTENT_TARGET=$(python3 - "$INPUT_A" "$INPUT_B" <<'PYEOF'
import json, sys
a, b = sys.argv[1], sys.argv[2]
print(json.dumps({"target_type": "session", "intent": {"version": "1.0", "devices": [
    {"device_id": a, "role": "CAPTURE",
     "pipeline": {"source": {"kind": "decklink", "device_id": a}, "sink": {"kind": "hls"}}},
    {"device_id": b, "role": "CAPTURE",
     "pipeline": {"source": {"kind": "decklink", "device_id": b}, "sink": {"kind": "hls"}}}
]}}))
PYEOF
)
}

start_session() { # runs in CURRENT shell; cid persisted to $EV/.last-start-cid;
  # response left in $RESP_LAST. Never call via $( ): command substitution
  # would run this in a subshell and lose RESP_LAST (W2-BMD-01 window-A
  # first-run defect: probe/churn/cont all aborted with empty status before
  # the dispatch was even judged).
  local cid
  cid=$(python3 -c 'import uuid;print(uuid.uuid4())')
  dispatch "$cid" "start_session" "$INTENT_TARGET"
  printf '%s\n' "$cid" > "$EV/.last-start-cid"
}

stop_active_session() { # → echoes cid; response in $RESP_LAST
  local sid cid
  rpc_query "$EV/.phase-probe.json" || return 1
  sid=$(active_session_uuid) || return 1
  cid=$(python3 -c 'import uuid;print(uuid.uuid4())')
  dispatch "$cid" "stop_session" "{\"target_type\":\"session_by_id\",\"session_id\":\"$sid\"}"
  echo "$cid"
}

residue_record() { # residue_record <outfile> — final residue facts
  python3 - "$SVC_PID" "$PROT_BEFORE" "$PROTECTED_PID" "$EV/hls" > "$1" <<'PYEOF'
import json, os, sys
from pathlib import Path
pid, prot_before, prot_pid, hls_dir = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]

def listeners():
    wanted = {8080: False, 50051: False}
    for proc in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            lines = Path(proc).read_text().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            cols = line.split()
            if len(cols) < 4 or cols[3] != "0A":
                continue
            port = int(cols[1].split(":")[1], 16)
            if port in wanted:
                wanted[port] = True
    return {str(k): v for k, v in wanted.items()}

ffs = []
for entry in Path("/proc").iterdir():
    if not entry.name.isdigit():
        continue
    try:
        comm = (entry / "comm").read_text().strip()
    except OSError:
        continue
    if comm == "ffmpeg":
        ffs.append({"pid": entry.name})
prot_after = None
try:
    prot_after = Path(f"/proc/{prot_pid}/cmdline").read_bytes().replace(b"\0", b" ").decode().strip()
except OSError:
    pass
hls_listing = []
try:
    for root, _dirs, files in os.walk(hls_dir):
        for f in files:
            hls_listing.append(os.path.relpath(os.path.join(root, f), hls_dir))
except OSError:
    pass
print(json.dumps({
    "runtime_process_absent": not Path(f"/proc/{pid}").exists(),
    "listeners": listeners(),
    "ffmpeg_processes_final": ffs,
    "protected_pid": prot_pid,
    "protected_cmdline_before": prot_before,
    "protected_cmdline_after": prot_after,
    "protected_unchanged": bool(prot_before) and prot_before == prot_after,
    "hls_files": sorted(hls_listing),
}, indent=2))
PYEOF
}

# ── 1. 起服务（production 模式: 设备 manifest + 零媒体自动启动）──
export MEDIA_AGENT_DEVICE_BINDING="$FF_BINDING_MANIFEST"
export MEDIA_AGENT_HEALTH_BIND="127.0.0.1:8080"
export MEDIA_AGENT_RPC_BIND="$RPC_BIND"
export VBMF_OUTPUT_HLS_DIR="$EV/hls"
export VBMF_MACHINE_ID
export RUST_LOG=info
unset MEDIA_AGENT_MODE VBMF_DIAG_INPUTS 2>/dev/null

mkdir -p "$EV/hls"
nohup "$VBMF_FF_BIN" > "$EV/svc.log" 2>&1 &
SVC_PID=$!
echo "$SVC_PID" > "$EV/pid"
ok=0
for _ in $(seq 1 80); do
  code=$(curl -s -o "$EV/health0.json" -w "%{http_code}" http://127.0.0.1:8080/health || true)
  [ "$code" = "200" ] && { ok=1; break; }
  sleep 0.25
done
[ "$ok" = "1" ] || { echo "service not ready" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
cp "$EV/health0.json" "$EV/health.json"

# ── 1b. bootstrap 占位租约 TTL 等待（W2-BMD-01 窗口 A 首验实测修正）──
# 生产组合引导时对全部发现设备 acquire 占位租约（owner="bootstrap"，TTL 60s），
# 而 preflight LeaseConflict 只查 is_key_active（无属主豁免）：TTL 内
# start_session 一律 retryable-Fail。真机实测（BMD 2026-12-12）：t+2s Fail、
# t+77s preflight 全过且双路 ffmpeg ~25fps 推进。故 agent 就绪后固定等待 65s
# （TTL 60s + 5s 余量）才允许首次 dispatch；每次 agent 引导只等一次，后续
# cycle 的会话自持租约不受影响。
echo "bootstrap_placeholder_lease_wait=65s (TTL 60s + 5s margin; measured 2026-12-12)" >> "$EV/header.txt"
sleep 65

# ── 2. 授权输入发现: 快照 ports[] 中 direction==input 的去重 canonical UUID ──
# （真机线形实证 2026-12-11: capabilities 在无观测源时恒为 unknown/"unknown"，
# 不是授权信号；授权输入面 = 生产组合 PortRegistry 的 input ports。）
rpc_query "$EV/runtime-boot.json" || { echo "runtime.query failed" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
INPUT_UUIDS=$(python3 -c '
import json, sys
snap = json.load(open(sys.argv[1]))
uuids = []
for p in snap.get("ports") or []:
    if isinstance(p, dict) and p.get("direction") == "input":
        did = p.get("device_id")
        if did and did not in uuids:
            uuids.append(did)
print(",".join(sorted(uuids)))' "$EV/runtime-boot.json")
N_INPUTS=$(printf '%s' "$INPUT_UUIDS" | awk -F, '{print NF}')
if [ -z "$INPUT_UUIDS" ] || [ "$N_INPUTS" != "2" ]; then
  echo "expected exactly 2 authorized SDI inputs, got $N_INPUTS ('$INPUT_UUIDS')" > "$EV/abort.txt"
  kill "$SVC_PID" 2>/dev/null
  exit 2
fi
INPUT_A=$(printf '%s' "$INPUT_UUIDS" | cut -d, -f1)
INPUT_B=$(printf '%s' "$INPUT_UUIDS" | cut -d, -f2)
build_intent_target
PROT_BEFORE=$(protected_cmdline "$PROTECTED_PID")

if [ "$MODE" = "probe" ]; then
  # ── P. 探针模式: 单生命周期 + 拓扑钉扎（非资格档; 无信号即如实失败）──
  start_session
  CID_S=$(cat "$EV/.last-start-cid")
  echo "$RESP_LAST" > "$EV/probe-start-response.json"
  S_STATUS=$(status_of "$RESP_LAST")
  [ "$S_STATUS" = "executed" ] || { echo "probe start_session not executed: $S_STATUS" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
  wait_phase running 30 || { echo "session did not reach running" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
  cap_ok=0
  for _ in $(seq 1 60); do
    [ "$(health_field state)" = "Capturing" ] && { cap_ok=1; break; }
    sleep 2
  done
  F0=$(health_frames); sleep 5; F1=$(health_frames)
  if [ "$cap_ok" != "1" ] || [ "$F1" -le "$F0" ]; then
    {
      echo "probe media precondition failed: state=$(health_field state) frames=$F0->$F1"
      echo "(无信号/无帧 ⇒ 按冻结契约不得进长稳; §5 该项登记 NOT_RUN)"
    } > "$EV/abort.txt"
    echo "state=$(health_field state) frames=$F0->$F1" > "$EV/probe-fail.txt"
    kill "$SVC_PID" 2>/dev/null
    exit 2
  fi
  rpc_query "$EV/probe-topology-snap.json"
  CHILDREN_DWELL=$(ff_children)
  python3 - "$EV/probe-topology-snap.json" "$F1" "$CHILDREN_DWELL" > "$EV/probe-topology.json" <<'PYEOF'
import json, sys
snap = json.load(open(sys.argv[1]))
frames, children = int(sys.argv[2]), int(sys.argv[3])
active = {"requested", "provisioning", "binding", "leased", "starting", "running", "stopping"}
print(json.dumps({
    "devices": len(snap.get("devices") or []),
    "ff_children_dwell": children,
    "sessions_dwell": sum(1 for s in snap.get("sessions") or [] if s.get("phase") in active),
    "inputs": 2,
    "frames_at_probe": frames,
}, indent=2))
PYEOF
  python3 - "$EV/probe-topology.json" <<'PYEOF'
import json, sys, urllib.request
path = sys.argv[1]
h = json.load(urllib.request.urlopen("http://127.0.0.1:8080/health", timeout=5))
top = json.load(open(path))
top["active_pipelines"] = h.get("active_pipelines")
top["health_devices"] = h.get("devices")
open(path, "w").write(json.dumps(top, indent=2) + "\n")
PYEOF
  stop_active_session >/dev/null || { echo "stop dispatch failed" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
  echo "$RESP_LAST" > "$EV/probe-stop-response.json"
  [ "$(status_of "$RESP_LAST")" = "executed" ] || { echo "probe stop_session not executed" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
  wait_phase released 30 || { echo "session did not release" > "$EV/abort.txt"; kill "$SVC_PID" 2>/dev/null; exit 2; }
  sleep 2
  kill "$SVC_PID" 2>/dev/null
  sleep 2
  residue_record "$EV/probe-residue.json"
  if python3 -c '
import json, sys
r = json.load(open(sys.argv[1]))
ok = (r.get("runtime_process_absent") is True
      and not (r.get("listeners") or {}).get("8080")
      and not (r.get("listeners") or {}).get("50051")
      and not (r.get("ffmpeg_processes_final") or [])
      and r.get("protected_unchanged") is True)
sys.exit(0 if ok else 1)' "$EV/probe-residue.json"; then
    echo "PROBE PASS (probe-topology.json pins the qualification topology)"
    exit 0
  fi
  echo "PROBE FAIL: residue/protected check failed (see probe-residue.json)" | tee "$EV/probe-fail.txt"
  exit 2
fi

# ── 3. 后台并发查询环（2s 交替 /health HTTP · runtime.query RPC 计时）──
rm -f "$EV/queries.stop" "$EV/ff-stop.marker"
(
  flip=0
  while [ ! -f "$EV/queries.stop" ]; do
    if [ $((flip % 2)) -eq 0 ]; then
      curl -s -o /dev/null -w "$(date +%H:%M:%S) health %{http_code} %{time_total}s\n" \
        "http://127.0.0.1:8080/health" >> "$EV/latencies.txt"
    else
      code=$(curl -s -o /dev/null -w "%{http_code} %{time_total}" -X POST \
        -H 'Content-Type: application/json' \
        --data '{"jsonrpc":"2.0","method":"runtime.query","id":7}' \
        "http://${RPC_BIND}/internal/v1/agent" || echo "000 0")
      echo "$(date +%H:%M:%S) runtime.rpc $(printf '%s' "$code" | awk '{print $1}') $(printf '%s' "$code" | awk '{print $2}')s" >> "$EV/latencies.txt"
    fi
    flip=$((flip + 1))
    sleep 2
  done
) &
QPID=$!

# ── 4. 主循环: CYCLES 周期 × 每周期一次完整会话生命周期 ──
SAMP="$EV/samples.csv"
echo "cycle,ts,rss_kb,fd,threads,dropped,clock_lost,ff_children_dwell,frames_v_start,frames_v_end,sessions_active_end,phase_end,resource_ok" > "$SAMP"
EVAPPS="$EV/events.txt"; : > "$EVAPPS"
LOGS="$EV/start-responses.jsonl"; : > "$LOGS"
STOPS="$EV/stop-responses.jsonl"; : > "$STOPS"
REPLAYS="$EV/replays.jsonl"; : > "$REPLAYS"

fail_fast() { # fail_fast <reason>
  echo "$1" > "$EV/abort.txt"
  touch "$EV/queries.stop" "$EV/ff-stop.marker"
  kill "$SVC_PID" 2>/dev/null
  exit 2
}

# churn 循环仅用于非 continuous 档（continuous 在下方 §4c 自己的块里）
if [ "$MODE" != "continuous" ]; then
for c in $(seq 1 "$CYCLES"); do
  start_session
  CID_S=$(cat "$EV/.last-start-cid")
  printf '%s\n' "$RESP_LAST" >> "$LOGS"
  S_STATUS=$(status_of "$RESP_LAST")
  [ "$S_STATUS" = "executed" ] || fail_fast "cycle=$c start_session not executed: $S_STATUS"
  # replay 语义移植: 同 command_id + 逐字节相同 target 重复派发 → 必须回 replayed
  if [ $((c % REPLAY_EVERY)) -eq 0 ]; then
    dispatch "$CID_S" "start_session" "$INTENT_TARGET"
    echo "cycle=$c $RESP_LAST" >> "$REPLAYS"
  fi
  wait_phase running 20 || fail_fast "cycle=$c session not running in 20s"
  F_START=$(health_frames)
  CHILDREN_DWELL=$(ff_children)
  sleep "$DWELL"
  F_END=$(health_frames)
  RSS=$(awk '/VmRSS/{print $2}' "/proc/$SVC_PID/status" 2>/dev/null)
  # shellcheck disable=SC2012  # procfs fd 条目瞬态, 仅计数不解析文件名 (v3 同款)
  FD=$(ls "/proc/$SVC_PID/fd" 2>/dev/null | wc -l | tr -d ' ')
  THR=$(awk '/Threads/{print $2}' "/proc/$SVC_PID/status" 2>/dev/null)
  # 运行中进程/健康面采样绝不落空值（空 = 运行时消亡或 health 面 5xx, 如实中止）
  [ -n "$RSS" ] && [ -n "$FD" ] && [ -n "$THR" ] || fail_fast "cycle=$c runtime /proc sample missing (process died?)"
  H=$(curl -s --max-time 5 http://127.0.0.1:8080/health)
  DROP=$(printf '%s' "$H" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("dropped_bus_events"))' 2>/dev/null)
  CLK=$(printf '%s' "$H" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("clock_lost_events"))' 2>/dev/null)
  [ -n "$DROP" ] && [ -n "$CLK" ] || fail_fast "cycle=$c health sample unparsable"
  stop_active_session >/dev/null || fail_fast "cycle=$c stop dispatch failed"
  printf '%s\n' "$RESP_LAST" >> "$STOPS"
  P_STATUS=$(status_of "$RESP_LAST")
  [ "$P_STATUS" = "executed" ] || fail_fast "cycle=$c stop_session not executed: $P_STATUS"
  wait_phase released 30 || fail_fast "cycle=$c session not released in 30s"
  rpc_query "$EV/.phase-probe.json" || fail_fast "cycle=$c final runtime.query failed"
  ACTIVE_END=$(sessions_active_count)
  RES_OK=$(resources_all_available)
  echo "$c,$(date +%s),$RSS,$FD,$THR,$DROP,$CLK,$CHILDREN_DWELL,$F_START,$F_END,$ACTIVE_END,released,$RES_OK" >> "$SAMP"
  # /events 稀疏采样（每 2 周期≈70s 一次·破坏性 drain 如实注明）
  if [ $((c % 2)) -eq 0 ]; then
    sample_events
  fi
  sleep 1
done
fi  # end churn loop (non-continuous modes only)

if [ "$MODE" = "continuous" ]; then
  # ── 4c. 连续媒体档: 单会话持续 CONT_SECONDS（v1.1 新增负载形态）──
  # 同一 session/pipeline 全程持有；无启停、无 replay。异常（会话换身、相位
  # 离开 running、帧停滞、运行时消亡、protected 失联）只记录事件，采样继续、
  # 统计窗绝不重置——判定权在 analyzer（资格档任何事件 ⇒ FAIL）。
  # 计划内收尾 stop（本块末尾）是唯一的 stop，不计入异常。
  CONT_EVENTS="$EV/continuity-events.jsonl"; : > "$CONT_EVENTS"
  SAMP="$EV/samples.csv"
  echo "interval,ts,rss_kb,fd,threads,dropped,clock_lost,ff_children_dwell,frames_v_start,frames_v_end,session_uuid,phase" > "$SAMP"
  start_session
  CID_S=$(cat "$EV/.last-start-cid")
  S_STATUS=$(status_of "$RESP_LAST")
  [ "$S_STATUS" = "executed" ] || fail_fast "continuous start_session not executed: $S_STATUS"
  echo "$RESP_LAST" > "$EV/cont-start-response.json"
  wait_phase running 60 || fail_fast "continuous session not running in 60s"
  BASE_UUID=$(active_session_uuid) || fail_fast "continuous active session uuid unavailable"

  T0=$(date +%s)
  k=0
  PREV_F=$(health_frames)
  BASE_CHILDREN=''
  RUNTIME_GONE=0
  while :; do
    sleep "$DWELL"
    now=$(date +%s)
    [ $((now - T0)) -ge "$CONT_SECONDS" ] && break
    k=$((k + 1))
    F_END=$(health_frames)
    RSS=''; FD=''; THR=''
    if [ "$RUNTIME_GONE" -eq 0 ]; then
      RSS=$(awk '/VmRSS/{print $2}' "/proc/$SVC_PID/status" 2>/dev/null)
      # shellcheck disable=SC2012  # procfs fd 条目瞬态, 仅计数不解析文件名
      FD=$(ls "/proc/$SVC_PID/fd" 2>/dev/null | wc -l | tr -d ' ')
      THR=$(awk '/Threads/{print $2}' "/proc/$SVC_PID/status" 2>/dev/null)
      if [ -z "$RSS" ] || [ -z "$FD" ] || [ -z "$THR" ]; then
        RUNTIME_GONE=1
        cont_event runtime_absent "pid=$SVC_PID /proc sample missing; sampling continues without media rows"
      fi
    fi
    H=$(curl -s --max-time 5 http://127.0.0.1:8080/health)
    DROP=$(printf '%s' "$H" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("dropped_bus_events"))' 2>/dev/null)
    CLK=$(printf '%s' "$H" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("clock_lost_events"))' 2>/dev/null)
    [ -n "$DROP" ] && [ -n "$CLK" ] || cont_event health_unparsable "interval=$k health face unreadable"
    SESSION_NOW=''; PHASE='unknown'
    if rpc_query "$EV/.phase-probe.json"; then
      SESSION_NOW=$(active_session_uuid) || SESSION_NOW=''
      if grep -Eq '"phase":"running"' "$EV/.phase-probe.json" 2>/dev/null; then PHASE=running; else PHASE=other; fi
    else
      cont_event runtime_query_failed "interval=$k"
    fi
    [ "$SESSION_NOW" = "$BASE_UUID" ] || cont_event session_identity_changed "expected=$BASE_UUID got=$SESSION_NOW"
    [ "$PHASE" = "running" ] || cont_event phase_not_running "interval=$k phase=$PHASE"
    CHILDREN=$(ff_children)
    [ -n "$BASE_CHILDREN" ] || BASE_CHILDREN="$CHILDREN"
    [ "$CHILDREN" = "$BASE_CHILDREN" ] || cont_event children_count_changed "base=$BASE_CHILDREN now=$CHILDREN"
    kill -0 "$PROTECTED_PID" 2>/dev/null || cont_event protected_output_lost "pid=$PROTECTED_PID"
    # 运行时已消亡: 不再产媒体行（采样缺失由 analyzer 覆盖率/连续性门如实暴露）
    [ "$RUNTIME_GONE" -eq 0 ] || continue
    [ "$F_END" -gt "$PREV_F" ] || cont_event frames_stalled "interval=$k frames=$PREV_F->$F_END"
    printf '%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s\n' \
      "$k" "$(date +%s)" "$RSS" "$FD" "$THR" "$DROP" "$CLK" \
      "$CHILDREN" "$PREV_F" "$F_END" "$SESSION_NOW" "$PHASE" >> "$SAMP"
    PREV_F=$F_END
    # /events 稀疏采样（每 20 间隔≈10min 一次·破坏性 drain 如实注明）
    if [ $((k % 20)) -eq 0 ]; then
      sample_events
    fi
  done

  # 计划内收尾: 唯一一次 stop_session（响应入档; 失败如实记事件）
  if stop_active_session >/dev/null; then
    echo "$RESP_LAST" > "$EV/cont-stop-response.json"
    [ "$(status_of "$RESP_LAST")" = "executed" ] || cont_event planned_stop_not_executed "$(status_of "$RESP_LAST")"
    wait_phase released 30 || cont_event planned_stop_not_released "session not released in 30s"
  else
    cont_event planned_stop_dispatch_failed "no dispatchable active session at teardown"
  fi
fi

# ── 5. 收尾（marker 严格先于进程终止 —— collector 契约同 v3）──
touch "$EV/queries.stop"
wait "$QPID" 2>/dev/null
touch "$EV/ff-stop.marker"
sleep 2
kill "$SVC_PID" 2>/dev/null
sleep 2
pkill -f "^${VBMF_FF_BIN}$" 2>/dev/null
cp "$EV/svc.log" "$EV/svc-final.log" 2>/dev/null
residue_record "$EV/ff-postrun-driver.json"
if [ "$MODE" = "continuous" ]; then
  sha256sum "$EV/samples.csv" "$EV/latencies.txt" "$EV/events.txt" \
            "$EV/continuity-events.jsonl" "$EV/cont-start-response.json" > "$EV/sha256s.txt" 2>/dev/null
else
  sha256sum "$EV/samples.csv" "$EV/latencies.txt" "$EV/start-responses.jsonl" \
            "$EV/stop-responses.jsonl" "$EV/replays.jsonl" "$EV/events.txt" > "$EV/sha256s.txt" 2>/dev/null
fi
exit 0
