# PR-STAB-01-FF v1.1 — FFmpeg 生产 lane 长稳验收契约

> 状态：**TOOLING READY — 未执行任何资格档**。本文档定义将 v3 冻结验收口径应用于
> 生产 FFmpeg release binary（候选 `fc7abfa`，binary `e2f88617…`）的 lane 映射。
> v3 冻结链（`run-long-v3.sh` / `r64-stability-long.sh` / `collect-long-v3.py` /
> `analyze-long-v3.py`）**字节不动**；本 lane 全部为新增文件。
>
> 对应 W2-BMD-01 预检 F1/D1：v3 只能绑定 GStreamer 诊断 binary，不能绑定生产
> FFmpeg release。本 lane 是 D1=A（新增 FFmpeg lane 验收工具）的实现。**在 owner
> 明确授权维护窗口之前不得执行任何 rung**（fail-closed preflight 结构性保证）。
>
> **v1.1（2026-12-11 终审准入检查）**：owner 准入核查确认 v1 只有 churn 负载
> （每 cycle 完整生命周期），缺两块资格能力，已按最小增量补齐：
> ①**连续媒体 lane**（`cont-*` rung：同一 session 持续整个 rung，无启停、无重建）
> ——churn 只能证明会话翻新稳定性，不能证明持续播出稳定性，两者结论**分开表述**；
> ②**真实 FFmpeg 子进程资源证据**（ff-children.csv 逐身份系列 + 进程树 RSS +
> protected 中途存活）。全部新阈值在资格测试之前于本文 §5 固定。v1 的全部 churn
> 判据不变；另修复 v1 预存 bug：wrapper 对资格档 export `MODE=$RUNG`（2h/8h/24h）
> 而 driver 只认 `probe|rung` ⇒ 资格档此前无法端到端执行。

## 1. 为什么不能直接复用 v3（承重事实）

1. v3 基础驱动固定 `scripts/build-bmd.sh`（`bmd,gstreamer` debug）+ 诊断模式自动
   管线；生产候选是 `bmd,ffmpeg-backend` release（无诊断管线）。
2. 生产模式 `/api/v1/*` 命令/查询面 503（诚实缺席）；命令面在
   `/internal/v1/agent`（JSON-RPC，`MEDIA_AGENT_RPC_BIND`）。
3. 生产 FFmpeg 组合**没有 switch plane**：`switch_program` 按不可用拒绝、
   `program_switch` 投影诚实缺席（`bin/media-agent.rs` 生产组合不含
   `ProgramExecutionRuntime`；那是 GStreamer 桥接路径专属）。
4. FF lane 无执行组 watchdog（GStreamer 专属），无 `watchdog 活体观测行`。

## 2. Cycle 语义映射（v3 → FF lane）

| | v3（GStreamer 诊断） | FF v1（FFmpeg 生产） |
|---|---|---|
| 会话形态 | 常驻单会话（诊断自动创建，2 诊断输入） | 每 cycle 一次完整生命周期：`start_session`（2 个授权 SDI 输入 → hls sink）→ dwell 28s（帧推进）→ `stop_session` → released |
| 每周期动作 | `switch_program` A/B 交替 | start/stop 全生命周期 + 每 REPLAY_EVERY 周期同 `command_id` 重复派发（幂等 replayed） |
| 命令面 | HTTP `/api/v1/commands` | JSON-RPC `command.dispatch` |
| 回读 | `/api/v1/runtime` `program_switch` | JSON-RPC `runtime.query`（session phase/resources）+ `/health`（state/pipelines frames） |

周期耗时 ≈ DWELL+6s ≥ v3 的 DWELL+2s；rung 档位循环数不变（256/1019/3055），
真实 wall-clock 只会比 v3 更长，绝不缩短。

## 3. 判据映射表（阈值逐字冻结）

### 3.1 逐字保留（公式与阈值与 v3 完全相同）

