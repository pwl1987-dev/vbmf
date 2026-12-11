# W2-BMD-01 维护窗口执行清单（待 owner 授权）

> 状态：**DRAFT — NOT AUTHORIZED**。本文件是执行前清单；未获 owner 明确窗口授权前，
> 不停止/重启生产 agent、不占用 DeckLink、不切换播出信号、不替换生产制品。
>
> 适用候选：source `fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac`；
> production binary `e2f88617…ee958b`；features `bmd,ffmpeg-backend`；
> 部署归档 `bbd0deb7…b23d8f`（embedded commit `fc7abfa…`）。

## 0. 进入窗口的硬门（任一不满足则不开窗）

1. owner 明确授权独占窗口，并指定窗口起止时间、可停/不可停业务、现场联系人。
2. D1 已裁决：v3 长稳绑定 GStreamer lane 还是新增 FFmpeg lane；未裁决只做短程验收，
   不启动 2h/8h/24h。
3. D2 已裁决：是否替换控制面/Web；默认只替换 media-agent。
4. D5 已解决：提供一次性 operator API key/session，或授权创建临时 test identity。
5. 生产备份完成且校验可读（§1.2 第 7 步全绿，失败即不开窗）；回滚制品
   `0.1.0-885b766` 复核通过。
6. 受保护 output 基线重建方案与现场输出路由确认（§3：现场必须实际看到 device-2
   输出画面）；不触碰实际播出信号。
7. 无其他 Writer；`/opt/vbmf-dev/repo`、PR #116、冻结 Contract 不改。
8. **GitHub BMD runner 不与硬件认证争用**：窗口内 rung 执行前确认 self-hosted
   runner `vbmf-bmd-media` 已停/离线（`systemctl` 单元或 runner 进程不活跃），
   长稳期间不接受 CI 任务挤占 CPU/内存/磁盘。
9. **窗口双段结构已获认可**：窗口 A（短程实机+回滚，§1–§6）完成并提交证据后，
   才进入窗口 B（正式长稳认证，§7）；未完成短程验收不进长稳窗口。

## 1. 影响面与备份

### 1.1 受影响服务

| 服务 | 处理 |
|---|---|
| `vbmf-media-agent.service` | 停止 → 替换/回滚 → 启动；窗口内由候选占用 8080/50051 |
| `ops-fastify-1` / `ops-web-1` / `ops-nginx-1` / `ops-db-1` | 默认保持运行；仅记录版本/配置；若 D2=替换则纳入回滚 |
| DeckLink `dv0/dv1/io0` | 窗口内由候选 + protected output 使用；结束后恢复生产占用状态 |
| `/var/lib/vbmf/hls` | 备份旧切片后清理；窗口内产物单独留证 |
| GitHub runner | 不用于本窗口验收；避免 CI 与本窗口争用 BMD 资源 |

### 1.2 备份清单（窗口第一步）

