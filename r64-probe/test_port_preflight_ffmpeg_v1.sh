#!/usr/bin/env bash
# W2-BMD-01 开窗前修订 — FF lane 端口门负例矩阵（隔离运行：无真实端口绑定、
# 无硬件、无生产接触；ss 用忠实行形态的 shim，其余输入全部 dummy）。
#
# 机械证明（wrapper run-long-ffmpeg-v1.sh 与 driver r64-stability-ffmpeg-v1.sh
# 各自独立，双层都验）：
#   * ss 报告 :8080 / :50051 监听（v4/IPv6 形态）→ 拒绝启动（exit 2, "already listening"）
#   * ss 只报无关端口                            → 端口门通过（推进到 protected-pid 检查才失败）
#   * ss 不可用 / ss -ltn 失败                   → fail-closed 拒绝（不再静默跳过）
set -uo pipefail

REPO_ROOT=$(cd "$(dirname "$0")/.." && pwd)
WRAPPER="$REPO_ROOT/r64-probe/run-long-ffmpeg-v1.sh"
DRIVER="$REPO_ROOT/r64-probe/r64-stability-ffmpeg-v1.sh"

PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "PASS: $*"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL: $*" >&2; }

WORK=$(mktemp -d /tmp/vbmf-ff-port-preflight.XXXXXX)
cleanup() { rm -rf -- "$WORK"; }
trap cleanup EXIT

# --- 忠实 ss shim：SS_LINES 以真实 `ss -ltn` 行形态输出；SS_FAIL=1 时整体失败 ---
SHIM="$WORK/bin"
mkdir -p "$SHIM"
cat > "$SHIM/ss" <<'STUBEOF'
#!/usr/bin/env bash
if [ "${SS_FAIL:-0}" = "1" ]; then
  echo "ss shim: injected failure" >&2
  exit 1
fi
printf '%s\n' "${SS_LINES:-}"
STUBEOF
chmod +x "$SHIM/ss"

# --- 端口门之前的全部输入（dummy，只求通过格式/存在性检查）---
BIN="$WORK/media-agent"; printf '#!/bin/sh\nexit 0\n' > "$BIN"; chmod +x "$BIN"
BIN_SHA=$(sha256sum "$BIN" | cut -d' ' -f1)
MANIFEST="$WORK/device-binding.json"
printf '{"machine_id":"test-machine-id"}\n' > "$MANIFEST"
EV="$WORK/ev"; mkdir -p "$EV"
DUMMY_PID=999999   # /proc 下不存在（macOS 无 /proc，Linux 无此 pid）⇒ protected 检查必失败

# wrapper 共同 env（RUNG=probe：不需要 EXPECTED_TOPOLOGY）
wrap() {  # wrap <ss-lines> …；经 shim PATH 调 wrapper probe
  env PATH="$SHIM:$PATH" SS_LINES="$1" RUNG=probe \
    SOURCE_COMMIT=0000000000000000000000000000000000000000 \
    VBMF_FF_BIN="$BIN" VBMF_FF_EXPECTED_BIN_SHA256="$BIN_SHA" \
    FF_BINDING_MANIFEST="$MANIFEST" VBMF_MACHINE_ID=test-machine-id \
    PROTECTED_PID=$DUMMY_PID HOME="$WORK/home" \
    bash "$WRAPPER" probe 2>&1
}
# driver 共同 env（MODE=rung 默认；machine_id 检查只在 wrapper）
drv() {
  env PATH="$SHIM:$PATH" SS_LINES="$1" \
    EV="$EV" VBMF_FF_BIN="$BIN" FF_BINDING_MANIFEST="$MANIFEST" \
    VBMF_MACHINE_ID=test-machine-id \
    SOURCE_COMMIT=0000000000000000000000000000000000000000 \
    FF_BIN_SHA256="$BIN_SHA" FF_MANIFEST_SHA256=0000000000000000000000000000000000000000000000000000000000000000 \
    PROTECTED_PID=$DUMMY_PID \
    bash "$DRIVER" 2>&1
}

