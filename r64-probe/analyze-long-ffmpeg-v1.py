#!/usr/bin/env python3
"""PR-STAB-01-FF v1 analyzer — FFmpeg production lane acceptance authority.

Companion of the byte-frozen analyze-long-v3.py (GStreamer diagnostic lane;
untouched). Threshold values are copied VERBATIM from v3; the criterion
mapping is documented in r64-probe/FFMPEG-LANE-V1.md. Summary:

Lane-verbatim (same formula, same threshold, same name root):
  threads/fd/RSS bounds, drops/clock zero, events no-critical, wallclock
  duration, RSS terminal plateau (<=1.0 MB/h), fd highwater, replay exact,
  sidecar coverage/monotonic/http-200/socket bounds, identity pin,
  teardown residue, protected-device continuity.

Lane-mapped (documented substitutions — the v3 original is not measurable on
this lane, the gate intent is preserved by a lane-real signal):
  v2 switch_epoch/observed/switches_executed (resident-session switch cycle)
      → ff3_start/stop_all_executed + ff3_cycles_released_clean
        (the FF lane's per-cycle session lifecycle);
  v2/v3 watchdog tick gates (GStreamer execution-group watchdog, which does
      not exist on the FF lane)
      → ff3_dual_face_latency (health HTTP + runtime RPC, all 200,
        p99<=50ms, max<=500ms) + per-cycle media advancement;
  v3 sidecar frozen topology (devices=3, pipelines=3, sessions=1, inputs=2)
      → ff3 topology pin: REQUIRED --expected-topology-json (produced by the
        probe rung; no defaults), ff_children_dwell pinned per cycle;
  v3 GStreamer anatomy gates (E4_INGEST_ANATOMY pad probes)
      → ff3_frames_advance_per_cycle (FFmpeg frame counters from /health
        pipelines[] advancing inside every dwell window).

W2-BMD-01 v1.1 additions (thresholds fixed here BEFORE any qualification
run; same fail-closed discipline):
  ff4 — real FFmpeg subprocess resource evidence (ff-children.csv +
        ff_tree_rss_kb from the collector):
    ff4_child_series_present      per-sample child series exists in window
    ff4_tree_rss_terminal_plateau terminal-half OLS of tree RSS ≤ same
                                  frozen limit as the agent (default
                                  1.0 MB/h — no relaxation, verbatim v3)
    ff4_child_rss_bounded         per child identity (pid,start_time) with
                                  ≥6 window samples: last 1/3 ≤ first
                                  1/3 + 50MB and non-monotonic (verbatim
                                  v2 shape); identities with fewer
                                  samples are counted, not silently merged
    ff4_no_zombie_accumulation    no identity observed in state Z for ≥2
                                  consecutive samples (reaped within one
                                  cadence)
  continuous lane (--lane-mode continuous; ONE session, no restarts):
    ff4_children_count_constant   sidecar ff_children == topology pin for
                                  every active sample
    ff4_child_identity_continuity every child identity spans the whole
                                  active window (±90s) — an FFmpeg child
                                  respawning mid-rung is an unplanned
                                  media restart
    ff4_protected_alive_continuous protected device-2 output alive at
                                  every sample (mid-run loss, not only
                                  before/after)
    ff5_single_session_identity   one session_uuid across all driver rows
    ff5_phase_continuous_running  phase == running in every row
    ff5_frames_advance_per_interval frame counters strictly advance in
                                  every dwell interval (0 < Δ)
    ff5_interval_continuity       max gap between consecutive driver
                                  samples ≤ 3× DWELL (sampling holes are
                                  fail-closed, never interpolated)
    ff5_no_unplanned_restart      continuity-events.jsonl empty: any
                                  recorded anomaly (identity change, phase
                                  exit, stall, runtime death, protected
                                  loss, health face unreadable) fails the
                                  rung under frozen rules; the driver
                                  never resets the stats window, so the
                                  verdict always spans the full target
"""
from __future__ import annotations

import argparse
import csv
import datetime as dt
import json
import math
from pathlib import Path
import re
import statistics
from typing import Any

ANSI = re.compile(r"\x1b\[[0-9;]*m")
ISO_TS = re.compile(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z)")

# Harness-smoke-only profile: the only parameters --smoke may ever run with.
SMOKE_PARAMS = (120, 6, 5)
# The single failure a harness-smoke verdict may tolerate (verbatim v3 rule).
SMOKE_TOLERATED_GATES = ("ff2_rss_bounded",)

# Slope-validity floor: terminal-half OLS against a 1.0 MB/h threshold is
# statistically meaningless below 30 minutes of active window (measured
# 2026-12-12 on BMD: a 120s harness-smoke shows +4.6MB/h pure warm-up slope;
# qualification rungs span 2h+ and are unaffected). Below the floor the slope
# gates are NOT_APPLICABLE — recorded honestly, never silently PASSing.
SLOPE_MIN_WINDOW_S = 1800

VALID_SOAK_STATES = {"Ready", "Capturing"}


def gate(name: str, ok: bool | None | str, note: str = "") -> dict[str, Any]:
    status = ("PASS" if ok is True else "FAIL" if ok is False
              else "NOT_APPLICABLE" if ok == "na" else "NOT_MEASURED")
    return {"name": name, "status": status, "note": note}


def mean(xs):
    return sum(xs) / len(xs)


def median(xs):
    return statistics.median(xs)