| 门 | 阈值（=v3） | 数据源 |
|---|---|---|
| `ff2_threads_bounded_oscillation` | max−min ≤ 4 | samples.csv threads |
| `ff2_fd_bounded` | 末3均值 ≤ 首3均值+8 | samples.csv fd |
| `ff2_rss_bounded` | 末1/3 ≤ 首1/3+50MB 且非单调；无效样本 fail-closed | samples.csv rss_kb |
| `ff2_drops_clock_zero` | 全程 0 | dropped_bus_events / clock_lost_events |
| `ff2_events_no_critical` | 抽样 projection critical=0 | events.txt |
| `ff3_wallclock_duration` | span ≥ target（7200/28800/86400） | samples.csv ts |
| `ff3_evidence_complete` | 行数=档位循环数且 cycle 连续 | samples.csv |
| `ff3_rss_terminal_plateau` | 终半段 OLS 斜率 ≤ 1.0 MB/h | samples.csv |
| `ff3_fd_highwater` | max ≤ 首10%中位+8 | samples.csv fd |
| `ff3_replay_exact` | 数量=CYCLES/5 且全部 replayed | replays.jsonl |
| `ff3_socket_bounded` | max ≤ base+4 且尾中位 ≤ base+2 | sidecar socket_fds |
| `ff3_sidecar_coverage` | ≥ target−60s | sidecar ts |
| `ff3_sidecar_timestamps_monotonic` | 原始序列严格递增 | sidecar ts |
| `ff3_identity_pinned` | source_commit/binary/manifest sha256 均在 header.txt | ff-identity.json |
| `ff3_protected_device_unchanged` | protected 前后 cmdline 一致且存活 | ff-postrun.json |
| `--smoke` 规则 | 固定 120/6/5；仅容忍 rss_bounded；SMOKE_PASS_NOT_QUALIFICATION | 同 v3 |

### 3.2 Lane 映射（v3 原信号在本 lane 不可测；门意图由 lane 真实信号保全）

| v3 原门 | 不可测原因 | FF v1 替代 | 阈值 |
|---|---|---|---|
| `v2_switch_epoch_per_command_plus1` / `v2_switches_all_executed_preserved` / `v2_observed_tracks_per_command` | 无 switch plane | `ff3_start_all_executed` + `ff3_stop_all_executed` + `ff3_cycles_released_clean` | 计数=档位循环数，全部 executed；每周期 released+活跃会话=0+资源回 available |
| `v2_watchdog_ticks_advancing` / `v3_watchdog_cadence`（≤30s） | 执行组 watchdog 为 GStreamer 专属 | `ff3_dual_face_latency` + `ff3_frames_advance_per_cycle` | 双面（health HTTP + runtime RPC）全 200、p99≤50ms、max≤500ms；每 cycle 帧 0<start<end |
| `v3_sidecar_topology_constant`（devices=3, pipelines=3, sessions=1, inputs=2 冻结拓扑） | 拓扑随生命周期相位变化 | `ff3_sidecar_invariants`（devices==pin、drops=0）+ `ff3_children_bounded`（dwell 子进程==pin）+ `ff3_sidecar_state_valid`（state ∈ {Ready, Capturing}） | 拓扑 pin 来自 **REQUIRED** `--expected-topology-json`（probe 产出；无默认值） |
| `v3_anatomy_*`（E4_INGEST_ANATOMY pad 探针、20-30帧/s） | GStreamer pad probe 专属 | `ff3_frames_advance_per_cycle` + dwell 实测帧率入证据（metrics） | 每 cycle 帧严格递增且 >0 |
| `v3_stop_session_executed` / `v3_teardown_marker`（单次收尾 stop） | FF lane 每周期已各自 stop | `ff3_stop_all_executed` + `ff3_teardown_residue`（进程退场 + 8080/50051 关闭 + ffmpeg 残留=0）+ `ff3_driver_postrun_crosscheck`（独立第二记录者交叉核对） | 全部必须满足 |

## 4. Fail-closed preflight（结构性，无 bypass 旗标）

1. `PROTECTED_PID` **必填、无默认值**（v3 的 `992634` 默认在本 lane 结构性不存在）；
   `/proc/<pid>/cmdline` 必须匹配 `*decklinkvideosink*device-number=2*`。