```bash
STAMP=$(date +%Y%m%dT%H%M%S)
BK=/var/backups/vbmf-w2-bmd-01-$STAMP
sudo mkdir -p "$BK"
# 1) 生产 agent 版本与 manifest
readlink -f /opt/vbmf/current > "$BK/current-target.txt"
cp /opt/vbmf/0.1.0-885b766/install-manifest.json "$BK/"
sha256sum /opt/vbmf/0.1.0-885b766/bin/media-agent > "$BK/prod-binary.sha256"
# 2) 配置（不打印凭据）
sudo cp /etc/vbmf/media-agent.env "$BK/media-agent.env"
sudo cp /etc/vbmf/device-binding.json "$BK/device-binding.json"
sha256sum /etc/vbmf/media-agent.env /etc/vbmf/device-binding.json > "$BK/config.sha256"
# 3) systemd / control plane
sudo cp /etc/systemd/system/vbmf-media-agent.service "$BK/"
git -C /home/lytv/main-20261124 rev-parse HEAD > "$BK/control-plane-head.txt"
git -C /home/lytv/main-20261124 diff > "$BK/control-plane-local.diff"
cp /home/lytv/main-20261124/ops/compose.bmd-acceptance.yml /home/lytv/main-20261124/ops/nginx/default.conf "$BK/" 2>/dev/null || true
docker ps --format '{{.Names}}\t{{.Image}}\t{{.Status}}' > "$BK/containers.txt"
# 4) DB 逻辑备份（不打印 secret；使用 compose 内 env）
cd /home/lytv/main-20261124/ops
docker exec ops-db-1 pg_dump -U vbmf -d vbmf > "$BK/vbmf-db.sql"
sha256sum "$BK/vbmf-db.sql" > "$BK/db.sha256"
# 5) HLS 旧产物
sudo tar -C /var/lib/vbmf -czf "$BK/hls-before.tgz" hls
# 6) 现场健康/端口/进程/设备
curl -s http://127.0.0.1:8080/health > "$BK/health-before.json"
ss -ltnp > "$BK/ports-before.txt" 2>&1 || true
pgrep -af 'media-agent|ffmpeg|gst-launch' > "$BK/procs-before.txt" || true
lsof /dev/blackmagic/* > "$BK/device-fds-before.txt" 2>&1 || true
sha256sum "$BK"/* > "$BK/SHA256SUMS" 2>/dev/null || true

# 7) 备份可读校验（失败 ⇒ 阻止进入 §2，不开窗）
sha256sum -c "$BK/SHA256SUMS" || { echo "BACKUP_VERIFY_FAILED — 不停生产"; exit 1; }
[ -s "$BK/vbmf-db.sql" ] || { echo "DB_DUMP_EMPTY — 不停生产"; exit 1; }
docker exec ops-db-1 psql -U vbmf -d vbmf -Atc "select count(*) from commands limit 1;" >/dev/null \
  || { echo "DB_NOT_READABLE — 不停生产"; exit 1; }
gzip -t "$BK/hls-before.tgz" || { echo "HLS_BACKUP_CORRUPT — 不停生产"; exit 1; }
```

> 凭据文件仅 root 可读；不得粘贴到聊天/日志/evidence。备份目录保留到窗口结束后
> 至少 7 天，回滚验证完成才可清理。

## 2. 停止顺序（生产 → 空闲）

```bash
# 0) GitHub BMD runner 先停/离线（避免 CI 与硬件验收争用 CPU/内存/磁盘）
systemctl stop github-runner-vbmf-bmd-media 2>/dev/null || true
# （单元名以 systemctl list-units 'github-runner*' 'runner*' 实测为准；恢复见 §8）

# 1) 确认控制面无活跃命令/会话（只读）
docker exec ops-db-1 psql -U vbmf -d vbmf -Atc \
  "select state,count(*) from commands where terminal_at is null group by state;"
# 期望 0 行（无 pending/running）

# 2) 停止生产 agent；不 disable，保留 unit
sudo systemctl stop vbmf-media-agent
for i in $(seq 1 40); do systemctl is-active --quiet vbmf-media-agent || break; sleep 0.25; done
systemctl show -p ActiveState -p SubState -p MainPID vbmf-media-agent

# 3) 确认端口/进程/设备释放
ss -ltn | grep -E ':(8080|50051)\b' && echo "PORT_STILL_HELD" || echo "ports_free"
pgrep -af 'ffmpeg|gst-launch|/opt/vbmf/.*/media-agent' || echo "no_media_procs"
ls -l /proc/*/fd 2>/dev/null | grep blackmagic || echo "no_device_fds"
```

失败退出条件：停止后仍占用 8080/50051、仍有 ffmpeg/gst 子进程、仍持有
`/dev/blackmagic` fd → 不继续部署，恢复生产并报告。

## 3. 重建 Protected Output 基线

> 必须基于当前真实硬件与批准输出路由；不得复用历史 PID，不得伪造进程。

```bash
# 3.1 只读枚举/映射确认（不启动媒体）
gst-device-monitor-1.0 Video/Sink 2>/dev/null | sed -n '1,120p' || true
gst-inspect-1.0 decklinkvideosink | grep -E 'device-number|mode|persistent-id' | head -20

# 3.2 启动受保护输出（1080p25、UYVY、ball 测试图；device-number=2）
nohup gst-launch-1.0 -e videotestsrc is-live=true pattern=ball \
  ! video/x-raw,format=UYVY,width=1920,height=1080,framerate=25/1 \
  ! decklinkvideosink device-number=2 mode=1080p25 \
  > /var/log/vbmf-protected-output.log 2>&1 &
PID=$!
echo "$PID" > /run/vbmf-protected-output.pid

# 3.3 记录真实身份与连续性
sleep 5
ps -o pid,lstart,user,args -p "$PID" > /tmp/protected-baseline.txt
tr '\0' ' ' < /proc/$PID/cmdline >> /tmp/protected-baseline.txt
readlink /proc/$PID/fd/* 2>/dev/null | grep blackmagic > /tmp/protected-device-fds.txt || true
# 连续观察 ≥5min：PID/argv/owner/device fd 不变，进程不退出
for i in $(seq 1 30); do kill -0 "$PID" || { echo "PROTECTED_DIED"; break; }; sleep 10; done
```

