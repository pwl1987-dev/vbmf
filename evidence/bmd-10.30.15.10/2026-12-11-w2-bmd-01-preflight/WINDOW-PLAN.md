# W2-BMD-01 测试机验收执行清单（owner 已确认测试机属性）

> 状态：**READY — 等 owner 开跑指令**。**2026-12-12 owner 确认：BMD（lytv，
> 10.30.15.10）= 开发/验证测试机**——无实际播出业务依赖、无下游播出路由，
> 不存在"窗口起止时间 / 现场播出安全确认"概念。机上"生产 agent"实为**参考部署**
> （`/health Ready devices=3 active_pipelines=0`，未推任何流）；protected output
> 为合成测试图（videotestsrc ball），非节目信号。本清单**保留**的是硬件/验收纪律
> （fail-closed preflight、protected 所有权探针、变更前备份、NOT_RUN 诚实、
> CI runner 让位），**删除**的是播出安全仪式（播控人员、现场画面确认、广播窗口
> 语义）。全部步骤经 SSH 远程执行，无需现场人员。
>
> 适用候选：source `fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac`；
> production binary `e2f88617…ee958b`；features `bmd,ffmpeg-backend`；
> 部署归档 `bbd0deb7…b23d8f`（embedded commit `fc7abfa…`）。

## 0. 进入窗口的硬门（任一不满足则不开窗）

1. owner 明确开跑指令（测试机无窗口起止时间/播出安全确认概念；唯一前置是 owner
   知悉并同意本清单占用该机媒体栈与 CI runner 的时段）。
2. D1 已裁决：v3 长稳绑定 GStreamer lane 还是新增 FFmpeg lane；未裁决只做短程验收，
   不启动 2h/8h/24h。
3. D2 已裁决：是否替换控制面/Web；默认只替换 media-agent。
4. D5 已解决：提供一次性 operator API key/session，或授权创建临时 test identity。
5. 生产备份完成且校验可读（§1.2 第 7 步全绿，失败即不开窗）；回滚制品
   `0.1.0-885b766` 复核通过。
6. protected output = **通道所有权探针**（§3）：窗口内重建合成测试图并记录真实
   PID/fd，用于证明候选不越权占用 device-2——它不是播出保护对象（测试机无下游
   路由），无需现场看画面。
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
| `vbmf-media-agent.service` | 停止 → 替换/回滚 → 启动；窗口内 8080/50051 按 §5 端口状态机在候选服务与 harness 之间移交（同一时刻唯一拥有者） |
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
`MINI-MON-4K`（04:00.0）对应、输出连续性、验收期间中断/抢占情况。**无需现场看
画面**（测试机无下游路由）；若该机 card output 恰接有本地监视器，画面可见与否由
使用方自便，不作为开跑条件。

## 4. 部署候选 media-agent（非激活安装 → 校验 → 显式 promote）

> **2026-12-12 修订（关闭执行时序缺陷 1）**：原 `install.sh` 落成后自动切
> current，使"切 current 之前核对"不成立。现改用 `install.sh --no-activate`
> 阶段安装：落成版本目录后**不触碰 current**；全部校验通过后才用
> `switch-current.sh` 显式 promote（其自带 provenance 复核，任何不符拒绝切换）。
> 校验失败 ⇒ current 仍指生产 `0.1.0-885b766`，按 §9 退出即可（生产未被触碰，
> 无需回滚动作）。执行所用 `ops/standalone/{install.sh,switch-current.sh}` 必须
> 与 main exact-HEAD 逐字节一致（sha256 核对；不沿用候选工作区 fc7abfa 里的
> 旧副本——它没有 `--no-activate`），随 §7.2 工具同步放入
> `~/vbmf-candidates/ff-lane-v1/ops-standalone/`。该两脚本的 staged/promote/
> 篡改负例已在隔离矩阵全绿（`ops/standalone/tests/install-failure-matrix.sh`
> 53/53，含"staged 成功也不切 current""promote 失败不切换"反例）。