2. `8080/50051` 必须空闲 ⇒ 生产 agent 运行时拒绝启动 ⇒ **只有窗口内可执行**。
3. binary sha256 必须逐字节等于 `VBMF_FF_EXPECTED_BIN_SHA256`（候选 `e2f88617…`）。
4. manifest `machine_id` == `VBMF_MACHINE_ID`（BMD `709ceacd…`）。
5. 资格档必须携带 probe 产出的拓扑 pin；证据目录拒绝覆盖。
6. probe 探针：无信号/无帧即失败（`§5 无信号登记 NOT_RUN`，绝不以 SelfTest 冒充）。

## 5. 用法（窗口内执行顺序）

```bash
# 前置（窗口内、生产已停、protected output 已按冻结命令重建并记录新 PID）
export SOURCE_COMMIT=fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac
export VBMF_FF_BIN=/opt/vbmf/<ver>/bin/media-agent
export VBMF_FF_EXPECTED_BIN_SHA256=e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b
export FF_BINDING_MANIFEST=/etc/vbmf/device-binding.json
export VBMF_MACHINE_ID=709ceacda35847a6b61350397eef8a39
export PROTECTED_PID=<重建后的真实 device-2 输出进程 PID>

bash r64-probe/run-long-ffmpeg-v1.sh probe          # 单生命周期 + 拓扑钉扎
export EXPECTED_TOPOLOGY=$HOME/a2-8-02i-evidence/<probe目录>/probe-topology.json
bash r64-probe/run-long-ffmpeg-v1.sh smoke          # churn 工具链链路验证（非资格）
bash r64-probe/run-long-ffmpeg-v1.sh cont-smoke     # 连续档工具链链路验证（非资格）
bash r64-probe/run-long-ffmpeg-v1.sh 2h && \
bash r64-probe/run-long-ffmpeg-v1.sh 8h && \
bash r64-probe/run-long-ffmpeg-v1.sh 24h && \
bash r64-probe/run-long-ffmpeg-v1.sh cont-24h       # 资格：churn 阶梯 + 连续档
```

证据根与 v3 相同：`$HOME/a2-8-02i-evidence/<date>-pr-stab-01-ff-v1-<rung>/`；
分析结果 `ff-summary.json`；verdict 为 `PASS` / `SMOKE_PASS_NOT_QUALIFICATION` /
`FAIL`（无 INCOMPLETE——本 lane 从一开始就只有严格模式）。

## 6. 与 v3 的显式偏差清单（全部已在上文给出理由）

1. 驱动为纯证据生产者；验收权威唯一在 analyzer（v3 驱动自带 v2 谓词 + wrapper
   解析 driver FAIL 行）。
2. churn 档每周期完整会话生命周期替代常驻会话 + switch（生产 lane 无 switch
   能力）；连续档（v1.1）恢复常驻单会话形态——单会话、无 switch、持续帧推进。
3. 命令/查询经生产内部控制面 JSON-RPC，不经诊断 HTTP 面。
4. 无构建步骤（hash 钉死 release binary 替代 v3 的重建+md5 纪律）。
5. 无 watchdog tick 计数（无该构件）；活性由双面连续性 + 帧推进把关（churn 按
   cycle，continuous 按间隔）。
6. 拓扑常量由 REQUIRED 显式 pin 替代 v3 的冻结常量。
7. **PTS 连续性在本 lane 不可测**（/health 只暴露逐 handle 帧计数器，无逐帧
   PTS 回读）：帧计数严格递增是本 lane 的媒体推进信号；PTS 级停滞/回绕若发生
   而帧计数仍在增长，则本 lane 探测不到——此为诚实缺席，登记为本 lane 边界。
8. **bootstrap 占位租约 TTL 60s（2026-12-12 窗口 A 首验实测修正）**：生产组合
   引导时对全部发现设备 acquire 占位租约（owner="bootstrap"，TTL 60s），而
   preflight LeaseConflict 只查 `is_key_active`（无属主豁免）⇒ TTL 内
   start_session 一律 retryable-Fail。真机实测（BMD）：t+2s Fail、t+77s
   preflight 全过且双路 ffmpeg ~25fps 推进。driver 在 agent 就绪后固定等待
   **65s**（TTL 60s + 5s 余量）才允许首次 dispatch；每次 agent 引导只等一次，
   会话自持租约不受影响。同轮修正 v1 预存工具缺陷：`start_session` 曾以
   `$( )` 调用，`RESP_LAST` 困在子 shell ⇒ probe/churn/cont 全部在判定前中止
   （2026-12-11 线协议验证只覆盖 query/capabilities，未覆盖该路径）。两修正
   均在资格档执行前落地（修正依据=窗口 A §5.0 首验实测，无资格证据被改动）。