窗口验收记录必须包含：新 PID、启动时间、argv、owner、`device-number` 与物理
`MINI-MON-4K`（04:00.0）对应、**真实视频信号与输出路由确认**（现场播控人员确认
监视器/下游路由确实收到 device-2 输出画面——测试图 ball 可见；不可见即不开窗）、
输出连续性、验收期间中断/抢占情况。

## 4. 部署候选 media-agent（provenance 六环）

```bash
# 4.1 复核制品（必须在 BMD 上重新计算，不引用历史值）
sha256sum /home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz
gzip -dc /home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz | git get-tar-commit-id
sha256sum /home/lytv/vbmf-candidates/fc7abfa/bin/media-agent

# 4.2 安装（versioned dir + staging + atomic current；不覆盖旧版本）
cd /home/lytv/vbmf-candidate-fc7abfa
bash ops/standalone/install.sh \
  /home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz \
  0.1.0-fc7abfa \
  <exact-HEAD-ci-run-id>

# 4.3 六环核对
readlink -f /opt/vbmf/current
python3 - <<'PY'
import json
m=json.load(open('/opt/vbmf/current/install-manifest.json'))
print({k:m[k] for k in ('version_tag','git_commit_sha','archive_sha256','media_agent_sha256','features','ci_run_id')})
PY
# 4.4 隔离 staging 字节核对（切 current 之前，必须逐字节等于冻结候选）
sha256sum /opt/vbmf/0.1.0-fc7abfa/bin/media-agent
# 期望 e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b
# （与 /home/lytv/vbmf-candidates/fc7abfa/bin/media-agent 逐字节一致；不一致 ⇒ 不切 current，回滚报告）
sha256sum /opt/vbmf/current/bin/media-agent
```

验收判据：

- `git_commit_sha == fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac`
- `archive_sha256 == bbd0deb7dbf092d2c4845f724e48fa62c5d7d07838fc869267ef1d9c64b23d8f`
- `media_agent_sha256 == e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b`
- `features == bmd,ffmpeg-backend`
- `current -> /opt/vbmf/0.1.0-fc7abfa`

## 5. 启动候选与短程实机验收

```bash
sudo systemctl start vbmf-media-agent
# readiness = 实际 Runtime 状态（state ∈ {Ready,Capturing} 且 devices==3），不是 HTTP 200
for i in $(seq 1 120); do
  curl -s http://127.0.0.1:8080/health | python3 -c '
import json,sys
try: h=json.load(sys.stdin)
except Exception: raise SystemExit(1)
ok = h.get("state") in ("Ready","Capturing") and h.get("devices")==3
raise SystemExit(0 if ok else 1)' && { echo READY; break; }
  sleep 0.5
done
```

### 5.1 必测矩阵（按适用 backend）

| 项 | 判据 | 本窗口 |
|---|---|---|
| DeckLink 枚举/资源所有权 | devices=3；无越权/重复占用；停止后 fd 释放 | 必测 |
| 真实 SDI 信号 | `decklinkvideosrc device-number=0/1` 有 buffer；无信号则登记 NOT_RUN | 必测（探测） |
| 视频/音频/多声道/格式 | 实际 codec/声道/分辨率/帧率与规格一致 | 必测（有信号时） |
| Session create/start/stop/restart | 命令 executed；phase 合法；资源释放 | 必测 |
| FFmpeg 子进程 RPC 关闭后出帧 | 真实 RPC Start → 连接关闭 → 帧继续 | 必测 |
| HLS | 分片递增、playlist 可读、无旧切片污染 | 必测（验收输出隔离：窗口内候选服务以 systemd override 将 `VBMF_OUTPUT_HLS_DIR` 指向隔离目录（如 `/var/lib/vbmf/hls-windowA`），旧切片已备份（§1.2-5）不被覆盖；窗口结束按 §8 恢复） |
| RTMP / SRT | 有可用端点时真实推/拉；无端点登记 NOT_RUN | 按端点 |
| 切换/Routing | 支持范围内 observed==target；失败有 detail | 必测（有信号时） |
| SignalVerified / NoSignal / Health / Alarm | 状态与真实信号一致；不假 Capturing | 必测 |
| Web Console | 登录、命令、状态、失败提示、刷新、重连 | 需 D5 凭据 |
| Watchdog/自动恢复 | 断源 → 恢复；预算/backoff；不误伤其他会话 | 必测 |
| 正常/异常退出/孤儿 | SIGTERM drain；SIGKILL 无 ffmpeg/设备孤儿 | 必测 |
| 故障反例 | Starting 取消/超时/迟到、spawn 失败隔离、stop 未确认、tick/start 竞态、事件代际、recover/stop 竞争、Web 陈旧状态 | 隔离/真机按范围 |