```bash
# 4.1 复核制品（必须在 BMD 上重新计算，不引用历史值）
sha256sum /home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz
gzip -dc /home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz | git get-tar-commit-id
sha256sum /home/lytv/vbmf-candidates/fc7abfa/bin/media-agent
# 执行工具字节核对（exact-HEAD）
sha256sum ~/vbmf-candidates/ff-lane-v1/ops-standalone/install.sh \
          ~/vbmf-candidates/ff-lane-v1/ops-standalone/switch-current.sh

# 4.2 非激活安装（staging 原子落成版本目录；绝不触碰 current；不覆盖旧版本）
bash ~/vbmf-candidates/ff-lane-v1/ops-standalone/install.sh --no-activate \
  /home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz \
  0.1.0-fc7abfa \
  <exact-HEAD-ci-run-id>

# 4.3 六环核对 —— 对 staged 版本目录；此刻 current 必须仍指生产（未激活证据）
readlink -f /opt/vbmf/current   # 期望 /opt/vbmf/0.1.0-885b766（未变）
python3 - <<'PY'
import json
m=json.load(open('/opt/vbmf/0.1.0-fc7abfa/install-manifest.json'))
print({k:m[k] for k in ('version_tag','git_commit_sha','archive_sha256','media_agent_sha256','features','ci_run_id')})
PY

# 4.4 激活前字节核对（必须逐字节等于冻结候选；失败 ⇒ 直接 §9 退出）
sha256sum /opt/vbmf/0.1.0-fc7abfa/bin/media-agent
# 期望 e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b
# （与 /home/lytv/vbmf-candidates/fc7abfa/bin/media-agent 逐字节一致）

# 4.5 显式 promote（provenance 复核通过才原子切换；失败即拒绝且 current 不变）
bash ~/vbmf-candidates/ff-lane-v1/ops-standalone/switch-current.sh 0.1.0-fc7abfa
readlink -f /opt/vbmf/current
sha256sum /opt/vbmf/current/bin/media-agent
```

验收判据（4.2–4.4 期间 `current -> /opt/vbmf/0.1.0-885b766` 不变；4.5 后才指向候选）：

- `git_commit_sha == fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac`
- `archive_sha256 == bbd0deb7dbf092d2c4845f724e48fa62c5d7d07838fc869267ef1d9c64b23d8f`
- `media_agent_sha256 == e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b`
- `features == bmd,ffmpeg-backend`
- promote 后 `current -> /opt/vbmf/0.1.0-fc7abfa` 且其 `bin/media-agent` sha256 == `e2f88617…`

## 5. 端口状态机、工具链首验与短程实机验收

> **端口所有权状态机（2026-12-12 修订，关闭执行时序缺陷 2）**：8080/50051 同一
> 时刻只有一个拥有者。`FREE`（无人监听）⇄ `CANDIDATE`（systemd 候选服务），
> 窗口结束回到 `PROD`。FF harness rung（probe/smoke/cont-smoke/2h/8h/24h/
> cont-24h）**只允许在 FREE 执行**——harness 自行拉起 pinned binary，wrapper 与
> driver 双层 preflight 对端口占用结构性拒绝（`ss` 缺失/失败同样 fail-closed）。
> 每次转换必须显式走 停止 → 确认释放（`PORTS_STILL_HELD` 即中止）→ 启动 →
> 确认就绪；禁止在候选服务持端口时调 harness。
>
> 窗口 A 端口序列：FREE（§2 停止后）→ §5.0 harness 首验（FREE）→ §5.1/§6 候选
> 服务（CANDIDATE）→ 窗口 A 末按 §8 恢复 PROD。窗口 B 序见 §7.2 准入序。

### 5.0 v1.1 工具链真机首验（此刻端口 FREE：§2 停止后无任何服务占用）

```bash
ss -ltn | grep -E ':(8080|50051)\b' && { echo "PORTS_HELD_BEFORE_HARNESS — 中止"; exit 1; }
cd /home/lytv/vbmf-candidates/ff-lane-v1
export SOURCE_COMMIT=fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac
export VBMF_FF_BIN=/opt/vbmf/0.1.0-fc7abfa/bin/media-agent
export VBMF_FF_EXPECTED_BIN_SHA256=e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b
export FF_BINDING_MANIFEST=/etc/vbmf/device-binding.json
export VBMF_MACHINE_ID=709ceacda35847a6b61350397eef8a39
export PROTECTED_PID=$(cat /run/vbmf-protected-output.pid)
bash run-long-ffmpeg-v1.sh probe        # 兼 SDI 输入信号预检（单生命周期 + 拓扑钉扎）
export EXPECTED_TOPOLOGY=$HOME/a2-8-02i-evidence/<probe目录>/probe-topology.json
bash run-long-ffmpeg-v1.sh smoke        # churn 工具链链路验证（非资格）
bash run-long-ffmpeg-v1.sh cont-smoke   # 连续档工具链链路验证（非资格，120s 单会话）
```

