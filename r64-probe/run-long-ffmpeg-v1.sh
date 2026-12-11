#!/usr/bin/env bash
# PR-STAB-01-FF v1 runner — FFmpeg production lane long-stability acceptance.
# Companion to the byte-frozen run-long-v3.sh (GStreamer diagnostic lane).
# Applies the SAME ladder profiles (7200/28800/86400s, 256/1019/3055 cycles,
# DWELL=28, REPLAY_EVERY=5) and threshold values to the production FFmpeg
# release binary over the production internal control face.
#
# Fail-closed preflight (structural, no bypass flags):
#   - 8080/50051 must be FREE (the production agent must be stopped; this
#     runner refuses to start while production is up ⇒ window-only);
#   - PROTECTED_PID is REQUIRED with NO default: it must name a REAL live
#     process whose cmdline matches decklinkvideosink device-number=2
#     (historical PID reuse and fake protected processes are excluded by
#     construction, per W2-BMD-01 §4);
#   - the binary under test must match VBMF_FF_EXPECTED_BIN_SHA256 exactly;
#   - the binding manifest machine_id must equal VBMF_MACHINE_ID;
#   - qualification rungs additionally require EXPECTED_TOPOLOGY (the
#     probe-produced topology pin; probe mode produces it).
#
# Deviation from v3 (documented): the driver is an evidence producer only, so
# smoke acceptance is collector_rc==0 AND analyzer verdict
# SMOKE_PASS_NOT_QUALIFICATION (v3 additionally parsed driver FAIL lines,
# which do not exist in this lane's driver).
set -euo pipefail

RUNG="${1:-}"
SMOKE_FLAG=""
LANE_MODE="churn"
DEFAULT_TAG="pr-stab-01-ff-v1-${RUNG}"
case "$RUNG" in
  2h) TARGET_SECONDS=7200; CYCLES=256 ;;
  8h) TARGET_SECONDS=28800; CYCLES=1019 ;;
  24h) TARGET_SECONDS=86400; CYCLES=3055 ;;
  cont-2h) TARGET_SECONDS=7200; CYCLES=0; LANE_MODE="continuous" ;;
  cont-8h) TARGET_SECONDS=28800; CYCLES=0; LANE_MODE="continuous" ;;
  cont-24h) TARGET_SECONDS=86400; CYCLES=0; LANE_MODE="continuous" ;;
  cont-smoke)
    # continuous harness-smoke: one session held for 120s through the full
    # driver -> collector -> analyzer -> teardown chain. Never a rung.
    TARGET_SECONDS=120; CYCLES=0; SMOKE_FLAG="--smoke"; LANE_MODE="continuous"
    DEFAULT_TAG="pr-stab-01-ff-v1-cont-smoke-$(date +%H%M%S)" ;;
  smoke)
    # harness-smoke-only: fixed 120s/6-cycle run of the full driver ->
    # collector -> analyzer -> teardown chain. Never a qualification rung.
    TARGET_SECONDS=120; CYCLES=6; SMOKE_FLAG="--smoke"
    DEFAULT_TAG="pr-stab-01-ff-v1-smoke-$(date +%H%M%S)" ;;
  probe)
    # Pre-ladder precondition probe (NOT a qualification rung): one dual-input
    # session lifecycle over the real SDI inputs; produces probe-topology.json
    # which qualification rungs then REQUIRE.
    TARGET_SECONDS=0; CYCLES=0 ;;
  *)
    echo "usage: $0 {2h|8h|24h|cont-2h|cont-8h|cont-24h|smoke|cont-smoke|probe}" >&2
    echo "  probe      = single-lifecycle precondition check + topology pin (NOT a rung)" >&2
    echo "  smoke      = 120s/6-cycle churn harness toolchain check, NOT a qualification rung" >&2
    echo "  2h/8h/24h  = churn qualification ladder (per-cycle session lifecycle)" >&2
    echo "  cont-*     = sustained-media ladder (ONE session for the whole rung; no restarts)" >&2
    echo "               cont-smoke is the 120s continuous toolchain check, NOT a rung" >&2
    exit 2 ;;
esac

