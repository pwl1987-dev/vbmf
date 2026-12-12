#!/usr/bin/env python3
"""PR-STAB-01-FF v1 analyzer unit tests — synthetic evidence, no hardware.

Mirrors the discipline of test_analyze_long_v3.py: every acceptance gate gets
a red (FAIL) and green (PASS) case; thresholds are exercised exactly as the
analyzer enforces them. Run: python3 r64-probe/test_analyze_long_ffmpeg_v1.py

W2-BMD-01 v1.1: adds the continuous-lane builder (build_cont_evidence) and
counterexamples for the ff4 subprocess-resource layer and ff5 continuity
layer (sustained-media). Churn-lane cases and thresholds are unchanged.
"""
from __future__ import annotations

import csv
import json
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).parent
ANALYZER = HERE / "analyze-long-ffmpeg-v1.py"

BIN_SHA = "e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b"
MAN_SHA = "a1fc31a4" + "0" * 56  # any stable string; consistency is what matters
SRC = "fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac"
TOPO = {"devices": 3, "ff_children_dwell": 2, "active_pipelines": 2, "inputs": 2}
SESSION_UUID = "5c0f0e4e-1111-2222-3333-444455556666"


def resp(status: str) -> str:
    return json.dumps({"command_id": "x", "kind": "k", "status": {"status": status}, "detail": ""})


def bounded_oscillation(i: int, base: int) -> int:
    # Zero-mean alternating jitter: bounded (non-monotonic) at any sampling
    # cadence, so green fixtures do not produce slope artifacts on short
    # synthetic windows while real leaks (knobs) still fail on top of it.
    return base + ((i % 2) * 2 - 1) * 150