def quantile(xs, q: float):
    ys = sorted(xs)
    if not ys:
        return float("nan")
    return ys[min(len(ys) - 1, int((len(ys) - 1) * q))]


def ols_slope_per_hour(ts: list[int], values: list[float]) -> float:
    if len(ts) < 2:
        return float("nan")
    x = [(t - ts[0]) / 3600.0 for t in ts]
    xm, ym = mean(x), mean(values)
    den = sum((v - xm) ** 2 for v in x)
    if den == 0:
        return 0.0
    return sum((a - xm) * (b - ym) for a, b in zip(x, values)) / den


def load_csv(path: Path) -> list[dict[str, str]]:
    with path.open() as f:
        return list(csv.DictReader(f))


def json_status_executed(obj: Any) -> bool:
    return isinstance(obj, dict) and isinstance(obj.get("status"), dict) and obj["status"].get("status") == "executed"


def json_status_is(obj: Any, want: str) -> bool:
    return isinstance(obj, dict) and isinstance(obj.get("status"), dict) and obj["status"].get("status") == want


def _int_or_none(row: dict[str, str], key: str) -> int | None:
    try:
        return int(row[key])
    except (KeyError, TypeError, ValueError):
        return None


def rss_series(rows: list[dict[str, str]]) -> tuple[list[int], int]:
    """RSS 样本校验（v3 同款纪律）: 缺失/非正数绝不进入统计——无效样本数 > 0
    时必须 fail-closed（-1 会拉低后段均值并破坏单调性，使泄漏被误判 PASS）。"""
    raw = [_int_or_none(r, "rss_kb") for r in rows]
    invalid = sum(1 for v in raw if v is None or v <= 0)
    return [v for v in raw if v is not None and v > 0], invalid