: "${SOURCE_COMMIT:?SOURCE_COMMIT is required (candidate git commit sha)}"
: "${VBMF_FF_BIN:?VBMF_FF_BIN is required (production release binary path)}"
: "${VBMF_FF_EXPECTED_BIN_SHA256:?VBMF_FF_EXPECTED_BIN_SHA256 is required (exact release binary sha256)}"
: "${FF_BINDING_MANIFEST:?FF_BINDING_MANIFEST is required (device-binding manifest path)}"
: "${VBMF_MACHINE_ID:?VBMF_MACHINE_ID is required (explicit host identity pin; must equal the manifest machine_id)}"
: "${PROTECTED_PID:?PROTECTED_PID is required (REAL protected device-2 output process pid; no default, no historical reuse)}"
DWELL="${DWELL:-28}"
REPLAY_EVERY="${REPLAY_EVERY:-5}"
if [ -n "$SMOKE_FLAG" ]; then
  [ "$DWELL" = 28 ] || { echo "smoke profile is fixed: DWELL must stay 28" >&2; exit 2; }
  [ "$REPLAY_EVERY" = 5 ] || { echo "smoke profile is fixed: REPLAY_EVERY must stay 5" >&2; exit 2; }
fi
if [ "$RUNG" != "probe" ]; then
  : "${EXPECTED_TOPOLOGY:?EXPECTED_TOPOLOGY is required for qualification/smoke rungs (probe-topology.json from the probe rung)}"
fi
TAG="${TAG:-$DEFAULT_TAG}"
# 伴随文件与 wrapper 同目录（仓库内 r64-probe/ 与 BMD 平铺部署目录均成立）。
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BASE_DRIVER="$ROOT/r64-stability-ffmpeg-v1.sh"
COLLECTOR="$ROOT/collect-long-ffmpeg-v1.py"
ANALYZER="$ROOT/analyze-long-ffmpeg-v1.py"
RUN_DATE="$(date +%Y-%m-%d)"
EV="$HOME/a2-8-02i-evidence/${RUN_DATE}-${TAG}"

# ── preflight: identity, ports, protected output (fail-closed) ──
for f in "$BASE_DRIVER" "$COLLECTOR" "$ANALYZER"; do
  test -f "$f" || { echo "required file missing: $f" >&2; exit 2; }
done
test -x "$VBMF_FF_BIN" || { echo "binary missing or not executable: $VBMF_FF_BIN" >&2; exit 2; }
ACTUAL_BIN_SHA=$(sha256sum "$VBMF_FF_BIN" | cut -d' ' -f1)
[ "$ACTUAL_BIN_SHA" = "$VBMF_FF_EXPECTED_BIN_SHA256" ] || {
  echo "binary sha mismatch: actual=$ACTUAL_BIN_SHA expected=$VBMF_FF_EXPECTED_BIN_SHA256" >&2
  exit 2
}
test -r "$FF_BINDING_MANIFEST" || { echo "manifest not readable: $FF_BINDING_MANIFEST" >&2; exit 2; }
MANIFEST_MACHINE_ID=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("machine_id",""))' "$FF_BINDING_MANIFEST")
[ "$MANIFEST_MACHINE_ID" = "$VBMF_MACHINE_ID" ] || {
  echo "identity mismatch: manifest machine_id='$MANIFEST_MACHINE_ID' vs VBMF_MACHINE_ID='$VBMF_MACHINE_ID'" >&2
  exit 2
}
if ! command -v ss >/dev/null 2>&1; then
  echo "preflight failed: ss unavailable, cannot verify 8080/50051 are free (fail-closed)" >&2
  exit 2
fi
PORTS_LISTEN="$(ss -ltn)" || { echo "preflight failed: ss -ltn failed (fail-closed)" >&2; exit 2; }
# shellcheck disable=SC2254  # 需要逐项匹配 8080/50051 监听形态
if [[ "$PORTS_LISTEN" =~ :(8080|50051)([[:space:]]|$) ]]; then
  echo "preflight failed: 8080/50051 already listening (production must be stopped in an authorized window)" >&2
  exit 2
fi
test -r "/proc/$PROTECTED_PID/cmdline" || { echo "protected device pid missing: $PROTECTED_PID" >&2; exit 2; }
PROTECTED_CMD="$(tr '\0' ' ' < "/proc/$PROTECTED_PID/cmdline")"
case "$PROTECTED_CMD" in
  *decklinkvideosink*device-number=2*) ;;
  *) echo "protected pid identity mismatch: $PROTECTED_CMD" >&2; exit 2 ;;
esac
if [ "$RUNG" != "probe" ]; then
  test -r "$EXPECTED_TOPOLOGY" || { echo "expected topology not readable: $EXPECTED_TOPOLOGY" >&2; exit 2; }
  python3 - "$EXPECTED_TOPOLOGY" <<'PYTOP'
import json, sys
t = json.load(open(sys.argv[1]))
int(t["devices"])
int(t["ff_children_dwell"])
PYTOP
fi
if [ -e "$EV" ] || [ -e "${EV}.driver.log" ] || [ -e "${EV}.driver.pid" ]; then
  echo "evidence destination exists; refusing to overwrite: $EV" >&2
  exit 2