> 没有真实信号、硬件或传输端点的项明确登记 `NOT_RUN`；不得用 SelfTest 代替真实
> 硬件证据；不得把 FFmpeg 结果扩展为 GStreamer 硬件认证。

### 5.2 停止与资源确认

```bash
# 通过控制面 stop_session；确认 executed
# 资源确认按身份（systemd MainPID + cgroup），不按名字误杀合法 protected output
MAINPID=$(systemctl show -p MainPID --value vbmf-media-agent)
[ "$MAINPID" = 0 ] || [ -z "$MAINPID" ] || { echo "AGENT_STILL_RUNNING"; }
# 候选 agent 的 cgroup 内不得残留 ffmpeg/gst 子进程（按 cgroup 归属，不全局 pkill）
SYSTEMD_CGROUP=$(systemctl show -p ControlGroup --value vbmf-media-agent)
pgrep -af 'ffmpeg|gst-launch' | while read -r pid rest; do
  grep -q "$SYSTEMD_CGROUP" "/proc/$pid/cgroup" 2>/dev/null && echo "RESIDUE_IN_CGROUP: $pid $rest"
done
# protected output（device-2）必须仍在且 cmdline 未变——它不属于本窗口清理对象
PO_PID=$(cat /run/vbmf-protected-output.pid)
ps -o pid,args -p "$PO_PID" || echo "PROTECTED_OUTPUT_LOST"
ss -ltn | grep -E ':(8080|50051)\b' || echo ports_free
ls -l /proc/*/fd 2>/dev/null | grep blackmagic || echo no_device_fds
```

### 5.3 就绪判定（readiness = 实际 Runtime 状态，不是 HTTP 200）

```bash
for i in $(seq 1 120); do
  curl -s http://127.0.0.1:8080/health | python3 -c '
import json,sys
try: h=json.load(sys.stdin)
except Exception: raise SystemExit(1)
ok = h.get("state") in ("Ready","Capturing") and h.get("devices")==3
raise SystemExit(0 if ok else 1)' && break
  sleep 0.5
done
```

## 6. 回滚演练（长稳前）

```bash
# 6.1 停止候选
sudo systemctl stop vbmf-media-agent
# 6.2 切回生产版本（provenance 复核；脚本随候选版本目录安装）
bash /opt/vbmf/0.1.0-fc7abfa/ops/standalone/switch-current.sh 0.1.0-885b766
readlink -f /opt/vbmf/current
sha256sum /opt/vbmf/current/bin/media-agent   # 564a6d95…
# 6.3 启动旧版本并验证
sudo systemctl start vbmf-media-agent
curl -s http://127.0.0.1:8080/health
# 验证控制面重连、Web Console 一致、无旧会话/新会话串扰
# 6.4 再切回候选并验证（双向）：明确执行 停止 → 确认释放 → 切换 → 启动
sudo systemctl stop vbmf-media-agent
for i in $(seq 1 40); do systemctl is-active --quiet vbmf-media-agent || break; sleep 0.25; done
ss -ltn | grep -E ':(8080|50051)\b' && { echo "PORTS_STILL_HELD — 不切 current"; exit 1; }
bash /home/lytv/vbmf-candidate-fc7abfa/ops/standalone/switch-current.sh 0.1.0-fc7abfa
readlink -f /opt/vbmf/current
sha256sum /opt/vbmf/current/bin/media-agent   # e2f88617…
sudo systemctl start vbmf-media-agent
curl -s http://127.0.0.1:8080/health   # readiness 判定同 §5：state+devices，不是 HTTP 200
```