def write_children_csv(ev: Path, ts_list: list[int], *, children: int = 2,
                       child_rss_leak: bool = False, zombie: bool = False,
                       identity_break: bool = False, pid_reuse: bool = False) -> None:
    """ff-children.csv: identity = (pid, start_time). Green shape: one
    identity per child spanning every sample, bounded oscillating RSS."""
    rows = []
    for c in range(children):
        pid, start_time = str(300 + c), str(777 + c)
        for i, ts in enumerate(ts_list):
            if identity_break and c == 1 and i >= len(ts_list) // 2:
                if i == len(ts_list) // 2 and pid_reuse:
                    # same pid reincarnated with a NEW start_time → distinct
                    # identity; must NOT be merged with the dead one
                    rows.append({"ts": str(ts), "pid": pid, "start_time": str(99999),
                                 "state": "R",
                                 "rss_kb": str(bounded_oscillation(i, 80_000)),
                                 "fd": "25"})
                continue
            rss = bounded_oscillation(i, 80_000)
            if child_rss_leak:
                rss = 80_000 + i * 9_000  # +9MB per sample ⇒ ≈1.08GB over 6 samples
            state = "Z" if (zombie and c == 1 and i >= len(ts_list) - 2) else "R"
            rows.append({"ts": str(ts), "pid": pid, "start_time": start_time,
                         "state": state, "rss_kb": str(rss), "fd": "25"})
    rows.sort(key=lambda r: (int(r["ts"]), r["pid"]))
    with (ev / "ff-children.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["ts", "pid", "start_time", "state", "rss_kb", "fd"])
        w.writeheader()
        w.writerows(rows)


def write_postrun(ev: Path, *, protected_ok=True, residue_ok=True, driver_postrun_ok=True) -> None:
    (ev / "ff-postrun.json").write_text(json.dumps({
        "stop_marker_seen": True,
        "runtime_process_absent": residue_ok,
        "listeners": {"8080": not residue_ok, "50051": False},
        "ffmpeg_processes_final": [] if residue_ok else [{"pid": "9"}],
        "protected_pid": 123,
        "protected_alive_after": protected_ok,
        "protected_cmdline_before": "gst-launch decklinkvideosink device-number=2",
        "protected_cmdline_after": ("gst-launch decklinkvideosink device-number=2"
                                    if protected_ok else "gone"),
        "protected_unchanged": protected_ok,
    }) + "\n")
    (ev / "ff-postrun-driver.json").write_text(json.dumps({
        "runtime_process_absent": driver_postrun_ok,
        "ffmpeg_processes_final": [] if driver_postrun_ok else [{"pid": "9"}],
        "protected_unchanged": driver_postrun_ok and protected_ok,
    }) + "\n")


def write_identity(ev: Path, *, identity_ok=True) -> None:
    header = [
        "date=2026-12-11T00:00:00+08:00", "mode=rung", f"source_commit={SRC}",
        "bin_path=/opt/vbmf/x/bin/media-agent", f"bin_sha256={BIN_SHA}",
        "manifest_path=/etc/vbmf/device-binding.json", f"manifest_sha256={MAN_SHA}",
    ]
    ident = {
        "source_commit": SRC,
        # 红样例破坏 header 钉扎: binary_sha256 不再出现在 header.txt
        "binary_sha256": BIN_SHA if identity_ok else "deadbeef" + "0" * 56,
        "manifest_sha256": MAN_SHA,
    }
    (ev / "header.txt").write_text("\n".join(header) + "\n")
    (ev / "ff-identity.json").write_text(json.dumps(ident) + "\n")


def write_sidecar(ev: Path, ts_list: list[int], *, devices=3, sidecar_ok=True,
                  sidecar_state=None, children=2, tree_leak=False,
                  protected_midrun_lost=False, runtime_exit=False,
                  children_series=None, sessions_active_series=None) -> None:
    srows = []
    states = sidecar_state or (["Capturing"] * len(ts_list))
    for i, ts in enumerate(ts_list):
        ok = sidecar_ok and not (runtime_exit and i >= len(ts_list) // 2)
        kids = children_series[i] if children_series is not None else children
        sact = sessions_active_series[i] if sessions_active_series is not None else 1
        srows.append({
            "ts": str(ts),
            "rss_kb": str(bounded_oscillation(i, 100_000)),
            "rssanon_kb": "80000", "vmdata_kb": "90000",
            "fd": "44", "threads": "12", "socket_fds": "20",
            "health_status": "200" if ok else "0", "health_latency_ms": "1.0",
            "state": states[i % len(states)],
            "devices": str(devices), "active_pipelines": "2",
            "dropped": "0", "clock_lost": "0",
            "runtime_status": "200" if ok else "0", "runtime_latency_ms": "1.5",
            "sessions_total": "1", "sessions_active": str(sact), "inputs_active": "2",
            "ff_children": str(kids),
            "ff_tree_rss_kb": str(260_000 + i * 40_000 if tree_leak
                                  else bounded_oscillation(i, 260_000)),
            "ff_frames_total": str(300 * (i + 1)),
            "protected_alive": "False" if (protected_midrun_lost and i >= 3) else "True",
        })
    with (ev / "ff-observations.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(srows[0].keys()))
        w.writeheader()
        w.writerows(srows)


def write_latencies(ev: Path, *, latency_ok=True) -> None:
    lat_lines = []
    for i in range(10):
        if latency_ok:
            lat_lines.append(f"12:00:{i:02d} health 200 0.002s")
            lat_lines.append(f"12:00:{i:02d} runtime.rpc 200 0.003s")
        else:
            lat_lines.append(f"12:00:{i:02d} health 500 0.002s")
    (ev / "latencies.txt").write_text("\n".join(lat_lines) + "\n")


def build_evidence(root: Path, *, cycles=6, target=7200, children=2, devices=3,
                   rss_leak=False, frames_stall=False, start_ok=True,
                   stop_ok=True, released_clean=True, protected_ok=True,
                   residue_ok=True, driver_postrun_ok=True, latency_ok=True,
                   events_ok=True, sidecar_ok=True, identity_ok=True,
                   sidecar_span=None, sidecar_state=None, replay_ok=True,
                   topo=None, child_rss_leak=False, zombie=False,
                   identity_break=False, pid_reuse=False, tree_leak=False,
                   protected_midrun_lost=False) -> Path:
    if sidecar_span is None:
        sidecar_span = target
    ev = root / "ev"
    ev.mkdir(parents=True)
    step = max(25, target // (cycles - 1) + 1)

    rows = []
    rss_base = 100_000
    for c in range(1, cycles + 1):
        if rss_leak:
            # 早期泄漏签名: 严格单调递增(每步+5kB)。mono 子句抓它; 斜率量级
            # (25s 间距≈0.72MB/h, 1500s 间距≈0.01MB/h)低于 plateau 门 ⇒ 该样例
            # 隔离的是 ff2_rss_bounded 的 mono 子句, 与 v3 smoke 容忍语义一致。
            rss = rss_base + (c - 1) * 5
        else:
            rss = bounded_oscillation(c, rss_base)
        frames_end = 0 if frames_stall else 250 * c
        frames_start = 0 if frames_stall else 250 * (c - 1)
        rows.append({
            "cycle": str(c),
            "ts": str(1_000_000 + (c - 1) * step),
            "rss_kb": str(rss),
            "fd": "42",
            "threads": "12",
            "dropped": "0",
            "clock_lost": "0",
            "ff_children_dwell": str(children),
            "frames_v_start": str(frames_start),
            "frames_v_end": str(frames_end),
            "sessions_active_end": "0" if released_clean else "1",
            "phase_end": "released" if released_clean else "stopping",
            "resource_ok": "1" if released_clean else "0",
        })
    with (ev / "samples.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)

    starts = [resp("executed" if start_ok else "rejected") for _ in range(cycles)]
    (ev / "start-responses.jsonl").write_text("\n".join(starts) + "\n")
    stops = [resp("executed" if stop_ok else "rejected") for _ in range(cycles)]
    (ev / "stop-responses.jsonl").write_text("\n".join(stops) + "\n")

    n_replays = cycles // 5
    replays = ["cycle=5 " + resp("replayed" if replay_ok else "executed")
               for _ in range(n_replays)]
    (ev / "replays.jsonl").write_text("\n".join(replays) + ("\n" if replays else ""))

    write_latencies(ev, latency_ok=latency_ok)

    (ev / "events.txt").write_text(
        "t=12:00:00 total=3 critical=0 kinds={}\n" if events_ok
        else "t=12:00:00 total=3 critical=True kinds={}\n")

    write_identity(ev, identity_ok=identity_ok)

    n_side = 6
    side_step = max(5, sidecar_span // (n_side - 1))
    ts_list = [2_000_000 + i * side_step for i in range(n_side)]
    write_sidecar(ev, ts_list, devices=devices, sidecar_ok=sidecar_ok,
                  sidecar_state=sidecar_state, children=children,
                  tree_leak=tree_leak, protected_midrun_lost=protected_midrun_lost)
    write_children_csv(ev, ts_list, children=children,
                       child_rss_leak=child_rss_leak, zombie=zombie,
                       identity_break=identity_break, pid_reuse=pid_reuse)
    write_postrun(ev, protected_ok=protected_ok, residue_ok=residue_ok,
                  driver_postrun_ok=driver_postrun_ok)

    topo_path = root / "topology.json"
    topo_path.write_text(json.dumps(topo if topo is not None else TOPO))
    return ev


def build_cont_evidence(root: Path, *, target=7200, dwell=28, children=2,
                        devices=3, agent_leak=False, frames_stall=False,
                        sampling_gap=False, runtime_exit=False,
                        session_uuid_change=False, phase_break=False,
                        cont_events=None, sidecar_span=None,
                        child_rss_leak=False, zombie=False, identity_break=False,
                        pid_reuse=False, tree_leak=False,
                        protected_midrun_lost=False, protected_ok=True,
                        residue_ok=True, driver_postrun_ok=True, latency_ok=True,
                        events_ok=True, sidecar_ok=True, identity_ok=True,
                        sidecar_state=None, children_rampup=False,
                        children_drop_at=None, teardown_tail=False) -> Path:
    """Continuous-lane evidence: ONE session held for the whole rung."""
    if sidecar_span is None:
        sidecar_span = target
    ev = root / "ev"
    ev.mkdir(parents=True)

    n = max(2, -(-target // dwell))  # ceil
    rows = []
    for k in range(1, n + 1):
        if runtime_exit and k > n // 3:
            break  # runtime died mid-rung: driver stops writing media rows
        uuid_now = SESSION_UUID
        if session_uuid_change and k > n // 2:
            uuid_now = "aaaaBBBB-cccc-dddd-eeee-ffff00001111"
        phase_now = "other" if (phase_break and k == n) else "running"
        frames_start = 0 if frames_stall else 300 * (k - 1)
        frames_end = 0 if frames_stall else 300 * k
        rss = (100_000 + k * 5) if agent_leak else bounded_oscillation(k, 100_000)
        rows.append({
            "interval": str(k),
            "ts": str(1_000_000 + k * dwell + (200 if (sampling_gap and k == n // 2) else 0)),
            "rss_kb": str(rss),
            "fd": "42",
            "threads": "12",
            "dropped": "0",
            "clock_lost": "0",
            "ff_children_dwell": str(children),
            "frames_v_start": str(frames_start),
            "frames_v_end": str(frames_end),
            "session_uuid": uuid_now,
            "phase": phase_now,
        })
    with (ev / "samples.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)

    write_latencies(ev, latency_ok=latency_ok)
    (ev / "events.txt").write_text(
        "t=12:00:00 total=3 critical=0 kinds={}\n" if events_ok
        else "t=12:00:00 total=3 critical=True kinds={}\n")
    write_identity(ev, identity_ok=identity_ok)

    (ev / "continuity-events.jsonl").write_text("".join(
        json.dumps({"ts": 1_000_000, "event": e, "detail": "synthetic"}) + "\n"
        for e in (cont_events or [])))

    # ≥24 samples so the analyzer's rolling-mean(10) smoothing is fully
    # warmed before the terminal half (green fixtures must not fail on
    # short-window smoothing artifacts; red knobs still dominate).
    n_side = 24
    side_step = max(5, sidecar_span // (n_side - 1))
    ts_list = [2_000_000 + i * side_step for i in range(n_side)]
    if runtime_exit:
        ts_list = ts_list[: n_side // 2]  # sidecar series also ends early
    kids_series = None
    sess_series = None
    if children_rampup or children_drop_at is not None or teardown_tail:
        # children/sessions knobs live on the OBSERVATION window
        # (ff_children / sessions_active columns) — what the ff4 soak gates
        # read. teardown_tail models measured reality: boot rows and the
        # post-stop row have sessions_active=0, 0 children, Ready state.
        if teardown_tail:
            sess_series = [1] * len(ts_list)
            kids_series = [children] * len(ts_list)
            if len(sess_series) >= 3:
                for i in (0, 1, len(sess_series) - 1):
                    sess_series[i] = 0
                    kids_series[i] = 0
        else:
            kids_series = [children] * len(ts_list)
            if children_rampup and kids_series:
                kids_series[0] = 0  # sample before ffmpeg children spawn (bring-up)
            if children_drop_at is not None:
                kids_series[children_drop_at] = 0  # mid-soak vanishing: must FAIL
    write_sidecar(ev, ts_list, devices=devices, sidecar_ok=sidecar_ok,
                  sidecar_state=sidecar_state, children=children,
                  tree_leak=tree_leak, protected_midrun_lost=protected_midrun_lost,
                  runtime_exit=runtime_exit, children_series=kids_series,
                  sessions_active_series=sess_series)
    write_children_csv(ev, ts_list, children=children,
                       child_rss_leak=child_rss_leak, zombie=zombie,
                       identity_break=identity_break, pid_reuse=pid_reuse)
    write_postrun(ev, protected_ok=protected_ok, residue_ok=residue_ok,
                  driver_postrun_ok=driver_postrun_ok)

    topo_path = root / "topology.json"
    topo_path.write_text(json.dumps(TOPO))
    return ev


def run_analyzer(ev: Path, topo: Path, *, target=7200, cycles=6, replay=5,
                 smoke=False, min_span=None, lane_mode=None,
                 dwell=None) -> tuple[int, dict, str]:
    cmd = [sys.executable, str(ANALYZER), str(ev),
           "--expected-topology-json", str(topo), "--write-json"]
    if lane_mode == "continuous":
        cmd += ["--lane-mode", "continuous", "--target-seconds", str(target)]
        if dwell is not None:
            cmd += ["--dwell-seconds", str(dwell)]
    else:
        cmd += ["--target-seconds", str(target), "--expected-cycles", str(cycles),
                "--replay-every", str(replay)]
    if min_span is not None:
        cmd += ["--min-span-seconds", str(min_span)]
    if smoke:
        cmd.append("--smoke")
    out = ev / "ff-summary.json"
    p = subprocess.run(cmd, capture_output=True, text=True)
    summary = {}
    if out.exists():
        summary = json.loads(out.read_text())
    return p.returncode, summary, p.stderr + p.stdout


def gate(summary: dict, name: str) -> dict:
    for g in summary["gates"]:
        if g["name"] == name:
            return g
    raise AssertionError(f"gate {name} not in summary")


def expect_pass(name: str):
    def check(rc, summary, _out):
        assert rc == 0, f"{name}: rc={rc}\n{_out}"
        assert summary["ff_verdict"] == "PASS", f"{name}: {summary['ff_verdict']}\n{_out}"
    return check


def main() -> int:
    failures: list[str] = []

    def case(name: str, fn):
        try:
            fn()
            print(f"PASS {name}")
        except AssertionError as e:
            failures.append(name)
            print(f"FAIL {name}: {e}")
        except Exception as e:  # noqa: BLE001
            failures.append(name)
            print(f"FAIL {name}: unexpected {type(e).__name__}: {e}")

    # ── churn lane (v1, unchanged criteria + new ff4 layer) ──

    def t_all_green_qualification():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=7200, sidecar_span=7200)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, cycles=6, min_span=7200)
            expect_pass("all-green")(rc, summary, out)
            assert gate(summary, "ff3_wallclock_duration")["status"] == "PASS"
            assert gate(summary, "ff4_tree_rss_terminal_plateau")["status"] == "PASS"
            assert gate(summary, "ff4_child_series_present")["status"] == "PASS"

    def t_rss_leak_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, rss_leak=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff2_rss_bounded")["status"] == "FAIL"
            assert summary["ff_verdict"] == "FAIL"

    def t_frames_stall_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, frames_stall=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_frames_advance_per_cycle")["status"] == "FAIL"

    def t_start_rejected_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, start_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_start_all_executed")["status"] == "FAIL"

    def t_stop_rejected_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, stop_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_stop_all_executed")["status"] == "FAIL"

    def t_not_released_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, released_clean=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_cycles_released_clean")["status"] == "FAIL"

    def t_children_mismatch_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, children=1)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_children_bounded")["status"] == "FAIL"

    def t_replay_wrong_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, replay_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_replay_exact")["status"] == "FAIL"

    def t_latency_violation_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, latency_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_dual_face_latency")["status"] == "FAIL"

    def t_events_critical_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, events_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff2_events_no_critical")["status"] == "FAIL"

    def t_sidecar_state_invalid_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, sidecar_state=["Degraded"])
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_sidecar_state_valid")["status"] == "FAIL"

    def t_sidecar_devices_mismatch_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, devices=2)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_sidecar_invariants")["status"] == "FAIL"

    def t_sidecar_coverage_short_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=7200, sidecar_span=300)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, cycles=6, min_span=7200)
            assert rc == 2
            assert gate(summary, "ff3_sidecar_coverage")["status"] == "FAIL"

    def t_protected_changed_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, protected_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_protected_device_unchanged")["status"] == "FAIL"

    def t_residue_leak_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, residue_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_teardown_residue")["status"] == "FAIL"

    def t_driver_postrun_mismatch_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, driver_postrun_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_driver_postrun_crosscheck")["status"] == "FAIL"

    def t_identity_mismatch_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, identity_ok=False)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff3_identity_pinned")["status"] == "FAIL"

    def t_smoke_rss_only_tolerated():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=120, sidecar_span=130, rss_leak=True)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=120, cycles=6, smoke=True)
            assert rc == 0, f"smoke rss tolerance failed rc={rc}\n{out}"
            assert summary["ff_verdict"] == "SMOKE_PASS_NOT_QUALIFICATION"
            assert summary["smoke_tolerated_failures"] == ["ff2_rss_bounded"]

    def t_smoke_other_failure_not_tolerated():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=120, sidecar_span=130,
                                rss_leak=True, frames_stall=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=120, cycles=6, smoke=True)
            assert rc == 2
            assert summary["ff_verdict"] == "SMOKE_FAIL"

    def t_smoke_params_enforced():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root)
            # qualification params (120/6/5) without --smoke must error
            rc, _s, out = run_analyzer(ev, root / "topology.json",
                                       target=120, cycles=6, replay=5)
            assert rc == 2, "qualification run with smoke profile must be refused"
            assert "smoke" in out.lower()
            # --smoke with non-fixed profile must error
            rc, _s, out = run_analyzer(ev, root / "topology.json",
                                       target=7200, cycles=6, min_span=7200,
                                       smoke=True)
            assert rc == 2, "--smoke with non-fixed profile must be refused"

    def t_missing_topology_key_errors():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root)
            bad = root / "bad-topology.json"
            bad.write_text(json.dumps({"devices": 3}))
            rc, _s, out = run_analyzer(ev, bad)
            assert rc == 2, "topology pin without ff_children_dwell must error"

    def t_wallclock_short_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=7200, sidecar_span=7200)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, cycles=6, min_span=7200)
            # rows span = 5*1501 = 7505 >= 7200 → PASS; shrink: rebuild with tiny span
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=7200, sidecar_span=7200)
            # overwrite samples.csv with short span
            import csv as _csv
            rows = list(_csv.DictReader((ev / "samples.csv").open()))
            for i, r in enumerate(rows):
                r["ts"] = str(1_000_000 + i * 25)
            with (ev / "samples.csv").open("w", newline="") as f:
                w = _csv.DictWriter(f, fieldnames=list(rows[0].keys()))
                w.writeheader()
                w.writerows(rows)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, cycles=6, min_span=7200)
            assert rc == 2
            assert gate(summary, "ff3_wallclock_duration")["status"] == "FAIL"

    def t_churn_child_zombie_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, zombie=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff4_no_zombie_accumulation")["status"] == "FAIL"

    def t_churn_child_pid_reuse_not_merged():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # same pid, new start_time mid-series → distinct identities; churn
            # verdict stays PASS (short-lived identities are counted, not merged)
            ev = build_evidence(root, identity_break=True, pid_reuse=True)
            rc, summary, out = run_analyzer(ev, root / "topology.json")
            expect_pass("churn pid-reuse")(rc, summary, out)
            g = gate(summary, "ff4_child_rss_bounded")["note"]
            assert "short_lived_identities=2" in g, f"identity not split: {g}\n{out}"

    def t_churn_tree_leak_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, tree_leak=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json")
            assert rc == 2
            assert gate(summary, "ff4_tree_rss_terminal_plateau")["status"] == "FAIL"

    # ── continuous lane (v1.1: sustained media, ff5) ──

    def t_cont_all_green_qualification():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, lane_mode="continuous")
            expect_pass("cont all-green")(rc, summary, out)
            assert summary["lane_mode"] == "continuous"
            for g in ("ff5_single_session_identity", "ff5_phase_continuous_running",
                      "ff5_frames_advance_per_interval", "ff5_interval_continuity",
                      "ff5_no_unplanned_restart", "ff4_child_identity_continuity",
                      "ff4_children_count_constant", "ff4_protected_alive_continuous"):
                assert gate(summary, g)["status"] == "PASS", f"{g}\n{out}"

    def t_cont_child_rss_growth_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, child_rss_leak=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff4_child_rss_bounded")["status"] == "FAIL"

    def t_cont_media_process_rebuild_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # FFmpeg child respawned mid-rung (old identity ends, new appears)
            ev = build_cont_evidence(root, target=7200, identity_break=True,
                                     cont_events=["children_count_changed"])
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff4_child_identity_continuity")["status"] == "FAIL"
            assert gate(summary, "ff5_no_unplanned_restart")["status"] == "FAIL"

    def t_cont_fake_alive_frames_stall_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # health faces 200 but frame counters frozen (fake-alive / PTS stall
            # proxy: the lane's frame counter is the media-advancement signal)
            ev = build_cont_evidence(root, target=7200, frames_stall=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff5_frames_advance_per_interval")["status"] == "FAIL"

    def t_cont_sampling_gap_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, sampling_gap=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff5_interval_continuity")["status"] == "FAIL"

    def t_cont_runtime_exit_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, runtime_exit=True,
                                     cont_events=["runtime_absent"])
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff5_no_unplanned_restart")["status"] == "FAIL"
            assert gate(summary, "ff3_sidecar_coverage")["status"] == "FAIL"

    def t_cont_pid_reuse_identity_split_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # same pid reincarnated with new start_time must be detected as a
            # NEW identity (never merged into the dead one's series)
            ev = build_cont_evidence(root, target=7200, identity_break=True,
                                     pid_reuse=True)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, lane_mode="continuous")
            assert rc == 2
            g = gate(summary, "ff4_child_identity_continuity")
            assert g["status"] == "FAIL", f"\n{out}"
            assert "identities=3" in g["note"], f"identity not split: {g['note']}\n{out}"

    def t_cont_zombie_not_reaped_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, zombie=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff4_no_zombie_accumulation")["status"] == "FAIL"

    def t_cont_tree_leak_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, tree_leak=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff4_tree_rss_terminal_plateau")["status"] == "FAIL"

    def t_cont_agent_leak_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, agent_leak=True)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff2_rss_bounded")["status"] == "FAIL"

    def t_cont_insufficient_duration_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # media rows span ≈ 3000s but the rung claims 7200s
            ev = build_cont_evidence(root, target=7200, sidecar_span=7200)
            import csv as _csv
            rows = list(_csv.DictReader((ev / "samples.csv").open()))
            rows = rows[: len(rows) // 2]
            with (ev / "samples.csv").open("w", newline="") as f:
                w = _csv.DictWriter(f, fieldnames=list(rows[0].keys()))
                w.writeheader()
                w.writerows(rows)
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff3_wallclock_duration")["status"] == "FAIL"

    def t_cont_protected_midrun_lost_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, protected_midrun_lost=True,
                                     cont_events=["protected_output_lost"])
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff4_protected_alive_continuous")["status"] == "FAIL"

    def t_cont_session_uuid_change_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # 故障恢复后状态不一致: agent 换了 session 继续播 ⇒ 身份不连续
            ev = build_cont_evidence(root, target=7200, session_uuid_change=True,
                                     cont_events=["session_identity_changed"])
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff5_single_session_identity")["status"] == "FAIL"
            assert gate(summary, "ff5_no_unplanned_restart")["status"] == "FAIL"

    def t_cont_phase_break_fails():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, phase_break=True,
                                     cont_events=["phase_not_running"])
            rc, summary, _ = run_analyzer(ev, root / "topology.json",
                                          target=7200, lane_mode="continuous")
            assert rc == 2
            assert gate(summary, "ff5_phase_continuous_running")["status"] == "FAIL"

    def t_cont_smoke_profile_rules():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=120)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=120, lane_mode="continuous",
                                            smoke=True)
            assert rc == 0, f"cont-smoke all-green must SMOKE_PASS rc={rc}\n{out}"
            assert summary["ff_verdict"] == "SMOKE_PASS_NOT_QUALIFICATION"
            # --smoke with a non-fixed target must error
            rc, _s, out = run_analyzer(ev, root / "topology.json",
                                       target=300, lane_mode="continuous", smoke=True)
            assert rc == 2, "cont --smoke with non-fixed target must be refused"
            # qualification params rejected in continuous mode
            rc, _s, out = run_analyzer(ev, root / "topology.json", target=7200,
                                       cycles=6, lane_mode="continuous")
            assert rc == 2, "continuous mode must reject --expected-cycles"
            # short continuous qualification refused
            rc, _s, out = run_analyzer(ev, root / "topology.json",
                                       target=300, lane_mode="continuous")
            assert rc == 2, "continuous qualification rungs start at 7200s"

    def t_slope_gates_na_below_floor():
        # 120s churn smoke: slope gates are NOT_APPLICABLE (below the
        # 1800s slope-validity floor), never silently PASSing.
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=120, sidecar_span=130)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=120, cycles=6, smoke=True)
            assert rc == 0, f"na smoke rc={rc}\n{out}"
            assert gate(summary, "ff3_rss_terminal_plateau")["status"] == "NOT_APPLICABLE"
            assert gate(summary, "ff4_tree_rss_terminal_plateau")["status"] == "NOT_APPLICABLE"
            assert summary["not_applicable_gates"] == ["ff3_rss_terminal_plateau",
                                                       "ff4_tree_rss_terminal_plateau"]
            assert summary["ff_verdict"] == "SMOKE_PASS_NOT_QUALIFICATION"

    def t_slope_gates_evaluate_on_qualification_span():
        # 2h-span green churn fixture: slope gates must actually EVALUATE
        # (qualification windows are never below the floor).
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, cycles=10, target=7200, sidecar_span=7200)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, cycles=10)
            assert rc == 0, f"qualification span rc={rc}\n{out}"
            assert gate(summary, "ff3_rss_terminal_plateau")["status"] == "PASS"
            assert gate(summary, "ff4_tree_rss_terminal_plateau")["status"] == "PASS"
            assert summary["not_applicable_gates"] == []

    def t_cont_children_rampup_green():
        # First soak sample may precede child spawn (count 0→pin once at
        # bring-up); evaluation starts at the first sample == pin.
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, children_rampup=True)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, lane_mode="continuous")
            assert rc == 0, f"rampup green rc={rc}\n{out}"
            g = gate(summary, "ff4_children_count_constant")
            assert g["status"] == "PASS", g
            assert "bringup_trimmed_samples=1" in g["note"]

    def t_cont_children_vanish_midsoak_fails():
        # Children vanishing mid-soak must FAIL even after bring-up trim.
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, children_drop_at=12)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, lane_mode="continuous")
            assert rc == 2, f"mid-soak vanish must fail rc={rc}\n{out}"
            assert gate(summary, "ff4_children_count_constant")["status"] == "FAIL"
            assert summary["ff_verdict"] == "FAIL"

    def t_cont_teardown_tail_trim_green():
        # Measured cont-smoke shape: boot rows + post-stop row have
        # sessions_active=0 with 0 children — lifecycle facts outside the
        # soak window; soak gates must trim them and PASS.
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_cont_evidence(root, target=7200, teardown_tail=True)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, lane_mode="continuous")
            assert rc == 0, f"teardown-tail green rc={rc}\n{out}"
            assert gate(summary, "ff4_children_count_constant")["status"] == "PASS"
            assert gate(summary, "ff4_child_identity_continuity")["status"] == "PASS"
            assert "soak_rows=" in gate(summary, "ff4_children_count_constant")["note"]

    case("all_green_qualification", t_all_green_qualification)
    case("rss_leak_fails", t_rss_leak_fails)
    case("frames_stall_fails", t_frames_stall_fails)
    case("start_rejected_fails", t_start_rejected_fails)
    case("stop_rejected_fails", t_stop_rejected_fails)
    case("not_released_fails", t_not_released_fails)
    case("children_mismatch_fails", t_children_mismatch_fails)
    case("replay_wrong_fails", t_replay_wrong_fails)
    case("latency_violation_fails", t_latency_violation_fails)
    case("events_critical_fails", t_events_critical_fails)
    case("sidecar_state_invalid_fails", t_sidecar_state_invalid_fails)
    case("sidecar_devices_mismatch_fails", t_sidecar_devices_mismatch_fails)
    case("sidecar_coverage_short_fails", t_sidecar_coverage_short_fails)
    case("protected_changed_fails", t_protected_changed_fails)
    case("residue_leak_fails", t_residue_leak_fails)
    case("driver_postrun_mismatch_fails", t_driver_postrun_mismatch_fails)
    case("identity_mismatch_fails", t_identity_mismatch_fails)
    case("smoke_rss_only_tolerated", t_smoke_rss_only_tolerated)
    case("smoke_other_failure_not_tolerated", t_smoke_other_failure_not_tolerated)
    case("smoke_params_enforced", t_smoke_params_enforced)
    case("missing_topology_key_errors", t_missing_topology_key_errors)
    case("wallclock_short_fails", t_wallclock_short_fails)
    case("churn_child_zombie_fails", t_churn_child_zombie_fails)
    case("churn_child_pid_reuse_not_merged", t_churn_child_pid_reuse_not_merged)
    case("churn_tree_leak_fails", t_churn_tree_leak_fails)
    case("cont_all_green_qualification", t_cont_all_green_qualification)
    case("cont_child_rss_growth_fails", t_cont_child_rss_growth_fails)
    case("cont_media_process_rebuild_fails", t_cont_media_process_rebuild_fails)
    case("cont_fake_alive_frames_stall_fails", t_cont_fake_alive_frames_stall_fails)
    case("cont_sampling_gap_fails", t_cont_sampling_gap_fails)
    case("cont_runtime_exit_fails", t_cont_runtime_exit_fails)
    case("cont_pid_reuse_identity_split_fails", t_cont_pid_reuse_identity_split_fails)
    case("cont_zombie_not_reaped_fails", t_cont_zombie_not_reaped_fails)
    case("cont_tree_leak_fails", t_cont_tree_leak_fails)
    case("cont_agent_leak_fails", t_cont_agent_leak_fails)
    case("cont_insufficient_duration_fails", t_cont_insufficient_duration_fails)
    case("cont_protected_midrun_lost_fails", t_cont_protected_midrun_lost_fails)
    case("cont_session_uuid_change_fails", t_cont_session_uuid_change_fails)
    case("cont_phase_break_fails", t_cont_phase_break_fails)
    case("cont_smoke_profile_rules", t_cont_smoke_profile_rules)
    case("slope_gates_na_below_floor", t_slope_gates_na_below_floor)
    case("slope_gates_evaluate_on_qualification_span", t_slope_gates_evaluate_on_qualification_span)
    case("cont_children_rampup_green", t_cont_children_rampup_green)
    case("cont_children_vanish_midsoak_fails", t_cont_children_vanish_midsoak_fails)
    case("cont_teardown_tail_trim_green", t_cont_teardown_tail_trim_green)

    print(f"\n{len(failures)} failure(s)" if failures else "\nALL PASS")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