## 7. v1.1 新增判据（阈值在资格测试之前冻结于此）

### 7.1 ff4 — FFmpeg 子进程资源（两种档位共用）

数据源：`ff-children.csv`（逐样本逐子进程；身份 = `(pid, start_time)`，来自
`/proc/<pid>/stat`，**PID 重用不会把两个进程并成一个系列**）与
`ff-observations.csv` 新列 `ff_tree_rss_kb`（runtime + 全部 ffmpeg 子进程）。

| 门 | 阈值（冻结） | 说明 |
|---|---|---|
| `ff4_child_series_present` | 活动窗内子进程样本 ≥1 | 缺失 ⇒ NOT_MEASURED ⇒ FAIL |
| `ff4_tree_rss_terminal_plateau` | 终半段 OLS ≤ **1.0 MB/h**（与 agent 同一冻结限制，无放宽） | 树序列先做 **10 样本滚动均值**（≈5min@30s）再去斜率——子进程 RSS 带解码缓冲抖动，裸 OLS 会把抖动放大成假斜率；线性泄漏存活平滑，抖动归零。平滑窗与限制均在资格前固定 |
| `ff4_child_rss_bounded` | 长寿命身份（窗口样本 ≥6）逐身份：末 1/3 ≤ 首 1/3 + **50MB** 且非单调（逐字 v2 形态）；无效样本 fail-closed | 短寿命身份计数入 note，不并入任何系列 |
| `ff4_no_zombie_accumulation` | 任一身份连续 ≥**2** 个样本处于 Z 状态 ⇒ FAIL | 退出必须在一个采样节奏（30s）内被回收 |

### 7.2 ff5 — 连续媒体连续性（仅 `--lane-mode continuous`）

| 门 | 阈值（冻结） | 说明 |
|---|---|---|
| `ff5_single_session_identity` | 全部行同一非空 `session_uuid` | 会话换身（含故障恢复后重建）⇒ FAIL |
| `ff5_phase_continuous_running` | 全部行 phase == running | 离开 running ⇒ FAIL |
| `ff5_frames_advance_per_interval` | 每 DWELL 间隔 0 < Δframes（公式逐字同 churn） | 假存活/无帧/计数冻结 ⇒ FAIL |
| `ff5_interval_continuity` | 相邻样本 ts 间隙 ≤ **3× DWELL**（84s） | 采样空洞 fail-closed，绝不插值 |
| `ff5_no_unplanned_restart` | `continuity-events.jsonl` 为空 | 任何事件（身份变化/相位离开/帧停滞/运行时消亡/protected 失联/健康面不可读/子进程数变化）⇒ FAIL |
| `ff4_children_count_constant` | 活动窗每样本 ff_children == 拓扑 pin | 连续档子进程集合恒定 |
| `ff4_child_identity_continuity` | 每个子进程身份横跨整个活动窗（±**90s** 容差） | **FFmpeg 子进程中途重建 = 计划外媒体重启 ⇒ FAIL** |
| `ff4_protected_alive_continuous` | 每样本 protected_alive == True | protected 中途失联 ⇒ FAIL（此前只有 before/after） |
| `ff3_wallclock_duration` | 连续档下限 = target − **60s**（间隔行跨度 ≈ target−DWELL；与覆盖率容差一致） | 真实 wall-clock，不得缩短 |

**计划外重启判定（冻结规则）**：连续档内任何会话/子进程身份变化、运行时消亡、
帧停滞都由 driver 记入 `continuity-events.jsonl`，**采样继续、统计窗绝不重置**，
资格档判定为 FAIL（无容忍清单）。唯一的计划内 stop 是 rung 收尾那次（响应入档
`cont-stop-response.json`，失败记事件）。