assert_reject() { # assert_reject <name> <cmd-output-file>
  local name=$1 out=$2
  if grep -q "already listening" "$out" && grep -q "preflight failed" "$out"; then
    ok "$name"
  else
    bad "$name (expected already-listening refusal, got: $(head -3 "$out"))"
  fi
}
assert_proceeds() { # 端口门通过 ⇒ 下一道门（protected pid）才失败
  local name=$1 out=$2
  if grep -q "protected device pid missing" "$out" && ! grep -q "already listening" "$out"; then
    ok "$name"
  else
    bad "$name (expected port gate to pass then protected-pid refusal, got: $(head -3 "$out"))"
  fi
}
assert_failclosed() {
  local name=$1 out=$2 needle=$3
  if grep -q "$needle" "$out"; then
    ok "$name"
  else
    bad "$name (expected '$needle', got: $(head -3 "$out"))"
  fi
}

OUT="$WORK/out"

# --- 1. 占用拒绝（v4 8080 / v4 50051 / IPv6 8080，双层各自独立）---
wrap "LISTEN 0 128 127.0.0.1:8080 0.0.0.0:*" > "$OUT"; assert_reject "wrapper refuses :8080 (v4)" "$OUT"
wrap "LISTEN 0 128 0.0.0.0:50051 0.0.0.0:*"  > "$OUT"; assert_reject "wrapper refuses :50051 (v4)" "$OUT"
wrap "LISTEN 0 128 [::]:8080 [::]:*"         > "$OUT"; assert_reject "wrapper refuses :8080 (IPv6)" "$OUT"
drv  "LISTEN 0 128 127.0.0.1:8080 0.0.0.0:*" > "$OUT"; assert_reject "driver refuses :8080 (v4)" "$OUT"
drv  "LISTEN 0 128 0.0.0.0:50051 0.0.0.0:*"  > "$OUT"; assert_reject "driver refuses :50051 (v4)" "$OUT"

# --- 2. 无关端口不误伤：端口门放行，推进到 protected-pid 检查 ---
wrap "LISTEN 0 128 127.0.0.1:9090 0.0.0.0:*" > "$OUT"; assert_proceeds "wrapper passes clean ss (next gate fires)" "$OUT"
drv  "LISTEN 0 128 127.0.0.1:9090 0.0.0.0:*" > "$OUT"; assert_proceeds "driver passes clean ss (next gate fires)" "$OUT"

# --- 3. fail-closed：ss 不可用 / ss -ltn 失败 = 无法证明端口空闲 ⇒ 拒绝 ---
SS_FAIL=1 wrap "" > "$OUT"; assert_failclosed "wrapper fails closed on ss -ltn failure" "$OUT" "ss -ltn failed"
SS_FAIL=1 drv  "" > "$OUT"; assert_failclosed "driver fails closed on ss -ltn failure" "$OUT" "ss -ltn failed"

# ss 完全不在 PATH：构造只缺 ss 的受限 PATH（其余常用工具保留）
NOSS="$WORK/noss"; mkdir -p "$NOSS"
for d in /usr/bin /bin /usr/sbin /sbin; do
  [ -d "$d" ] || continue
  for f in "$d"/*; do
    b=${f##*/}; [ "$b" = "ss" ] && continue
    [ -e "$NOSS/$b" ] || ln -s "$f" "$NOSS/$b" 2>/dev/null || true
  done
done
env PATH="$NOSS" RUNG=probe \
  SOURCE_COMMIT=0000000000000000000000000000000000000000 \
  VBMF_FF_BIN="$BIN" VBMF_FF_EXPECTED_BIN_SHA256="$BIN_SHA" \
  FF_BINDING_MANIFEST="$MANIFEST" VBMF_MACHINE_ID=test-machine-id \
  PROTECTED_PID=$DUMMY_PID HOME="$WORK/home" \
  bash "$WRAPPER" probe > "$OUT" 2>&1
assert_failclosed "wrapper fails closed when ss absent" "$OUT" "ss unavailable"
env PATH="$NOSS" \
  EV="$EV" VBMF_FF_BIN="$BIN" FF_BINDING_MANIFEST="$MANIFEST" \
  VBMF_MACHINE_ID=test-machine-id \
  SOURCE_COMMIT=0000000000000000000000000000000000000000 \
  FF_BIN_SHA256="$BIN_SHA" FF_MANIFEST_SHA256=0000000000000000000000000000000000000000000000000000000000000000 \
  PROTECTED_PID=$DUMMY_PID \
  bash "$DRIVER" > "$OUT" 2>&1
assert_failclosed "driver fails closed when ss absent" "$OUT" "ss unavailable"

echo
echo "=== FF port-preflight matrix: PASS=$PASS FAIL=$FAIL ==="
[ "$FAIL" -eq 0 ]