- 这是 PR-STAB-01-FF v1.1 工具链**首次真机执行**（此前只有隔离端口线协议验证与
  40/40 反例测试）。工具缺陷按缺陷流程处理：修复回 main exact-HEAD、CI 绿后
  重新同步到 `~/vbmf-candidates/ff-lane-v1/` 再重验；不得在 BMD 上就地改工具。
  **2026-12-12 首验已按此流程修两处并回 main**：①driver `start_session` 曾以
  `$( )` 调用致 `RESP_LAST` 困在子 shell（probe/churn/cont 全部判定前中止）；
  ②bootstrap 占位租约 TTL 60s 内 start_session retryable-Fail（LeaseConflict
  无属主豁免）——driver 现在 agent 就绪后固定等待 65s 再首次 dispatch（实测
  t+2s Fail / t+77s 过，且双路 ~25fps 推进；每 rung 开销 +65s，已计入预算）。
- probe 因无真实 SDI 输入信号失败 ⇒ 如实登记（§5.1 同口径），帧相关项 NOT_RUN；
  该情形下资格档（窗口 B）无从执行，窗口 A 继续不依赖信号的项，报告如实写明。
- 首验证据属窗口 A；窗口 B 仍按 §7.2 完整重走 probe→…→cont-24h（绑定窗口 B
  自己的 probe 拓扑 pin），两窗口证据不拼接。
- 首验通过后才进入 §5.1——此时才**第一次**启动 systemd 候选服务。

```bash
sudo systemctl start vbmf-media-agent
# readiness = 实际 Runtime 状态（state ∈ {Ready,Capturing} 且 devices==3），不是 HTTP 200
for i in $(seq 1 120); do
  curl -s http://127.0.0.1:8080/health | python3 -c '
import json,sys
try: h=json.load(sys.stdin)
except Exception: raise SystemExit(1)
ok = h.get("state") in ("Ready","Degraded","Starting","Capturing") and h.get("devices")==3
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

> **2026-12-12 真机实测口径**：生产组合**空闲态为 `Degraded`**（agent_state 折叠
> 语义，0 会话时正常，非故障）；会话期 `Starting → Capturing`（~8s 内到
> Capturing，双路 ~25fps）。readiness 判据据此接受
> {Ready, Degraded, Starting, Capturing}（devices==3 不变）。

```bash
for i in $(seq 1 120); do
  curl -s http://127.0.0.1:8080/health | python3 -c '
import json,sys
try: h=json.load(sys.stdin)
except Exception: raise SystemExit(1)
ok = h.get("state") in ("Ready","Degraded","Starting","Capturing") and h.get("devices")==3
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
>
> **窗口 B 准入序（端口状态机，2026-12-12 修订）**：窗口 B 是独立授权窗口，从
> §8 恢复后的生产态出发——①§1.2 备份复核（可读校验失败不开窗）→ ②§2 停止顺序
> （runner 离线 → 停生产 agent → 端口/设备释放门）→ ③protected output 重建或
> 确认存活（真实 PID，§3）→ ④promote 候选（`switch-current.sh 0.1.0-fc7abfa`，
> staged 目录已于窗口 A §4.4 核对，provenance 由脚本复核）→ ⑤此刻端口 FREE，
> 才执行下列 rung。rung 期间**不启动** systemd 候选服务（harness 自拉 pinned
> binary；服务若意外运行，preflight 结构性拒绝）。rung 全部结束后按 §8 恢复生产。

