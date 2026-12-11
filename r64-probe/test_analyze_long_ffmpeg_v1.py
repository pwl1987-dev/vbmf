#!/usr/bin/env python3
"""PR-STAB-01-FF v1 analyzer unit tests — synthetic evidence, no hardware.

Mirrors the discipline of test_analyze_long_v3.py: every acceptance gate gets
a red (FAIL) and green (PASS) case; thresholds are exercised exactly as the
analyzer enforces them. Run: python3 r64-probe/test_analyze_long_ffmpeg_v1.py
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


def resp(status: str) -> str:
    return json.dumps({"command_id": "x", "kind": "k", "status": {"status": status}, "detail": ""})


def build_evidence(root: Path, *, cycles=6, target=7200, children=2, devices=3,
                   rss_leak=False, frames_stall=False, start_ok=True,
                   stop_ok=True, released_clean=True, protected_ok=True,
                   residue_ok=True, driver_postrun_ok=True, latency_ok=True,
                   events_ok=True, sidecar_ok=True, identity_ok=True,
                   sidecar_span=None, sidecar_state=None, replay_ok=True,
                   topo=None) -> Path:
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
            rss = rss_base + (c % 2) * 600 - (c % 3) * 200  # bounded oscillation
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

    lat_lines = []
    for i in range(10):
        if latency_ok:
            lat_lines.append(f"12:00:{i:02d} health 200 0.002s")
            lat_lines.append(f"12:00:{i:02d} runtime.rpc 200 0.003s")
        else:
            lat_lines.append(f"12:00:{i:02d} health 500 0.002s")
    (ev / "latencies.txt").write_text("\n".join(lat_lines) + "\n")

    (ev / "events.txt").write_text(
        "t=12:00:00 total=3 critical=0 kinds={}\n" if events_ok
        else "t=12:00:00 total=3 critical=True kinds={}\n")

    header = [
        "date=2026-12-11T00:00:00+08:00", f"mode=rung", f"source_commit={SRC}",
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

    srows = []
    n_side = 6
    side_step = max(5, sidecar_span // (n_side - 1))
    states = sidecar_state or (["Capturing"] * n_side)
    for i in range(n_side):
        srows.append({
            "ts": str(2_000_000 + i * side_step),
            "rss_kb": "100000", "rssanon_kb": "80000", "vmdata_kb": "90000",
            "fd": "44", "threads": "12", "socket_fds": "20",
            "health_status": "200", "health_latency_ms": "1.0",
            "state": states[i % len(states)],
            "devices": str(devices), "active_pipelines": "2",
            "dropped": "0", "clock_lost": "0",
            "runtime_status": "200", "runtime_latency_ms": "1.5",
            "sessions_total": "1", "sessions_active": "1", "inputs_active": "2",
            "ff_children": "2", "ff_frames_total": str(300 * (i + 1)),
        })
    with (ev / "ff-observations.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(srows[0].keys()))
        w.writeheader()
        w.writerows(srows)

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

    topo_path = root / "topology.json"
    topo_path.write_text(json.dumps(topo if topo is not None else TOPO))
    return ev


def run_analyzer(ev: Path, topo: Path, *, target=7200, cycles=6, replay=5,
                 smoke=False, min_span=None) -> tuple[int, dict, str]:
    if min_span is None:
        min_span = target
    out = ev / "ff-summary.json"
    cmd = [sys.executable, str(ANALYZER), str(ev),
           "--target-seconds", str(target), "--expected-cycles", str(cycles),
           "--replay-every", str(replay),
           "--expected-topology-json", str(topo), "--write-json"]
    if min_span is not None:
        cmd += ["--min-span-seconds", str(min_span)]
    if smoke:
        cmd.append("--smoke")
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

    def t_all_green_qualification():
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            ev = build_evidence(root, target=7200, sidecar_span=7200)
            rc, summary, out = run_analyzer(ev, root / "topology.json",
                                            target=7200, cycles=6, min_span=7200)
            expect_pass("all-green")(rc, summary, out)
            assert gate(summary, "ff3_wallclock_duration")["status"] == "PASS"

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

    print(f"\n{len(failures)} failure(s)" if failures else "\nALL PASS")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
