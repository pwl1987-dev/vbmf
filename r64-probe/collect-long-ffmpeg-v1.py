#!/usr/bin/env python3
"""PR-STAB-01-FF v1 read-only sidecar collector (FFmpeg production lane).

Counterpart of the byte-frozen collect-long-v3.py. Sampling semantics are
kept identical (30s cadence, stop-marker-bounded active window, no -1
sentinels, postrun residue with protected-device before/after) with the
lane-required differences:

- runtime facts come from the production internal control face
  (JSON-RPC POST http://127.0.0.1:<rpc-bind>/internal/v1/agent runtime.query);
  the diagnostic HTTP /api/v1/runtime surface is 503 in production mode;
- health stays on HTTP http://127.0.0.1:8080/health (pipelines[] carries
  per-handle FFmpeg frame counters; ff_frames_total sums them);
- ff_children counts direct ffmpeg children of the runtime pid;
- W2-BMD-01 v1.1 additions (thresholds live in the analyzer, not here):
  * ff-children.csv — per-sample per-child series keyed by the identity
    (pid, start_time): state (Z = zombie), rss_kb, fd count (empty when the
    fd dir is not readable by this user — never a sentinel value);
  * ff_tree_rss_kb — runtime pid RSS plus the RSS of all live ffmpeg
    children (whole media process tree in one column);
  * protected_alive — mid-run liveness of the protected device-2 output
    (postrun before/after continuity was already recorded; this adds the
    during-soak dimension).

Does not command Runtime. Acceptance predicates live in
analyze-long-ffmpeg-v1.py.
"""
from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import sys
import time
import urllib.request

ACTIVE_PHASES = {
    "requested", "provisioning", "binding", "leased",
    "starting", "running", "stopping",
}


def sha256(path: str | None) -> str | None:
    if not path:
        return None
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def proc_status(pid: int) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if ":" not in line:
            continue
        k, v = line.split(":", 1)
        parts = v.strip().split()
        if parts and parts[0].isdigit():
            out[k] = int(parts[0])
    return out


def fd_counts(pid: int) -> tuple[int, int]:
    root = Path(f"/proc/{pid}/fd")
    total = sockets = 0
    for entry in root.iterdir():
        total += 1
        try:
            if os.readlink(entry).startswith("socket:"):
                sockets += 1
        except OSError:
            pass
    return total, sockets


def cmdline(pid: int) -> str | None:
    try:
        return Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode().strip()
    except OSError:
        return None


def all_ffmpeg_processes() -> list[dict[str, str]]:
    out = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            comm = (entry / "comm").read_text().strip()
        except OSError:
            continue
        if comm == "ffmpeg":
            out.append({"pid": entry.name, "cmdline": cmdline(int(entry.name)) or ""})
    return out


PAGE_SIZE = os.sysconf("SC_PAGE_SIZE")


def proc_stat_core(pid: int) -> tuple[str, int, int, int] | None:
    """(state, ppid, starttime, rss_kb) from /proc/<pid>/stat; None if gone.

    stat is world-readable, so child identity/RSS works even when the fd dir
    is not. rss is field 24 (pages) × page size; starttime is field 22 —
    together with the pid it forms the child identity that survives PID reuse.
    """
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        after = stat.rsplit(")", 1)[1].split()
        state = after[0]
        ppid = int(after[1])
        starttime = int(after[19])
        rss_pages = int(after[21])
    except (OSError, IndexError, ValueError):
        return None
    return state, ppid, starttime, rss_pages * PAGE_SIZE // 1024


def ffmpeg_children_detail(parent_pid: int) -> list[dict[str, object]]:
    """Direct ffmpeg children with identity + resource facts (no sentinels)."""
    out: list[dict[str, object]] = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit() or entry.name == str(parent_pid):
            continue
        core = proc_stat_core(int(entry.name))
        if core is None:
            continue
        state, ppid, starttime, rss_kb = core
        try:
            if (entry / "comm").read_text().strip() != "ffmpeg":
                continue
        except OSError:
            continue
        if ppid != parent_pid:
            continue
        try:
            fd = len(list(Path(f"/proc/{entry.name}/fd").iterdir()))
        except OSError:
            fd = None  # not readable by this user: recorded as empty, never -1
        out.append({"pid": entry.name, "start_time": starttime, "state": state,
                    "rss_kb": rss_kb, "fd": fd})
    return out