回滚判据：旧 binary 启动 + `/health Ready devices=3` + 控制面/DB 一致 + 端口/设备
释放 + 无孤儿；任何一项失败 → 停止长稳，保持旧版本，报告。

## 7. 长稳认证（仅在 D1 裁决后）

> **2026-12-11 owner 已确认 D1=A**：执行 §7.2（FFmpeg 生产 lane）。§7.1 GStreamer
> 分支仅留档，不执行。

### 7.1 若 D1 = GStreamer v3 lane（已否决，留档）

```bash
cd /home/lytv/vbmf-candidate-fc7abfa
export SOURCE_COMMIT=fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac
export MEDIA_AGENT_DIR=/home/lytv/vbmf-candidate-fc7abfa/services/media-agent
export MANIFEST_PATH=/home/lytv/a2-8-02i-v5.manifest.json
export VBMF_MACHINE_ID=10.30.15.10   # v5 manifest pin
export PROTECTED_PID=$(cat /run/vbmf-protected-output.pid)
bash r64-probe/run-long-v3.sh 2h
# PASS → 8h → 24h；同一 source/build/binary/protected PID/环境
```

- 必须真实 wall-clock：2h≥7200s、8h≥28800s、24h≥86400s；cycle 数 256/1019/3055；
  不得缩短、加速、改阈值、忽略失败。
- 该 ladder 的 binary 是 `bmd,gstreamer` debug（v3 契约），**不是**生产
  `e2f88617` FFmpeg release；结果只能表述为 GStreamer acceptance lane stability。
- 任何 Runtime 代码/二进制/环境变化 → 从 2h 重走，不拼接不同候选的长稳结果。

### 7.2 若 D1 = FFmpeg 生产 lane（工具已建成并终审补强：PR-STAB-01-FF v1.1）

> 工具已于 2026-12-11 建成并完成 fail-closed/线协议验证（证据：
> `evidence/bmd-10.30.15.10/2026-12-11-ffmpeg-lane-tool/`；契约与判据映射：
> `r64-probe/FFMPEG-LANE-V1.md`）。同日终审准入检查补强 v1.1：①连续媒体档
> （cont-24h，同一 session 持续整个 rung，计划外重启记事件即 FAIL、统计窗不重置）
> ——churn 与持续运行结论分开表述；②真实 FFmpeg 子进程资源判据（ff4：逐身份
> RSS/僵尸回收/进程树斜率/身份连续性/protected 中途存活）。阈值均在资格测试前
> 固定于 FFMPEG-LANE-V1.md §7。判据阈值逐字=v3 的部分不变。

```bash
cd /home/lytv/vbmf-candidates/ff-lane-v1   # 与仓库 r64-probe/ 同文件集（已部署）
export SOURCE_COMMIT=fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac
export VBMF_FF_BIN=/opt/vbmf/0.1.0-fc7abfa/bin/media-agent   # provenance 六环完成后
export VBMF_FF_EXPECTED_BIN_SHA256=e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b
export FF_BINDING_MANIFEST=/etc/vbmf/device-binding.json
export VBMF_MACHINE_ID=709ceacda35847a6b61350397eef8a39      # device-binding pin（注意≠v5 的 10.30.15.10 形态）
export PROTECTED_PID=$(cat /run/vbmf-protected-output.pid)    # §3 重建后的真实 device-2 进程；无默认值

# SDI 信号预检 = probe 本身：无真实信号/无帧 ⇒ probe 如实失败 ⇒ 该项登记 NOT_RUN，
# 不进长稳（不以 SelfTest 冒充真实硬件证据）。
bash run-long-ffmpeg-v1.sh probe     # 单生命周期 + 拓扑钉扎（兼 SDI 输入信号预检）
export EXPECTED_TOPOLOGY=$HOME/a2-8-02i-evidence/<probe目录>/probe-topology.json
bash run-long-ffmpeg-v1.sh smoke     # churn 工具链链路验证（非资格档）
bash run-long-ffmpeg-v1.sh cont-smoke # 连续档工具链链路验证（非资格档，120s 单会话）
bash run-long-ffmpeg-v1.sh 2h && \
bash run-long-ffmpeg-v1.sh 8h && \
bash run-long-ffmpeg-v1.sh 24h && \
bash run-long-ffmpeg-v1.sh cont-24h  # 资格：churn 阶梯 256/1019/3055 cycle + 连续档单会话 86400s
# 同 binary/manifest/protected PID/环境；rung 间允许计划内暂停，不得拼接不同候选
```