def layer_ff2(ev: Path, rows: list[dict[str, str]], expected_cycles: int) -> list[dict[str, Any]]:
    gs: list[dict[str, Any]] = []

    ths = [int(r["threads"]) for r in rows]
    gs.append(gate("ff2_threads_bounded_oscillation", max(ths) - min(ths) <= 4,
                   f"min={min(ths)} max={max(ths)} spread={max(ths) - min(ths)}"))

    fds = [int(r["fd"]) for r in rows]
    gs.append(gate("ff2_fd_bounded", mean(fds[-3:]) <= mean(fds[:3]) + 8,
                   f"first3={mean(fds[:3]):.1f} last3={mean(fds[-3:]):.1f}"))

    rss, invalid_rss = rss_series(rows)
    if len(rss) < 2:
        gs.append(gate("ff2_rss_bounded", False,
                       f"valid_rss_samples={len(rss)} invalid_samples={invalid_rss}"))
    else:
        n3 = max(1, len(rss) // 3)
        mono = all(rss[i + 1] > rss[i] for i in range(len(rss) - 1))
        first3 = mean(rss[:n3]) / 1024
        last3 = mean(rss[-n3:]) / 1024
        gs.append(gate("ff2_rss_bounded", invalid_rss == 0 and last3 <= first3 + 50 and not mono,
                       f"first_third={first3:.1f}MB last_third={last3:.1f}MB "
                       f"delta={last3 - first3:.1f}MB monotonic={mono} invalid_samples={invalid_rss}"))

    drops_ok = all(_int_or_none(r, "dropped") == 0 and _int_or_none(r, "clock_lost") == 0 for r in rows)
    gs.append(gate("ff2_drops_clock_zero", drops_ok))

    crit_ok = True
    n_events = 0
    p = ev / "events.txt"
    if not p.exists():
        crit_ok = False
    else:
        for line in p.read_text().splitlines():
            if "critical" in line:
                n_events += 1
                if "critical=0" not in line and "critical=False" not in line:
                    crit_ok = False
    gs.append(gate("ff2_events_no_critical", crit_ok, f"samples={n_events}"))
    return gs


def lifecycle_gates(ev: Path, rows: list[dict[str, str]], expected_cycles: int,
                    replay_every: int, expected_children: int,
                    min_span: int) -> list[dict[str, Any]]:
    gs: list[dict[str, Any]] = []

    contiguous = len(rows) == expected_cycles and all(
        int(r["cycle"]) == i + 1 for i, r in enumerate(rows))
    gs.append(gate("ff3_evidence_complete", contiguous,
                   f"rows={len(rows)} expected={expected_cycles}"))

    ts = [int(r["ts"]) for r in rows]
    span = ts[-1] - ts[0]
    gs.append(gate("ff3_wallclock_duration", span >= min_span,
                   f"sample_span={span}s min_span={min_span}s"))
    metrics = {"cycle_span_s": span}

    # 每周期 start/stop 命令必须全部 executed（计数逐条核对, 不伪装成功）。
    starts_ok = starts_total = 0
    p = ev / "start-responses.jsonl"
    if p.exists():
        for line in p.read_text().splitlines():
            if not line.strip():
                continue
            starts_total += 1
            try:
                starts_ok += int(json_status_executed(json.loads(line)))
            except json.JSONDecodeError:
                pass
    gs.append(gate("ff3_start_all_executed", starts_total == expected_cycles and starts_ok == expected_cycles,
                   f"ok={starts_ok}/{starts_total} expected={expected_cycles}"))

    stops_ok = stops_total = 0
    p = ev / "stop-responses.jsonl"
    if p.exists():
        for line in p.read_text().splitlines():
            if not line.strip():
                continue
            stops_total += 1
            try:
                stops_ok += int(json_status_executed(json.loads(line)))
            except json.JSONDecodeError:
                pass
    gs.append(gate("ff3_stop_all_executed", stops_total == expected_cycles and stops_ok == expected_cycles,
                   f"ok={stops_ok}/{stops_total} expected={expected_cycles}"))

    # 每周期干净释放: released + 无活跃会话 + 资源回 available。
    released_ok = sum(
        1 for r in rows
        if r.get("phase_end") == "released"
        and _int_or_none(r, "sessions_active_end") == 0
        and _int_or_none(r, "resource_ok") == 1)
    gs.append(gate("ff3_cycles_released_clean", released_ok == expected_cycles,
                   f"clean={released_ok}/{expected_cycles}"))

    # 每 cycle dwell 窗口内 FFmpeg 帧计数推进（0 → 正增长; 无信号即 FAIL）。
    frames_ok = True
    f0 = f1 = 0
    for r in rows:
        fs = _int_or_none(r, "frames_v_start")
        fe = _int_or_none(r, "frames_v_end")
        if fs is None or fe is None or fe <= fs or fe <= 0:
            frames_ok = False
            f0, f1 = fs if fs is not None else -1, fe if fe is not None else -1
            break
        f0, f1 = fs, fe
    gs.append(gate("ff3_frames_advance_per_cycle", frames_ok, f"last_cycle={f0}->{f1}"))

    # dwell 窗口 ffmpeg 子进程数必须恒等于 pin 值（无泄漏、无缺失）。
    children_ok = all(_int_or_none(r, "ff_children_dwell") == expected_children for r in rows)
    got = sorted({_int_or_none(r, "ff_children_dwell") for r in rows})
    gs.append(gate("ff3_children_bounded", children_ok,
                   f"expected={expected_children} seen={got}"))

    # replay 语义移植: 每 REPLAY_EVERY 周期一次同 command_id 重复派发 → replayed。
    expected_replays = expected_cycles // replay_every
    p = ev / "replays.jsonl"
    if not p.exists():
        gs.append(gate("ff3_replay_exact", False, "replays.jsonl missing"))
    else:
        total = ok = 0
        for line in p.read_text().splitlines():
            if not line.strip():
                continue
            total += 1
            raw = line.split(" ", 1)[1] if line.startswith("cycle=") and " " in line else line
            try:
                j = json.loads(raw)
            except json.JSONDecodeError:
                continue
            ok += int(json_status_is(j, "replayed"))
        gs.append(gate("ff3_replay_exact", total == expected_replays and ok == expected_replays,
                       f"replayed={ok}/{total} expected={expected_replays}"))
    return gs


def latency_gates(ev: Path) -> list[dict[str, Any]]:
    gs: list[dict[str, Any]] = []
    vals: list[float] = []
    codes: list[int] = []
    p = ev / "latencies.txt"
    if not p.exists():
        gs.append(gate("ff3_dual_face_latency", None, "latencies.txt missing"))
        return gs
    for line in p.read_text().splitlines():
        parts = line.split()
        if len(parts) >= 4 and parts[-1].endswith("s"):
            try:
                codes.append(int(parts[-2]))
                vals.append(float(parts[-1][:-1]))
            except ValueError:
                pass
    if not vals:
        gs.append(gate("ff3_dual_face_latency", False, "no parsable latency rows"))
        return gs
    p99 = quantile(vals, 0.99)
    mx = max(vals)
    ok = all(c == 200 for c in codes) and p99 <= 0.050 and mx <= 0.500
    gs.append(gate("ff3_dual_face_latency", ok,
                   f"rows={len(vals)} non200={sum(c != 200 for c in codes)} "
                   f"p99={p99 * 1000:.3f}ms max={mx * 1000:.3f}ms"))
    return gs


def identity_gate(ev: Path) -> dict[str, Any]:
    ident = ev / "ff-identity.json"
    hdr_path = ev / "header.txt"
    if not ident.exists() or not hdr_path.exists():
        return gate("ff3_identity_pinned", None, "ff-identity.json/header.txt missing")
    j = json.loads(ident.read_text())
    hdr = hdr_path.read_text()
    ok = (bool(j.get("source_commit")) and bool(j.get("binary_sha256"))
          and bool(j.get("manifest_sha256"))
          and j["binary_sha256"] in hdr and j["manifest_sha256"] in hdr)
    return gate("ff3_identity_pinned", ok,
                f"source={j.get('source_commit')} binary={str(j.get('binary_sha256'))[:12]}…")


def active_window(rows: list[dict[str, str]]) -> tuple[list[dict[str, str]], int | None]:
    """Active-window slice of sidecar rows: first fully-served sample (both
    faces 200) to the end. Startup rows before it are diagnostics only; the
    driver touches the stop marker strictly before killing the runtime, so
    teardown rows must not appear at all (v3 collector contract)."""
    start = next((i for i, r in enumerate(rows)
                  if _int_or_none(r, "health_status") == 200 and _int_or_none(r, "runtime_status") == 200), None)
    if start is None:
        return [], None
    return rows[start:], start


def sidecar_gates(ev: Path, target_seconds: int, expected_devices: int) -> list[dict[str, Any]]:
    obs = ev / "ff-observations.csv"
    if not obs.exists():
        return [gate("ff3_sidecar_present", None, "ff-observations.csv missing")]
    rows = load_csv(obs)
    gs = [gate("ff3_sidecar_present", len(rows) >= 2, f"samples={len(rows)}")]
    if len(rows) < 2:
        return gs
    window, start = active_window(rows)
    if start is None:
        gs.append(gate("ff3_sidecar_coverage", False, "no dual-face-200 sample"))
        gs.append(gate("ff3_sidecar_dual_face_http_200", False, "no dual-face-200 sample"))
        gs.append(gate("ff3_sidecar_state_valid", False, "no dual-face-200 sample"))
        gs.append(gate("ff3_sidecar_invariants", False, "no dual-face-200 sample"))
        gs.append(gate("ff3_socket_bounded", False, "no dual-face-200 sample"))
        gs.append(gate("ff3_sidecar_timestamps_monotonic", False, "no dual-face-200 sample"))
        return gs
    diag = f"warmup_samples={start} active_samples={len(window)}"

    http_ok = all(_int_or_none(r, "health_status") == 200 and _int_or_none(r, "runtime_status") == 200
                  for r in window)
    gs.append(gate("ff3_sidecar_dual_face_http_200", http_ok, diag))

    state_ok = all(r.get("state") in VALID_SOAK_STATES for r in window)
    gs.append(gate("ff3_sidecar_state_valid", state_ok,
                   f"{diag} states={sorted({r.get('state') or '' for r in window})}"))

    inv_ok = all(_int_or_none(r, "devices") == expected_devices for r in window) \
        and all(_int_or_none(r, "dropped") == 0 and _int_or_none(r, "clock_lost") == 0 for r in window)
    gs.append(gate("ff3_sidecar_invariants", inv_ok,
                   f"{diag} expected_devices={expected_devices}"))

    sockets = []
    for r in window:
        s = _int_or_none(r, "socket_fds")
        sockets.append(s if s is not None else 10 ** 9)
    n = max(1, len(sockets) // 10)
    base = median(sockets[:n])
    tail = median(sockets[-n:])
    socket_ok = max(sockets) <= base + 4 and tail <= base + 2
    gs.append(gate("ff3_socket_bounded", socket_ok,
                   f"{diag} base={base:.1f} tail={tail:.1f} max={max(sockets)}"))

    raw_wts = [t for t in (_int_or_none(r, "ts") for r in window) if t is not None]
    wts = sorted(set(raw_wts))
    ts_monotonic = len(raw_wts) >= 2 and all(raw_wts[i + 1] > raw_wts[i] for i in range(len(raw_wts) - 1))
    coverage = (wts[-1] - wts[0]) if len(wts) >= 2 else 0
    gs.append(gate("ff3_sidecar_timestamps_monotonic", ts_monotonic,
                   f"samples={len(raw_wts)} unique={len(wts)}"))
    gs.append(gate("ff3_sidecar_coverage", coverage >= max(0, target_seconds - 60),
                   f"active_window={coverage}s target>={max(0, target_seconds - 60)}s {diag}"))
    return gs


def teardown_gates(ev: Path, expected_cycles: int) -> list[dict[str, Any]]:
    gs: list[dict[str, Any]] = []
    post = ev / "ff-postrun.json"
    if not post.exists():
        gs.extend([
            gate("ff3_teardown_residue", None, "ff-postrun.json missing"),
            gate("ff3_protected_device_unchanged", None, "ff-postrun.json missing"),
        ])
    else:
        j = json.loads(post.read_text())
        ls = j.get("listeners") or {}
        residue = (bool(j.get("runtime_process_absent"))
                   and not bool(ls.get("8080")) and not bool(ls.get("50051"))
                   and not (j.get("ffmpeg_processes_final") or []))
        gs.append(gate("ff3_teardown_residue", residue,
                       f"process_absent={j.get('runtime_process_absent')} listeners={ls} "
                       f"ffmpeg_final={len(j.get('ffmpeg_processes_final') or [])}"))
        gs.append(gate("ff3_protected_device_unchanged",
                       bool(j.get("protected_alive_after")) and bool(j.get("protected_unchanged"))))

    # 独立第二记录者（driver 侧 postrun）交叉核对 protected 不变与进程清场。
    drv = ev / "ff-postrun-driver.json"
    if not drv.exists():
        gs.append(gate("ff3_driver_postrun_crosscheck", None, "ff-postrun-driver.json missing"))
    else:
        d = json.loads(drv.read_text())
        ok = (bool(d.get("runtime_process_absent"))
              and not (d.get("ffmpeg_processes_final") or [])
              and bool(d.get("protected_unchanged")))
        gs.append(gate("ff3_driver_postrun_crosscheck", ok,
                       f"driver_residue_process_absent={d.get('runtime_process_absent')} "
                       f"driver_protected_unchanged={d.get('protected_unchanged')}"))
    return gs


def layer_ff3_resource_trends(ev: Path, rows: list[dict[str, str]],
                              plateau_limit: float) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    """Terminal RSS plateau + fd highwater over the driver samples (both
    modes; formulas verbatim v3)."""
    gs: list[dict[str, Any]] = []
    metrics: dict[str, Any] = {}
    ts = [int(r["ts"]) for r in rows]
    rss = [int(r["rss_kb"]) / 1024 for r in rows]
    span = ts[-1] - ts[0] if len(ts) >= 2 else 0
    if len(rows) >= 2 and span < SLOPE_MIN_WINDOW_S:
        metrics["rss_terminal_half_slope_mbph"] = None
        metrics["rss_plateau_limit_mbph"] = plateau_limit
        gs.append(gate("ff3_rss_terminal_plateau", "na",
                       f"NOT_APPLICABLE span={span}s < {SLOPE_MIN_WINDOW_S}s "
                       "slope-validity floor (short-window warm-up is not plateau evidence)"))
    elif len(rows) >= 2:
        h = len(rows) // 2
        slope = ols_slope_per_hour(ts[h:], rss[h:])
        jumps = [rss[i] - rss[i - 1] for i in range(1, len(rss)) if rss[i] - rss[i - 1] >= 4.0]
        metrics["rss_terminal_half_slope_mbph"] = slope
        metrics["rss_positive_steps_ge4mb"] = len(jumps)
        metrics["rss_plateau_limit_mbph"] = plateau_limit
        gs.append(gate("ff3_rss_terminal_plateau", slope <= plateau_limit,
                       f"terminal_half_slope={slope:.3f}MB/h limit={plateau_limit:g} "
                       f"steps>=4MB={len(jumps)}"))
    else:
        gs.append(gate("ff3_rss_terminal_plateau", False, "insufficient rows"))
        metrics["rss_plateau_limit_mbph"] = plateau_limit

    fds = [int(r["fd"]) for r in rows]
    n = max(3, len(fds) // 10)
    base = median(fds[:n])
    gs.append(gate("ff3_fd_highwater", max(fds) <= base + 8,
                   f"initial10pct_median={base:.1f} max={max(fds)}"))
    return gs, metrics


IDENTITY_SPAN_TOLERANCE_S = 90
CHILD_RSS_MIN_SAMPLES = 6
CHILD_RSS_DELTA_MB = 50.0
MAX_CONSECUTIVE_ZOMBIE_SAMPLES = 1
# FFmpeg child RSS carries decode-buffer jitter (KB–MB swings between 30s
# samples); raw OLS turns that into MB/h-scale false slopes. The frozen
# 1.0 MB/h limit therefore applies to a trailing rolling mean of this many
# samples (~5 min at the 30s collector cadence), fixed BEFORE any
# qualification run: linear leaks survive the smoothing, jitter cancels.
TREE_SLOPE_SMOOTH_SAMPLES = 10


def layer_ff4(ev: Path, window: list[dict[str, str]], expected_children: int,
              lane_mode: str, plateau_limit: float) -> list[dict[str, Any]]:
    """Real FFmpeg subprocess resource evidence (v1.1).

    Child identity is (pid, start_time) from /proc/<pid>/stat — PID reuse
    cannot merge two processes into one series. Thresholds were fixed here
    before any qualification run: tree plateau = the SAME frozen 1.0 MB/h
    limit as the agent; per-identity RSS = the verbatim v2 shape (+50MB,
    non-monotonic) for identities with >= 6 window samples."""
    gs: list[dict[str, Any]] = []

    # Tree RSS terminal plateau (active window only, valid samples only).
    pairs: list[tuple[int, float]] = []
    for r in window:
        t = _int_or_none(r, "ts")
        v = _int_or_none(r, "ff_tree_rss_kb")
        if t is not None and v is not None and v > 0:
            pairs.append((t, v / 1024.0))
    if len(pairs) >= 2:
        ts_l = [p[0] for p in pairs]
        vals = [p[1] for p in pairs]
        if ts_l[-1] - ts_l[0] < SLOPE_MIN_WINDOW_S:
            gs.append(gate("ff4_tree_rss_terminal_plateau", "na",
                           f"NOT_APPLICABLE span={ts_l[-1] - ts_l[0]}s < {SLOPE_MIN_WINDOW_S}s "
                           "slope-validity floor (short-window warm-up is not plateau evidence)"))
        else:
            if len(vals) >= TREE_SLOPE_SMOOTH_SAMPLES:
                smooth = [mean(vals[max(0, i - TREE_SLOPE_SMOOTH_SAMPLES + 1): i + 1])
                          for i in range(len(vals))]
                smooth_note = f"rolling_mean({TREE_SLOPE_SMOOTH_SAMPLES})"
            else:
                smooth = vals
                smooth_note = "raw(<10 samples)"
            h = len(smooth) // 2
            slope = ols_slope_per_hour(ts_l[h:], smooth[h:])
            gs.append(gate("ff4_tree_rss_terminal_plateau", slope <= plateau_limit,
                           f"terminal_half_slope={slope:.3f}MB/h limit={plateau_limit:g} "
                           f"samples={len(pairs)} smoothing={smooth_note}"))
    else:
        gs.append(gate("ff4_tree_rss_terminal_plateau", False,
                       f"valid_tree_samples={len(pairs)} (collector without ff_tree_rss_kb?)"))

    kids_p = ev / "ff-children.csv"
    if not kids_p.exists():
        gs.append(gate("ff4_child_series_present", None, "ff-children.csv missing"))
        gs.append(gate("ff4_child_rss_bounded", None, "ff-children.csv missing"))
        gs.append(gate("ff4_no_zombie_accumulation", None, "ff-children.csv missing"))
        if lane_mode == "continuous":
            gs.append(gate("ff4_children_count_constant", None, "ff-children.csv missing"))
            gs.append(gate("ff4_child_identity_continuity", None, "ff-children.csv missing"))
            gs.append(gate("ff4_protected_alive_continuous", None, "no active sidecar window"))
        return gs

    if window:
        w_start, w_end = int(window[0]["ts"]), int(window[-1]["ts"])
    else:
        w_start, w_end = -(10 ** 12), 10 ** 12
    kids = []
    for r in load_csv(kids_p):
        t = _int_or_none(r, "ts")
        if t is None or not (w_start <= t <= w_end):
            continue
        kids.append(r)
    gs.append(gate("ff4_child_series_present", len(kids) >= 1,
                   f"child_samples={len(kids)} window=[{w_start},{w_end}]"))

    per_id: dict[tuple[str, str], list[dict[str, str]]] = {}
    for r in kids:
        key = (r.get("pid") or "", r.get("start_time") or "")
        if key[0] == "" or key[1] == "":
            # identity incomplete → accounting would be untrustworthy
            gs.append(gate("ff4_child_rss_bounded", False, "child row missing pid/start_time identity"))
            gs.append(gate("ff4_no_zombie_accumulation", False, "child row missing pid/start_time identity"))
            return gs if lane_mode != "continuous" else gs
        per_id.setdefault(key, []).append(r)

    # Per-identity RSS bound (v2 shape) for long-lived identities.
    long_ids = 0
    bad_ids: list[str] = []
    for key, series in sorted(per_id.items()):
        series = sorted(series, key=lambda r: int(r["ts"]))
        vals = [v for v in (_int_or_none(r, "rss_kb") for r in series) if v is not None and v > 0]
        invalid = sum(1 for v in (_int_or_none(r, "rss_kb") for r in series) if v is None or v <= 0)
        if len(vals) < CHILD_RSS_MIN_SAMPLES:
            continue
        long_ids += 1
        n3 = max(1, len(vals) // 3)
        mono = all(vals[i + 1] > vals[i] for i in range(len(vals) - 1))
        first3 = mean(vals[:n3]) / 1024
        last3 = mean(vals[-n3:]) / 1024
        if invalid > 0 or last3 > first3 + CHILD_RSS_DELTA_MB or mono:
            bad_ids.append(f"{key[0]}@{key[1]} first={first3:.1f}MB last={last3:.1f}MB "
                           f"mono={mono} invalid={invalid}")
    gs.append(gate("ff4_child_rss_bounded", not bad_ids,
                   f"long_lived_identities={long_ids} short_lived_identities={len(per_id) - long_ids} "
                   + ("; ".join(bad_ids[:4]) if bad_ids else "bounded")))

    # Zombie reaping: an unreaped child stays in state Z forever.
    worst_z = 0
    for key, series in per_id.items():
        series = sorted(series, key=lambda r: int(r["ts"]))
        run = 0
        for r in series:
            run = run + 1 if r.get("state") == "Z" else 0
            worst_z = max(worst_z, run)
    gs.append(gate("ff4_no_zombie_accumulation", worst_z <= MAX_CONSECUTIVE_ZOMBIE_SAMPLES,
                   f"max_consecutive_zombie_samples={worst_z} limit={MAX_CONSECUTIVE_ZOMBIE_SAMPLES}"))

    if lane_mode != "continuous":
        return gs

    # Soak window: rows where the session is actually active
    # (sessions_active == 1). The observation span covers boot (pre-dispatch:
    # Ready, 0 frames, 0 children) and the planned-stop teardown tail
    # (children reaped) — lifecycle facts, not soak evidence (measured
    # 2026-12-12 cont-smoke). Unplanned session exit mid-rung is caught by
    # ff5/events regardless of this trim.
    def _sa(r: dict[str, str]) -> int | None:
        return _int_or_none(r, "sessions_active")
    if window and all(_sa(r) is None for r in window):
        soak = window  # column absent → strict full window (fail-closed)
    else:
        soak = [r for r in window if _sa(r) == 1]

    if not soak:
        gs.append(gate("ff4_children_count_constant", False,
                       "no soak rows (no sample with sessions_active==1)"))
        gs.append(gate("ff4_child_identity_continuity", False,
                       "no soak rows (no sample with sessions_active==1)"))
    else:
        s_start, s_end = int(soak[0]["ts"]), int(soak[-1]["ts"])
        # Children count == topology pin for every soak sample. Bring-up trim
        # (measured 2026-12-12): the first soak sample(s) may precede child
        # spawn; evaluation starts at the first sample where children == pin;
        # ANY later deviation, including vanishing, still fails.
        counts = [_int_or_none(r, "ff_children") for r in soak]
        start_idx = next((i for i, c in enumerate(counts) if c == expected_children), None)
        if start_idx is None:
            gs.append(gate("ff4_children_count_constant", False,
                           f"expected={expected_children} never reached "
                           f"(seen={sorted({c for c in counts if c is not None})})"))
        else:
            tail = counts[start_idx:]
            counts_ok = all(c == expected_children for c in tail)
            gs.append(gate("ff4_children_count_constant", counts_ok,
                           f"expected={expected_children} soak_rows={len(soak)} "
                           f"bringup_trimmed_samples={start_idx} "
                           f"seen_tail={sorted({c for c in tail if c is not None})}"))

        # Every child identity spans the whole soak window → no mid-rung
        # media restart.
        s_kids = [r for r in kids
                  if s_start <= int(r["ts"]) <= s_end]
        id_first: dict[tuple[str, str], int] = {}
        id_last: dict[tuple[str, str], int] = {}
        for r in s_kids:
            key = (r.get("pid") or "", r.get("start_time") or "")
            t = int(r["ts"])
            if key not in id_first:
                id_first[key] = t
            id_last[key] = max(id_last.get(key, t), t)
        if not id_first:
            gs.append(gate("ff4_child_identity_continuity", False, "no child identities in soak window"))
        else:
            broken = [f"{k[0]}@{k[1]} [{v}..{id_last[k]}]"
                      for k, v in id_first.items()
                      if v > s_start + IDENTITY_SPAN_TOLERANCE_S or id_last[k] < s_end - IDENTITY_SPAN_TOLERANCE_S]
            gs.append(gate("ff4_child_identity_continuity", not broken,
                           f"identities={len(id_first)} soak_window=[{s_start},{s_end}] "
                           + ("; ".join(broken[:4]) if broken else "all identities span the soak window")))

    # Protected device-2 output alive at EVERY active sample (mid-run).
    alive = [r.get("protected_alive") for r in window]
    alive_ok = all(a == "True" for a in alive)
    gs.append(gate("ff4_protected_alive_continuous", alive_ok,
                   f"alive_true={sum(1 for a in alive if a == 'True')}/{len(alive)}"))
    return gs


def layer_ff5(ev: Path, rows: list[dict[str, str]], dwell: int,
              min_span: int) -> list[dict[str, Any]]:
    """Sustained-media continuity gates (continuous lane only).

    Frozen rules: ONE session for the whole rung, frames advance in every
    interval, sampling has no holes, and any recorded continuity event
    (session identity change, phase exit, frame stall, runtime death,
    protected loss, health face unreadable, children count change) fails the
    rung. The driver never resets its stats window, so these verdicts always
    span the full target wall-clock."""
    gs: list[dict[str, Any]] = []

    ts = [int(r["ts"]) for r in rows]
    span = ts[-1] - ts[0] if len(rows) >= 2 else 0
    gs.append(gate("ff3_wallclock_duration", span >= min_span,
                   f"sample_span={span}s min_span={min_span}s"))

    uuids = sorted({(r.get("session_uuid") or "") for r in rows})
    gs.append(gate("ff5_single_session_identity",
                   len(rows) >= 1 and len(uuids) == 1 and uuids[0] != "",
                   f"distinct_session_uuids={len(uuids)}"))

    bad_phase = sum(1 for r in rows if r.get("phase") != "running")
    gs.append(gate("ff5_phase_continuous_running", len(rows) >= 1 and bad_phase == 0,
                   f"non_running_rows={bad_phase} rows={len(rows)}"))

    frames_ok = True
    f0 = f1 = -1
    for r in rows:
        fs = _int_or_none(r, "frames_v_start")
        fe = _int_or_none(r, "frames_v_end")
        if fs is None or fe is None or fe <= fs or fe <= 0:
            frames_ok = False
            f0, f1 = fs if fs is not None else -1, fe if fe is not None else -1
            break
        f0, f1 = fs, fe
    gs.append(gate("ff5_frames_advance_per_interval", frames_ok, f"last_interval={f0}->{f1}"))

    gaps = [ts[i + 1] - ts[i] for i in range(len(ts) - 1)]
    max_gap = max(gaps) if gaps else 0
    gs.append(gate("ff5_interval_continuity", len(rows) >= 2 and max_gap <= 3 * dwell,
                   f"max_gap={max_gap}s limit={3 * dwell}s (3× DWELL={dwell}s)"))

    ev_p = ev / "continuity-events.jsonl"
    events: list[str] = []
    if ev_p.exists():
        for line in ev_p.read_text().splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                j = json.loads(line)
                events.append(str(j.get("event") or line[:80]))
            except json.JSONDecodeError:
                events.append(line[:80])
    gs.append(gate("ff5_no_unplanned_restart", not events,
                   f"events={len(events)} kinds={sorted(set(events))}"))
    return gs


def smoke_args_error(smoke: bool, target_seconds: int, expected_cycles: int | None,
                     replay_every: int, lane_mode: str) -> str | None:
    if lane_mode == "continuous":
        if expected_cycles is not None or replay_every != 5:
            return "continuous mode takes no --expected-cycles/--replay-every (one session, no cycles)"
        if smoke and target_seconds != SMOKE_PARAMS[0]:
            return "continuous --smoke accepts only the fixed harness-smoke profile: --target-seconds 120"
        if not smoke and target_seconds < 7200:
            return "continuous qualification rungs start at 7200s; shorter runs are cont-smoke only"
        return None
    if expected_cycles is None:
        return "churn mode requires --expected-cycles"
    params = (target_seconds, expected_cycles, replay_every)
    if smoke and params != SMOKE_PARAMS:
        return "--smoke accepts only the fixed harness-smoke profile: --target-seconds 120 --expected-cycles 6 --replay-every 5"
    if not smoke and params == SMOKE_PARAMS:
        return "120s/6-cycle/replay=5 is the harness-smoke profile: pass --smoke; it is not a qualification rung"
    return None


def smoke_verdict(strict_pass: bool) -> str:
    return "SMOKE_PASS_NOT_QUALIFICATION" if strict_pass else "SMOKE_FAIL"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("evidence_dir")
    ap.add_argument("--lane-mode", choices=("churn", "continuous"), default="churn",
                    help="churn = per-cycle session lifecycle ladder (v1); "
                         "continuous = ONE session held for the whole rung (v1.1)")
    ap.add_argument("--target-seconds", type=int, required=True)
    ap.add_argument("--expected-cycles", type=int, default=None,
                    help="churn mode only (required there; forbidden in continuous mode)")
    ap.add_argument("--replay-every", type=int, default=5)
    ap.add_argument("--dwell-seconds", type=int, default=28,
                    help="continuous mode only: driver dwell; ff5_interval_continuity "
                         "fails on gaps > 3× dwell")
    ap.add_argument("--expected-topology-json", required=True,
                    help="REQUIRED topology pin (probe-topology.json); no defaults. "
                         "Uses devices + ff_children_dwell.")
    ap.add_argument("--min-span-seconds", type=int, default=None,
                    help="override wall-clock floor (defaults to --target-seconds for "
                         "churn, target-60s for continuous)")
    ap.add_argument("--smoke", action="store_true",
                    help="harness-smoke-only mode: churn fixed 120s/6-cycle or continuous "
                         "fixed 120s single-session toolchain chain check, "
                         "never a qualification rung")
    ap.add_argument("--write-json", action="store_true")
    ap.add_argument("--rss-plateau-limit-mb-h", type=float, default=1.0,
                    help="terminal-half RSS slope limit (MB/h). Default 1.0 keeps the frozen gate; "
                         "raise ONLY with a recorded justification for a measured external leak rate.")
    args = ap.parse_args()
    err = smoke_args_error(args.smoke, args.target_seconds, args.expected_cycles,
                           args.replay_every, args.lane_mode)
    if err:
        ap.error(err)
    if args.lane_mode == "continuous":
        default_span = max(0, args.target_seconds - 60)
    else:
        default_span = args.target_seconds
    min_span = args.min_span_seconds if args.min_span_seconds is not None else default_span

    try:
        topo = json.loads(Path(args.expected_topology_json).read_text())
        expected_devices = int(topo["devices"])
        expected_children = int(topo["ff_children_dwell"])
    except (OSError, KeyError, ValueError) as e:
        ap.error(f"--expected-topology-json must provide integers devices and ff_children_dwell: {e}")

    ev = Path(args.evidence_dir)
    rows = load_csv(ev / "samples.csv")
    gs = layer_ff2(ev, rows, 0)
    if args.lane_mode != "continuous":
        gs.extend(lifecycle_gates(ev, rows, args.expected_cycles, args.replay_every,
                                  expected_children, min_span))
    g_res, metrics = layer_ff3_resource_trends(ev, rows, args.rss_plateau_limit_mb_h)
    gs.extend(g_res)

    gs.extend(latency_gates(ev))
    gs.append(identity_gate(ev))
    gs.extend(sidecar_gates(ev, args.target_seconds, expected_devices))
    gs.extend(teardown_gates(ev, args.expected_cycles or 0))

    # ff4 subprocess-resource layer on the shared active sidecar window.
    window: list[dict[str, str]] = []
    obs = ev / "ff-observations.csv"
    if obs.exists():
        window, _ = active_window(load_csv(obs))
    gs.extend(layer_ff4(ev, window, expected_children, args.lane_mode,
                        args.rss_plateau_limit_mb_h))
    if args.lane_mode == "continuous":
        gs.extend(layer_ff5(ev, rows, args.dwell_seconds, min_span))

    failed = [g for g in gs if g["status"] == "FAIL"]
    missing = [g for g in gs if g["status"] == "NOT_MEASURED"]
    not_applicable = [g for g in gs if g["status"] == "NOT_APPLICABLE"]
    if args.smoke:
        tolerated = [g["name"] for g in failed if g["name"] in SMOKE_TOLERATED_GATES]
        intolerable = [g["name"] for g in failed if g["name"] not in SMOKE_TOLERATED_GATES]
        qualification = smoke_verdict(not intolerable and not missing)
    else:
        qualification = "PASS" if not failed and not missing else "FAIL"
    result = {
        "evidence_dir": str(ev),
        "lane": "ffmpeg-production-v1",
        "lane_mode": args.lane_mode,
        "harness_smoke_only": args.smoke,
        "ff_verdict": qualification,
        "smoke_tolerated_failures": tolerated if args.smoke else [],
        "not_applicable_gates": [g["name"] for g in not_applicable],
        "expected_topology": {"devices": expected_devices, "ff_children_dwell": expected_children},
        "gates": gs,
        "metrics": metrics,
    }
    for g in gs:
        print(f"{g['status']:12} {g['name']} {g['note']}")
    if args.smoke:
        print("HARNESS_SMOKE_ONLY 120s/6-cycle toolchain chain check; NOT a qualification rung")
        if tolerated:
            print(f"SMOKE_TOLERATED {','.join(tolerated)} (known short-run diagnostic only)")
    if not_applicable:
        print(f"NOT_APPLICABLE {','.join(g['name'] for g in not_applicable)} "
              f"(below {SLOPE_MIN_WINDOW_S}s slope-validity floor)")
    print(f"FF_VERDICT {qualification} (fail={len(failed)} missing={len(missing)} na={len(not_applicable)})")
    if args.write_json:
        (ev / "ff-summary.json").write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    return 0 if qualification in ("PASS", "SMOKE_PASS_NOT_QUALIFICATION") else 2


if __name__ == "__main__":
    raise SystemExit(main())