```bash
cd /home/lytv/vbmf-candidates/ff-lane-v1   # 与仓库 r64-probe/ 同文件集（已部署）
ss -ltn | grep -E ':(8080|50051)\b' && { echo "PORTS_HELD_BEFORE_RUNGS — 中止"; exit 1; }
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
| 授权 | owner 开跑指令（BMD=开发测试机，2026-12-12 owner 确认；无播出安全确认概念；D1=A/D2/D5 已于 2026-12-11 确认） |
| 现场配合 | 无需现场人员，全部 SSH 远程执行；物理前置=真实 SDI 输入信号源（发生器或环接缆线），无源则信号项 NOT_RUN |
| **窗口 A** | 备份+停生产+protected 重建+部署+短程实机矩阵+故障恢复+回滚演练+恢复生产 ≈ **4–6h**（连续占用） |
| **窗口 B** | FF lane 长稳认证真实 wall-clock ≈ **66–67h ≈ 2 天 18 小时**（连续授权占用）：probe/smoke/cont-smoke ≈ 0.2h + churn 2h/8h/24h rung 实测 ≈ 2.4/9.6/28.9h 合计 ≈41h（每 cycle ≈34s，34h 仅是 target 之和）+ cont-24h 24.0h + rung 间分析/恢复/间歇 ≈ 1–2h；owner 另要求 cont-2h/cont-8h 资格档再加 ≈ +10h。不把 34h 冒充全部验收时间（与开窗准入报告同一口径） |
| 证据 | 窗口目录 `evidence/bmd-10.30.15.10/<date>-w2-bmd-01-<tag>/`，逐文件 sha256，绑定 exact commit/binary/DV/kernel |

## 11. 窗口 A 执行前最终核对表（2026-12-12 版，GO/NO-GO）

> #1–#5 为**开窗前**核对（任一 NO ⇒ 不开窗）；#6–#9 为**窗口内前四步**（任一失败
> 即按各自门中止，不停生产/不开窗）；#10–#15 为窗口内执行项，失败语义见 §9。

| # | 核对项 | 判据 | 状态 |
|---|---|---|---|
| 1 | owner 开跑指令 | 测试机无窗口时间/播出确认概念（2026-12-12 owner 确认）；owner 知悉占用时段（媒体栈 + BMD CI 排队 ≈4–6h） | **待 owner 一句话开跑（唯一前置）** |
| 2 | 候选冻结未变 | source `fc7abfa8…`、binary `e2f88617…`、归档 `bbd0deb7…`（BMD 现场重算，不引用历史值） | 已冻结 |
| 3 | 工具 exact-HEAD | r64-probe 四件 + ops/standalone 两件 sha256 == main HEAD；exact-HEAD CI 全绿 | 本修订后复验 |
| 4 | 安装/切换/回滚负例 | `install-failure-matrix.sh` 全绿：staged 成功不切 current、promote 失败/篡改不切换、重装拒绝、双向回滚 | **53/53**（2026-12-12，GNU/Linux 实测） |
| 5 | 端口门 fail-closed | 端口占用（v4/IPv6、双端口）、`ss` 缺失、`ss` 失败一律拒绝；无端占用一律拒绝；无关端口放行 | **11/11**（2026-12-12） |
| 6 | 备份可读 | §1.2 第 7 步四门全绿（失败 ⇒ 不停生产） | 窗口内第 1 步 |
| 7 | runner 离线 | `vbmf-bmd-media` 不活跃；每次 rung/首验前复查 | 窗口内 §2-0 |
| 8 | 端口/设备释放 | 停产后无 :8080/:50051 监听、无 ffmpeg/gst 残留、无 blackmagic fd | 窗口内 §2-3 |
| 9 | protected output 探针 | 重建成功 + 真实 PID/fd 记录 + ≥5min 存活（SSH 远程验证；测试机无下游路由，无需看画面） | 窗口内 §3 |
| 10 | staged 安装与激活前校验 | §4.2–§4.4：current 全程指生产；六环 + 字节核对全过；失败 ⇒ §9 退出（无需回滚动作） | 窗口内 §4 |
| 11 | harness 首验端口门 | §5.0 首行 FREE 门（PORTS_HELD_BEFORE_HARNESS 即中止） | 窗口内 §5.0 |
| 12 | 工具链真机首验 | probe→smoke→cont-smoke 全链路通过；工具缺陷 ⇒ 缺陷流程（main 修复 + CI + 重同步），不硬跑 | 窗口内 §5.0 |
| 13 | 候选就绪 | systemd 启动 + readiness = state∈{Ready,Capturing} 且 devices==3 | 窗口内 §5 |
| 14 | 回滚双向 | 旧版可回（/health Ready + 控制面一致）→ 再切候选同门（停止→确认释放→切换→启动） | 窗口内 §6 |
| 15 | 恢复生产 | `switch-current.sh 0.1.0-885b766` + 启动 + readiness + 现场确认播出正常 | 窗口内 §8 |

> GO 判定：#1–#5 全部满足（#3 在本修订 exact-HEAD CI 绿后成立）→ 等 owner 给
> #1 即可开跑；窗口内 #6–#9 顺序全绿才进入部署段。
>
> **另一物理前置（影响资格档，不影响窗口 A 结构）**：真实 SDI 输入信号源。§5.1
> 信号项与窗口 B 帧推进门需要真实 buffer（发生器或本卡 output→input 环接）；
> 测试台无源 ⇒ 如实 NOT_RUN，窗口 B 无从执行（见 §7）。