def listeners() -> dict[str, bool]:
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


def get_json(url: str) -> tuple[int, float, dict]:
    start = time.monotonic()
    try:
        with urllib.request.urlopen(url, timeout=5) as resp:
            body = resp.read()
            status = resp.status
        return status, (time.monotonic() - start) * 1000.0, json.loads(body)
    except Exception:
        return 0, (time.monotonic() - start) * 1000.0, {}


def rpc_runtime(rpc_bind: str) -> tuple[int, float, dict]:
    start = time.monotonic()
    body = json.dumps({"jsonrpc": "2.0", "method": "runtime.query", "id": 2}).encode()
    req = urllib.request.Request(
        f"http://{rpc_bind}/internal/v1/agent", data=body,
        headers={"Content-Type": "application/json"}, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            payload = json.loads(resp.read())
            status = resp.status
        return status, (time.monotonic() - start) * 1000.0, payload.get("result") or {}
    except Exception:
        return 0, (time.monotonic() - start) * 1000.0, {}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--evidence-dir", required=True)
    ap.add_argument("--pid-file", required=True)
    ap.add_argument("--target-seconds", type=int, required=True)
    ap.add_argument("--source-commit", required=True)
    ap.add_argument("--binary-path", required=True)
    ap.add_argument("--manifest-path", required=True)
    ap.add_argument("--driver-path")
    ap.add_argument("--protected-pid", type=int, required=True)
    ap.add_argument("--rpc-bind", default="127.0.0.1:50051")
    ap.add_argument("--interval", type=float, default=30.0)
    ap.add_argument("--stop-marker",
                    help="driver touches this file strictly before killing the runtime; active sampling ends there")
    args = ap.parse_args()

    ev = Path(args.evidence_dir)
    pid_file = Path(args.pid_file)
    stop_marker = Path(args.stop_marker) if args.stop_marker else None
    deadline = time.monotonic() + 180
    while not pid_file.exists() and time.monotonic() < deadline:
        time.sleep(0.25)
    if not pid_file.exists():
        raise SystemExit("pid file did not appear")
    pid = int(pid_file.read_text().strip())
    if not Path(f"/proc/{pid}").exists():
        raise SystemExit(f"runtime pid {pid} is not alive")

    protected_before = cmdline(args.protected_pid)
    identity = {
        "machine_id": os.environ.get("VBMF_MACHINE_ID", ""),
        "source_commit": args.source_commit,
        "binary_path": args.binary_path,
        "binary_sha256": sha256(args.binary_path),
        "manifest_path": args.manifest_path,
        "manifest_sha256": sha256(args.manifest_path),
        "driver_path": args.driver_path,
        "driver_sha256": sha256(args.driver_path),
        "target_seconds": args.target_seconds,
        "rpc_bind": args.rpc_bind,
        "runtime_pid": pid,
        "protected_pid": args.protected_pid,
        "protected_cmdline_before": protected_before,
        "collector_started_epoch": time.time(),
    }
    ev.mkdir(parents=True, exist_ok=True)
    (ev / "ff-identity.json").write_text(json.dumps(identity, indent=2) + "\n")

    fields = [
        "ts", "rss_kb", "rssanon_kb", "vmdata_kb", "fd", "threads", "socket_fds",
        "health_status", "health_latency_ms", "state", "devices", "active_pipelines",
        "dropped", "clock_lost", "runtime_status", "runtime_latency_ms",
        "sessions_total", "sessions_active", "inputs_active",
        "ff_children", "ff_tree_rss_kb", "ff_frames_total", "protected_alive",
    ]
    out = ev / "ff-observations.csv"
    kids_out = ev / "ff-children.csv"
    kids_fields = ["ts", "pid", "start_time", "state", "rss_kb", "fd"]
    stopped = False
    with out.open("w", newline="") as f, kids_out.open("w", newline="") as kf:
        w = csv.DictWriter(f, fieldnames=fields)
        w.writeheader()
        kw = csv.DictWriter(kf, fieldnames=kids_fields)
        kw.writeheader()
        while Path(f"/proc/{pid}").exists():
            # The driver touches the stop marker strictly before killing the
            # runtime process: once it appears, no further active-state samples
            # may enter the CSV (they would be teardown-state, not soak state).
            if stop_marker is not None and stop_marker.exists():
                stopped = True
                break
            try:
                st = proc_status(pid)
                fd, sockets = fd_counts(pid)
            except OSError:
                break
            required = ("VmRSS", "RssAnon", "VmData", "Threads")
            missing = [k for k in required if k not in st]
            if missing:
                # 绝不写 -1 哨兵行（v3 同款纪律）: 没有可信样本就结束采样，
                # 覆盖率门禁会如实暴露窗口不足。
                print(
                    f"collector: /proc/{pid}/status missing {missing}; ending sampling",
                    file=sys.stderr,
                )
                break
            hs, hlat, h = get_json("http://127.0.0.1:8080/health")
            rs, rlat, rt = rpc_runtime(args.rpc_bind)
            sessions = rt.get("sessions") if isinstance(rt, dict) else []
            if not isinstance(sessions, list):
                sessions = []
            active = [s for s in sessions if isinstance(s, dict) and s.get("phase") in ACTIVE_PHASES]
            inputs_active = sum(len(s.get("inputs") or []) for s in active)
            frames_total = 0
            for p in h.get("pipelines") or []:
                if isinstance(p, dict):
                    try:
                        frames_total += int(p.get("frames") or 0)
                    except (TypeError, ValueError):
                        pass
            # The marker may land while this sample was in flight: drop the
            # boundary row rather than risk teardown-state data inside the
            # active window (v3 contract).
            if stop_marker is not None and stop_marker.exists():
                stopped = True
                break
            kids = ffmpeg_children_detail(pid)
            sample_ts = int(time.time())
            w.writerow({
                "ts": sample_ts,
                "rss_kb": st["VmRSS"],
                "rssanon_kb": st["RssAnon"],
                "vmdata_kb": st["VmData"],
                "fd": fd,
                "threads": st["Threads"],
                "socket_fds": sockets,
                "health_status": hs,
                "health_latency_ms": f"{hlat:.3f}",
                "state": h.get("state"),
                "devices": h.get("devices"),
                "active_pipelines": h.get("active_pipelines"),
                "dropped": h.get("dropped_bus_events"),
                "clock_lost": h.get("clock_lost_events"),
                "runtime_status": rs,
                "runtime_latency_ms": f"{rlat:.3f}",
                "sessions_total": len(sessions),
                "sessions_active": len(active),
                "inputs_active": inputs_active,
                "ff_children": len(kids),
                "ff_tree_rss_kb": st["VmRSS"] + sum(int(k["rss_kb"]) for k in kids),
                "ff_frames_total": frames_total,
                "protected_alive": Path(f"/proc/{args.protected_pid}").exists(),
            })
            for k in kids:
                kw.writerow({"ts": sample_ts, "pid": k["pid"],
                             "start_time": k["start_time"], "state": k["state"],
                             "rss_kb": k["rss_kb"],
                             "fd": "" if k["fd"] is None else k["fd"]})
            f.flush()
            kf.flush()
            time.sleep(args.interval)

    # Active sampling ended via stop marker: postrun residue is still recorded
    # only after the runtime process exits. Bounded wait so a hung runtime is
    # reported, not hung on.
    if stopped:
        exit_deadline = time.monotonic() + 120
        while Path(f"/proc/{pid}").exists() and time.monotonic() < exit_deadline:
            time.sleep(0.5)
    time.sleep(3)
    protected_after = cmdline(args.protected_pid)
    post = {
        "collector_finished_epoch": time.time(),
        "stop_marker_seen": stopped,
        "runtime_process_absent": not Path(f"/proc/{pid}").exists(),
        "listeners": listeners(),
        "ffmpeg_processes_final": all_ffmpeg_processes(),
        "protected_pid": args.protected_pid,
        "protected_alive_after": protected_after is not None,
        "protected_cmdline_before": protected_before,
        "protected_cmdline_after": protected_after,
        "protected_unchanged": protected_before is not None and protected_before == protected_after,
    }
    (ev / "ff-postrun.json").write_text(json.dumps(post, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