**持续运行认证 ≠ 反复启停认证**：churn 阶梯（2h/8h/24h，256/1019/3055 cycle）
证明会话翻新/释放纪律；连续档（cont-24h 单 rung）证明同一媒体进程持续播出
稳定性。两个结论在证据与报告中**分开表述，互不替代**；连续 24h rung 天然包含
2h/8h 连续浸泡段，不另设 cont-2h/cont-8h 资格档（如 owner 要求再加 +10h）。

### 7.3 连续档用法

```bash
bash run-long-ffmpeg-v1.sh cont-smoke   # 120s 单会话工具链链路验证（非资格）
bash run-long-ffmpeg-v1.sh cont-24h     # 资格档：同一 session 持续 86400s
```

smoke 规则同 v3：仅容忍 `ff2_rss_bounded`；verdict `SMOKE_PASS_NOT_QUALIFICATION`。
连续资格档 target ≥ 7200s（analyzer 拒绝更短的非 smoke 档）。

### 7.4 2026-12-12 窗口 A 首验修正（资格档执行前冻结；资格档行为不变）

1. **斜率门有效窗下限 `SLOPE_MIN_WINDOW_S = 1800s`**：`ff3_rss_terminal_plateau`
   与 `ff4_tree_rss_terminal_plateau` 在活动窗 < 1800s 时判 **NOT_APPLICABLE**
   （如实入档，绝不静默 PASS）。依据：120s smoke 实测暖机斜率 +4.6MB/h——
   2 分钟窗对 1.0MB/h 阈值无统计意义；资格档（2h/8h/24h/cont-24h，span
   ≥ 7140s）恒高于下限，判定路径与阈值不变。
2. **连续档浸泡窗 = `sessions_active == 1` 的观察行**：观察窗天然覆盖引导段
   （Ready、0 帧、0 子进程）与计划内 stop 的 teardown 段（子进程回收）——
   实测 cont-smoke 时间线 `0,0,0,2,2,2,2,0`（首尾都是生命周期事实）。浸泡门
   （children count / identity continuity）只在浸泡行上评估；计划外会话中途
   退出仍被 ff5/continuity-events 捕获，不因裁剪而漏判。
3. **`ff4_children_count_constant` bring-up 裁剪**：浸泡窗首采样可能先于
   ffmpeg 子进程 spawn（实测 0→pin 一次就位，此后恒定；child identity
   continuity 门独立证明浸泡无变化）。评估自首个 `children == pin` 采样起；
   其后任何偏离（含消失）仍 FAIL。
4. 反例测试 40 → **45**（新增：斜率门短窗 N/A / 资格窗真评估 / bring-up 绿 /
   浸泡中消失红 / teardown 尾裁剪绿）。

连续档证据集说明：`samples.csv`（间隔行）、`continuity-events.jsonl`（空=通过）、
`cont-start/stop-response.json`、`ff-observations.csv` + `ff-children.csv`、
`latencies.txt`、`events.txt`（每 20 间隔≈10min 稀疏投影）、`ff-postrun*.json`。
driver 共享脚手架可能留下**空** `start/stop-responses.jsonl`、`replays.jsonl`
（churn 档专用文件；连续档 analyzer 不读它们，`sha256s.txt` 也不含）——属预期，
不是证据缺失。

## 8. 长稳结果与 STABILITY VERIFIED 的关系

- churn 阶梯 PASS（2h→8h→24h）+ cont-24h PASS ⇒ 生产 FFmpeg release binary 的
  `STABILITY VERIFIED` 可以成立，名义必须同时写明两种负载：
  **PR-STAB-01-FF v1.1（FFmpeg 生产 lane；churn + sustained）**。
- 只有 churn PASS 而无 cont-24h PASS ⇒ 只能表述"会话翻新稳定性 VERIFIED，
  持续播出稳定性 NOT_VERIFIED"。
- GStreamer lane 的 v3 结果与 FF lane 结果**互不替代**（与 W2-BMD-01 §5
  "不把 FFmpeg 认证结果扩展为 GStreamer 硬件认证"同一边界，反向同理）。
- 本文档与工具不改变 v3 冻结语义，不改变任何保护策略，不在窗口前执行。