- 判据：`ff-summary.json` `FF_VERDICT PASS`（smoke/cont-smoke 只能
  `SMOKE_PASS_NOT_QUALIFICATION`）。churn rung 全部 ff2/ff3/ff4 门；cont-24h 另有
  全部 ff5 连续门（`lane_mode=continuous`，单会话身份/相位/帧推进/采样连续/
  计划外重启=0/子进程身份跨全窗/protected 全程存活）。真实 wall-clock
  7200/28800/86400s 下限；循环 256/1019/3055 不变；不缩短、不改阈值、
  不忽略失败、不继承历史。**结论分开表述**：churn PASS = 会话翻新稳定性；
  cont-24h PASS = 持续播出稳定性；两者齐备才可表述 PR-STAB-01-FF v1.1
  STABILITY VERIFIED。
- 候选目录（rung 前）：`mkdir -p ~/vbmf-candidates/ff-lane-v1 && cp` 仓库
  `r64-probe/{run-long-ffmpeg-v1.sh,r64-stability-ffmpeg-v1.sh,collect-long-ffmpeg-v1.py,analyze-long-ffmpeg-v1.py}`
  （**v1.1 = 终审准入检查之后的 exact-HEAD 版本**，sha256 以该 HEAD 的
  `sha256sum` 输出为准逐字节核对；2026-12-11 早前的 SHA256SUMS.txt 为 v1，
  不得沿用）。
- lane 名义：**PR-STAB-01-FF v1（FFmpeg 生产 lane）**；与 §7.1 GStreamer v3 结果互不替代。
- 任何 Runtime 代码/二进制/环境变化 → 从 probe+smoke 重走，不拼接候选。

## 8. 窗口结束与生产恢复

- 若仅资格认证：停止候选/诊断 agent → 清理临时 HLS → 重建/确认 protected
  output 状态 → `switch-current.sh 0.1.0-885b766` → 启动生产 agent →
  `/health Ready devices=3` → 控制面/Web 一致 → 记录最终状态。
- 若 owner 另行授权生产切换：按 §4 部署候选后保持；仍须完成短程、回滚、长稳
  与最终报告，不得在长稳未完成时宣称 stability verified。
- 保留：candidate 版本目录、install manifest、窗口 evidence、备份目录、所有
  PID/端口/设备/DB 快照。不得删除正式硬件/长稳/安全/重大故障证据。

## 9. 失败退出与回滚条件

任一条件触发 → 停止当前链路，回滚生产，报告：

- 停止后仍占用 8080/50051 或持有 `/dev/blackmagic` fd；
- protected output PID/argv/owner 变化或进程死亡；
- provenance 六环任一环不匹配；
- 回滚后旧版本不能 `/health Ready` 或控制面/DB 不一致；
- 出现 ffmpeg/gst 孤儿、设备被新会话抢占、会话未确认停止即释放；
- 真实信号丢失且恢复预算耗尽/ManualRequired；
- RSS/FD/线程/设备拓扑无界增长或 watchdog 停摆；
- 候选 binary/镜像/配置哈希与冻结记录不一致；
- 同一根因两轮最小修复仍不收敛。

## 10. 责任与时长

| 项 | 值 |
|---|---|
| Writer | 本 Agent（唯一 Writer） |
| 授权 | owner 明确窗口时间 + 现场播出安全确认（D1=A/D2/D5 已于 2026-12-11 确认） |
| 现场配合 | owner/播出值班确认输出路由与可停范围；§3 重建后实际看到 device-2 画面 |
| **窗口 A** | 备份+停生产+protected 重建+部署+短程实机矩阵+故障恢复+回滚演练+恢复生产 ≈ **4–6h**（连续占用） |
| **窗口 B** | FF lane 长稳认证 ≈ **+60h**：churn 阶梯 2h+8h+24h=34h（真实 wall-clock）+ cont-24h 24h + probe/smoke/cont-smoke ≈ 0.5h + rung 间分析/恢复/间歇 ≈ 1–2h。若 owner 另要求 cont-2h/cont-8h 资格档再加 +10h。不把 34h 冒充全部验收时间 |
| 证据 | 窗口目录 `evidence/bmd-10.30.15.10/<date>-w2-bmd-01-<tag>/`，逐文件 sha256，绑定 exact commit/binary/DV/kernel |