fi
mkdir -p "$EV"
if [ "$LANE_MODE" = "continuous" ]; then
  DRIVER_MODE="continuous"; CONT_SECONDS="$TARGET_SECONDS"
else
  DRIVER_MODE="$RUNG"   # probe|rung-style: driver treats any non probe/continuous value as a churn rung
fi
export EV MODE="$DRIVER_MODE" CONT_SECONDS TAG CYCLES DWELL REPLAY_EVERY \
  VBMF_FF_BIN FF_BINDING_MANIFEST VBMF_MACHINE_ID SOURCE_COMMIT \
  FF_BIN_SHA256="$ACTUAL_BIN_SHA"
FF_MANIFEST_SHA256=$(sha256sum "$FF_BINDING_MANIFEST" | cut -d' ' -f1)
export FF_MANIFEST_SHA256 PROTECTED_PID

if [ "$RUNG" = "probe" ]; then
  if bash "$BASE_DRIVER" > "${EV}.driver.log" 2>&1; then
    echo "probe PASS: topology pin at $EV/probe-topology.json (pass it via EXPECTED_TOPOLOGY for smoke/2h/8h/24h)"
    exit 0
  fi
  echo "probe FAILED (rc=$?); see ${EV}.driver.log / $EV/abort.txt" >&2
  exit 2
fi

# ── 资格档: driver → collector → analyzer 全链 ──
bash "$BASE_DRIVER" > "${EV}.driver.log" 2>&1 &
DRIVER_PID=$!
echo "$DRIVER_PID" > "${EV}.driver.pid"

for _ in $(seq 1 720); do
  test -f "$EV/pid" && break
  kill -0 "$DRIVER_PID" 2>/dev/null || break
  sleep 0.25
done
if ! test -f "$EV/pid"; then
  wait "$DRIVER_PID" || true
  echo "runtime pid file did not appear" >&2
  exit 2
fi

python3 "$COLLECTOR" \
  --evidence-dir "$EV" \
  --pid-file "$EV/pid" \
  --target-seconds "$TARGET_SECONDS" \
  --source-commit "$SOURCE_COMMIT" \
  --binary-path "$VBMF_FF_BIN" \
  --manifest-path "$FF_BINDING_MANIFEST" \
  --driver-path "$BASE_DRIVER" \
  --protected-pid "$PROTECTED_PID" \
  --stop-marker "$EV/ff-stop.marker" \
  >"$EV/ff-sidecar.log" 2>&1 &
COLLECTOR_PID=$!

set +e
wait "$DRIVER_PID"
DRIVER_RC=$?
wait "$COLLECTOR_PID"
COLLECTOR_RC=$?
set -e

echo "driver_rc=$DRIVER_RC collector_rc=$COLLECTOR_RC" > "$EV/ff-runner-status.txt"
# shellcheck disable=SC2086  # SMOKE_FLAG is empty or the literal --smoke
set +e
if [ "$LANE_MODE" = "continuous" ]; then
  python3 "$ANALYZER" "$EV" \
    --lane-mode continuous \
    --target-seconds "$TARGET_SECONDS" \
    --dwell-seconds "$DWELL" \
    --expected-topology-json "$EXPECTED_TOPOLOGY" \
    $SMOKE_FLAG \
    --write-json
else
  python3 "$ANALYZER" "$EV" \
    --target-seconds "$TARGET_SECONDS" \
    --expected-cycles "$CYCLES" \
    --replay-every "$REPLAY_EVERY" \
    --expected-topology-json "$EXPECTED_TOPOLOGY" \
    $SMOKE_FLAG \
    --write-json
fi
ANALYZER_RC=$?
set -e

# Acceptance authority is the analyzer (the driver is an evidence producer):
# rc!=0 on any stage refuses the rung. In smoke mode rc==0 can only mean
# SMOKE_PASS_NOT_QUALIFICATION (a fixed 120s/6-cycle run is never a
# qualification rung; only ff2_rss_bounded is tolerated there). 2h/8h/24h
# rc==0 means PASS with zero tolerated failures.
if [ "$DRIVER_RC" -ne 0 ] || [ "$COLLECTOR_RC" -ne 0 ] || [ "$ANALYZER_RC" -ne 0 ]; then
  echo "rung failed: driver_rc=$DRIVER_RC collector_rc=$COLLECTOR_RC analyzer_rc=$ANALYZER_RC" >&2
  exit 2
fi
if [ -n "$SMOKE_FLAG" ]; then
  echo "smoke_accepted=1 analyzer=SMOKE_PASS_NOT_QUALIFICATION" >> "$EV/ff-runner-status.txt"
  echo "harness-smoke accepted: NOT a qualification rung"
fi
echo "rung complete: evidence at $EV"
