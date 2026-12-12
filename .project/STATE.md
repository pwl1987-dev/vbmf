# VBMF Project State

> **唯一动态状态权威（2026-12-10 语义压缩版）**。冻结 Architecture / Contract / ADR 仍是设计权威；
> live `main`、真实代码/测试、BMD evidence 与本文冲突时，先 reconciliation，再改 Runtime。
>
> **历史 ledger 不再复制进本文件**：2026-12-10 之前的 §3 全部条目与旧 §4–§10 见
> `git show c9f84dc:.project/STATE.md`；详细 RCA 见 `docs/superpowers/reports/`、
> `evidence/bmd-10.30.15.10/EVIDENCE-INDEX.md`、`evidence/**`。不清理 Git 历史。
>
> `current-work.yaml` 已于 2026-12-10 退役（避免第二套状态权威）；旧快照见
> `git show c9f84dc:.project/current-work.yaml`。冷启动只读本文件 §3–§4：
> `scripts/agent/state-scope.sh 3-4`。

## 1. Current Phase

**W2 软件面已收口；W2-BMD-01 窗口 A 已执行完毕（2026-12-12，全流程 PASS，生产已恢复基线）；长稳（窗口 B）等 owner 指令。BMD=开发/验证测试机（owner 确认，播出安全仪式不适用）。**

- 产品定位不变：Broadcast Runtime / Fabric；standalone first；与 `media-digital-*` compatible, not dependent；
  Runtime owns truth；Web Console / Control Plane 只观察与命令。
- 本轮 owner 指令（2026-12-11）：W2-BMD-01 实机资格认证与生产就绪收口；不新建 W3/扩张性工作包；
  单 Writer；`main` 唯一开发主线；未授权前不停止/重启生产、不占用 DeckLink、不替换生产制品。
  **同日 owner 确认按已审定的 D1–D5 决策推进**（D1=A FF lane、D2=第一窗口只换 media-agent、
  D3=接受 BMD 1.98.0 候选、D5=窗口内临时 test identity 事后撤销），并将窗口拆为
  A（短程实机+回滚）→ B（正式长稳认证）；窗口时间与现场播出安全确认由 owner 另行给出。
- 已完成：`W0-AUTHORITY-01`、`W0-CODE-01..04`、`W0-AUDIT-01`、`W1-AUDIT-01`、W2 六个 packet、
  W2-BMD-01 预检、FF lane 验收工具 PR-STAB-01-FF v1，以及 **v1.1 终审准入补强**（见 §3）。
- CI（`5023fdb`）：四条 workflow 全绿。media-agent CI 的
  `ffmpeg_rt_01_spawn_failure_does_not_kill_other_live_children` 首跑偶发红一次——两 commit 间
  Rust 零改动、同 SHA 重跑绿，判定为并行执行竞态 flake；**未改 CI 重试语义**（不改验收语义）。
  窗口期若再遇该测试红：先同 SHA 重跑复核，连续两红才按缺陷流程走。
- 当前候选：exact source `fc7abfa`；release binary `e2f88617…958b`（可复现）；gates `8e2736d0…`；
  可部署归档 `bbd0deb7…`；候选 Fastify/Web 镜像已构建但未部署。**终审补强未改任何 Runtime 产品代码，
  候选 binary SHA 不变。**
- **阻塞（2026-12-12 修订）**：owner 确认 **BMD=开发/验证测试机**（protected output
  为合成测试图、参考部署 active_pipelines=0、无下游播出路由）⇒ "窗口起止时间/
  现场播出安全确认"概念不存在。唯一剩余前置 = **owner 开跑指令**；物理前置 =
  真实 SDI 输入信号源（发生器或本卡 output→input 环接；无源 ⇒ 信号项 NOT_RUN，
  churn/cont 资格档无从执行）。工具 fail-closed 结构性保证只在窗口内可运行。
- 不自行宣称 COMPLETE / stability verified；BMD 证据必须绑定 exact commit / binary / Desktop Video / kernel。

## 2. Last Completed

### Wave 0（治理压缩 + 有界代码精简）

| 日期 | 事项 | 结果 / 证据 |
|---|---|---|
| 2026-12-10 | `W0-AUTHORITY-01` | STATE 561KB→14KB；`current-work.yaml` 退役；AGENTS/INDEX/cursor/toolchain/state-scope 更新；`RUNTIME_SESSION_MODEL` 生命周期与 `/health` additive 字段代码对齐；`3b74ea5` CI 9/9 |
| 2026-12-10 | `W0-CODE-01` 折叠 `PipelineController` | 单实现 trait 删除，生命周期并入 `GStreamerPipelineController` 固有 impl；`0cb4014` |
| 2026-12-10 | `W0-CODE-02` `RuntimeEventMapper` | trait → `events::map_upstream` / `map_upstream_for_device` 自由函数；`3f9b45a` CI 9/9 |
| 2026-12-10 | `W0-CODE-03` 诊断注入 + GStreamer 测试车道 | `DiagnosticFaultInjection` → inherent `inject_runtime_stall` + registry 中性闭包；补 `SessionInput.source_ref` 测试初始化；GStreamer SelfTest lavfi 源；rollback 有界收敛；`53e9a48` CI 9/9 |
| 2026-12-10 | `W0-CODE-04` gates 出生产编译面 | `gates = []` + `required-features`；install.sh 分离构建；CI gates × backend 组合；`6959f73` CI 9/9 |
| 2026-12-10 | `W0-AUDIT-01` LeaseManager（不折叠） | owner/release/renew + stale-release 测试；tick 续期先于清扫；TTL 60s / renew 15s / tick 5s；`a6485b4` |

### W1 审计修复包（五路只读审计 → 逐包修复）

| 日期 | 事项 | 结果 / 证据 |
|---|---|---|
| 2026-12-10 | 安全/停机/控制面 DoS | network-only 补 `rpc_bind` fail-closed；SIGTERM drain `internal_mgr` 生产会话（未确认 exit 2）；internal control 30s 总读时限 + panic-safe 连接计数 + spawn 失败闭合；transport spawn 失败不 panic；`68bf10a` |
| 2026-12-10 | 生命周期 fail-closed | start rollback 不再吞 `backend.stop` 错误（保持 Stopping + 资源 + pending handles 可重试）；删除重复 Running/Released 事件；每会话 `released_emitted` 幂等；失败/close/tick 终止均释放 active_sessions；`5193506` |
| 2026-12-10 | 恢复重试 + 证据代际 | recovery monitor 单次 recover 失败不再 Escalate/退出，按预算/backoff 重试；backoff 后再次校验 owner/lease/claim；`signal_revoked` 代际栅栏阻止死子进程的迟到证据洗白预算/覆盖 ManualRequired；`30cfed7` |
| 2026-12-10 | 输出目标独占 | HLS 目录 / RTMP URL 作为排他会话资源；第二会话 start fail-closed（防覆盖 playlist/分片与 HLS 证据串扰）；确认停止/回滚/close 才释放；`e2d65dc` |
| 2026-12-10 | GStreamer stop 确认 + Ready 时序 | `Async/NoPreroll` 有界等待 `current_state==Null` 才算释放；失败保留实例/health/plan 可重试；`on_session_stopped` 仅在 Released 后发布 Ready；`5bcbb3c` |
| 2026-12-10 | 控制面真实性 | Dashboard 陈旧/失败 runtime 不显示为 live；命令 failed/rejected/timeout 显示 classification/detail；ON AIR/HLS 只在 `outputs` 含 hls 时；HLS 不支持/fatal 显式告警；Runtime/Sources 轮询 in-flight 守卫；API body-read 超时归 network(503)、rpc-error/invalid-result 归 failed 非重试、auth DB 故障 503；`0270f08` |
| 2026-12-10 | `/health` FFmpeg 可见性 + 组证据 | `/health` `active_pipelines`/`pipelines` 合并 FFmpeg frame-progress（backend/frames 标注）；组 watchdog SignalVerified 要求帧推进 + PTS 单调；冷/死输入 `NoSignal`；`c7f1219` |
| 2026-12-10 | FFmpeg 进程硬化 | Linux `PR_SET_PDEATHSIG(SIGKILL)` + getppid 竞态检查；reader 线程 spawn 失败 kill/reap 子进程并返回 `StartFailed`；Drop 容忍 poison；`abb2cb9` |
| 2026-12-10 | GStreamer recover 串行化 + bridge 代际 | per-handle in-flight guard（第二个 recover fail fast，RAII 释放）；recover/stop 清理 bridge stats；失败重建清 anatomy；`65ffd10` |
| 2026-12-10 | Lease TTL fail-closed | 不可表示/溢出的 TTL 视为过期（不再回落 now = 永不过期）；health 清扫同谓词；`40abce3` |

### W2 生产资格认证前风险收口（2026-12-10）

| 日期 | 事项 | 结果 / 证据 |
|---|---|---|
| 2026-12-10 | `W2-PROCESS-01` FFmpeg 子进程生命周期 | 根因：`PR_SET_PDEATHSIG` 绑定父**线程**；internal RPC 每连接线程退出即 SIGKILL ffmpeg。修复：单一长生命周期 `ProcessSpawner` 线程执行全部 spawn；`getppid()==1` 改为校验捕获父 PID（覆盖 subreaper）；Drop 终止失败移入 detached reaper 且不阻塞 reader join；reader spawn 失败 kill/reap 回归。真实 RPC→Start→连接线程退出→帧推进/恢复通过；agent SIGTERM/SIGKILL/SIGABRT 均无孤儿。`9fffc42` |
| 2026-12-10 | `W2-LIFECYCLE-01` Starting 取消/有界等待/tick 竞态 | `start_timeout` 有界等待 backend.start（worker 线程）；Starting 接受 stop 意图并返回 `StopPending`；取消标志+generation+pending_starts 栅栏阻止迟到成功发布 Running；资源仅确认 teardown 后释放；tick 排除 Starting/Running/Stopping 等活动 holder 的 reservation 过期；失败/超时保留可观察状态。确定性阻塞 backend/迟到完成/重复 stop/慢启动 tick 测试。`1eafde0` |
| 2026-12-10 | `W2-EVENT-01` GStreamer 多会话身份路由 | `InternalEventIntake` 仍是唯一 destructive drain；新增 identity-scoped non-destructive fan-out（device scope / all scope）+ RAII unsubscribe；单 input watchdog 只收本设备事件；删除 per-watchdog `health_fold`/`agent_state` 写；全局 `AgentStateReducer` 收全量事件并作为唯一 agent_state 派生者；group watchdog 改订阅队列。真实双 SelfTest 会话验证：A 故障不触发 B、停 A 后 B 继续出帧、A 迟到事件不归因 B。`d8a22a8` |
| 2026-12-10 | `W2-EVENT-01a` health 行身份 | 修 `(backend, handle)` 去重：GStreamer 与 FFmpeg 数字 handle 相同时不再丢 FFmpeg 行。`c6c3bca` |
| 2026-12-10 | `W2-BOUND-01` retired 有界 | stop 的 retired tombstone 仅在无 in-flight recover 且 plan 已移除时回收（RecoverGuard drop + stop 末尾）；unknown stop 不再制造永久 tombstone；20 次 create/stop churn 后 retired/recover_plans/instances/recovering 全空。`89016d9` |
| 2026-12-10 | `W2-CI-01` 文档门禁复活 | 从 PR #116 提取仍有效的 anchor/link/FI-08/09 规格修复；`check_docs.py` 全量 PASS（PyYAML 6.0.2，G-DOC-READY）；`requirements-docs.txt` 精确钉版；`doc-consistency` workflow（非 required）跑全量；required `v3-harness-tooling` 增零依赖 links/numbers 门禁。未恢复 PR #116 的旧 STATE/STABILITY 声明。`e960db5` |
| 2026-12-10 | `W2-CANDIDATE` 资格认证候选冻结 | exact commit `fc7abfa`；release `bmd,ffmpeg-backend` binary sha256 `e2f88617…958b`；源归档 sha256 `3410d7e7…b4c5`（原文件未保留；预检重建 `bbd0deb7…`）；记录 Rust 1.98.0 / DV 16.5a1 / kernel 7.0.0-44 / machine-id；生产回滚 `0.1.0-885b766`（binary `564a6d95…`）。**未部署、未占 DeckLink、未跑长稳**。见 `evidence/bmd-10.30.15.10/2026-12-10-w2-candidate/CANDIDATE.md` |
| 2026-12-10 | `W2-AUDIT-02` 独立复审修复 | spawn 失败只重建 BrokenPipe spawner（不再误杀全部 FFmpeg 子进程）；GStreamer bus thread join 有界 2s（失败保留实例）；gates 补全局 reducer（E2 不假失败）；nil 身份故障保留 supervisor fallback；事件订阅队列有界 4096 + drop 计数；canceled start 补 Releasing→Released 粗态；required docs 门禁增 FI-id 覆盖；FI 范围/清单补齐。`0736961` `95b89e1` `7a04d4e` `fc7abfa` |
| 2026-12-11 | `W2-BMD-01` 预检 | 候选源码归档原文件缺失 → 从 exact commit 重建 `bbd0deb7…`（1,925 文件逐文件与 BMD 树一致，embedded `fc7abfa…`）；release binary 独立重建仍为 `e2f88617…`（可复现）；gates `8e2736d0…`；回滚 `0.1.0-885b766`/`564a6d95…` 完整。生产只读盘点：agent PID 1089012、`/health Ready devices=3 active_pipelines=0`、无设备 fd/媒体子进程；控制面 `8b68f7b4` + 2 ops 修改，DB 17.11、命令全 terminal、无活跃会话。无硬件隔离冒烟：network-only 启停、RTMP source/recovery/teardown、隔离 Fastify+Web+DB+候选 agent 的 start→RTMP→HLS→Capturing→stop→released 全 PASS。候选 Fastify/Web 镜像已构建未部署。发现 v3 GStreamer-vs-FFmpeg lane 冲突（见 §8/§9）。`PREFLIGHT.md`/`WINDOW-PLAN.md` |
| 2026-12-11 | `W2-BMD-01` FF lane 验收工具（PR-STAB-01-FF v1，D1=A 实现） | 新增 `r64-probe/{run-long-ffmpeg-v1.sh,r64-stability-ffmpeg-v1.sh,collect-long-ffmpeg-v1.py,analyze-long-ffmpeg-v1.py,test_analyze_long_ffmpeg_v1.py,FFMPEG-LANE-V1.md}`；v3 冻结链字节不动。阈值逐字拷贝 v3；lane 映射=每 cycle 完整会话生命周期（生产组合无 switch plane，wire 实测 `program_switch:null`）+ 双面活性门（health HTTP + runtime JSON-RPC p99≤50ms）+ REQUIRED 拓扑 pin。真机线协议验证（隔离端口 18080/18051、零媒体启动）：生产组合可引导/可查询/干净退出，capabilities 恒 unknown ⇒ 授权输入=`ports[].direction=="input"`（恰 2 个 SDI UUID，发现逻辑已修并离线重放 PASS）。fail-closed 矩阵 7/7 拒绝路径实测，生产 PID/健康全程不变。analyzer 单测 22/22（macOS+BMD 双端）。CI v3-harness-tooling 扩展覆盖 FF 文件。**未执行任何资格档；窗口未授权。**见 `evidence/bmd-10.30.15.10/2026-12-11-ffmpeg-lane-tool/` |
| 2026-12-12 | `W2-BMD-01` 开窗前时序修订（owner 复核指令）+ 测试机定性 | owner 确认 **BMD=开发/验证测试机**（播出安全仪式删除）；`install.sh --no-activate` staged/promote 分离 + wrapper/driver 端口门 fail-closed（ss 缺失/失败=拒绝）；installer 负例矩阵 53/53（AIOS-DEV-01 GNU/Linux）+ 端口门矩阵 11/11 入 CI；WINDOW-PLAN §5 端口状态机/§10 预算 66–67h/§11 十五项核对表。`18bd2da`+`63ae3eb` |
| 2026-12-12 | **`W2-BMD-01` 窗口 A 执行（短程实机+回滚）** | **全流程 PASS，生产已恢复基线**（current→885b766、env/HLS sha 级还原、runner 复位）。备份四门绿；staged 安装（重建 binary 第三次复现 `e2f88617…`）→六环→显式 promote；**probe r3 PASS**（拓扑钉扎 devices=3/2 子进程/frames=527/protected 全程一致）+ smoke/cont-smoke 均 `SMOKE_PASS_NOT_QUALIFICATION`；systemd 候选矩阵：生命周期 executed→Capturing(6s)→released(1 poll)、HLS 隔离产出、SIGKILL 零孤儿自愈、双向回滚两向端口门+provenance 全过。**首验暴露并修复 5 处工具缺陷（a80c0e0/740956d/f876ed5/bfcc560，资格档执行前）**：RESP_LAST 子 shell、占位租约 65s 等待、protected cmdline 归一化、斜率门 1800s 有效窗、浸泡窗=sessions_active==1；反例 40→45。实测事实：Alpha-1 单输出承诺（单路 25fps=设计形态）、input A 有信号/**input B 无信号**（测试台）、无信号输入释放后 Degraded→**ManualRequired**(~30s，诚实告警，重启清除，**F8 裁决请求**)、D5 Web 旅程 NOT_RUN。证据 `evidence/bmd-10.30.15.10/2026-12-12-w2-bmd-01-windowA/`；备份 `/var/backups/vbmf-w2-bmd-01-20261212T085937`（保留 7 天） |


### 历史基线（不得继承为当前验收）

| 日期 | 事项 | 结果 / 边界 |
|---|---|---|
| 2026-11-27 | PR-STAB-01 v3 ladder | 2h / 8h / 24h 全 PASS；绑定 Runtime `8b68f7b4` / binary `c569aca7` / Desktop Video `16.5a1` / kernel `7.0.0-44-generic`。**仅对该四元组成立；当前 main 已前进，绑定失效** |
| 2026-11-27 | WCO-01 operator UI | `4188981`（PR-STAB 账本）/ `51359bf`（WCO-01A/B/C） |
| 2026-12-10 | 旧 M0 文档工作保全 | PR #116 `feat/m0-doc-gate-required-context`（tip `c3e59d5`）与本地 stash 双份保全；未合并、未修改、未关闭 |

## 3. Current Task

**W2-BMD-01 终审准入检查完成（FF lane v1.1）；owner 已确认 D1–D5；窗口 A 等 owner 给时间+现场确认，长稳未运行。**

已核验（本轮终审准入，工具文件改动，**Runtime 产品代码零改动、候选 binary SHA 不变**）：
- local = origin/main = GitHub live 见 §5；工作树 clean；candidate code `fc7abfa`，产品代码与 main 零差异。
- 候选 release binary `e2f88617…` 从 exact 源码树独立重建可复现；gates `8e2736d0…`；
  源归档 `bbd0deb7…`。
- BMD 生产 agent `0.1.0-885b766` PID 1089012，`/health Ready devices=3 active_pipelines=0`，
  无 `/dev/blackmagic` fd、无 ffmpeg/gst 子进程；控制面/DB 无活跃命令/会话。
- 无硬件隔离冒烟全部 PASS（见 `2026-12-11-w2-bmd-01-preflight/`）。

**v1.1 终审准入补强（2026-12-11，owner 授权的必要验收工具补强）**：
- 核查结论 A：v1 只有 churn 负载（每 cycle 完整生命周期）⇒ 只能证明会话翻新稳定性，
  **不能证明持续播出稳定性**。补齐 `cont-*` 连续媒体档（同一 session 持续整个 rung；
  计划外重启/换身/帧停滞记 `continuity-events.jsonl` 即 FAIL，统计窗绝不重置；
  连续 24h 与 churn 阶梯结论分开表述）。
- 核查结论 B：v1 collector 只记 ffmpeg 子进程数量。补齐 `ff-children.csv` 逐身份
  （`(pid,start_time)`，PID 重用不并系列）RSS/状态/fd 系列、`ff_tree_rss_kb` 进程树列、
  `protected_alive` 中途存活列；analyzer 新增 ff4（子进程资源：树斜率≤1.0MB/h 于
  10 样本滚动均值、逐身份 +50MB 非单调、僵尸 ≤1 采样、连续档身份跨全窗）与
  ff5（连续性五门）。**全部新阈值在资格测试前固定于 `FFMPEG-LANE-V1.md §7`**。
- 反例测试 40 例 ALL PASS（22 churn 原例 + 18 新例：假存活/帧停滞/采样空洞/PID 重用/
  进程中途重建/僵尸不回收/树泄漏/时长不足/protected 中途失联/故障恢复换身等，无硬件合成）。
- **修复 v1 预存 bug**：wrapper 对资格档 export `MODE=$RUNG`（2h/8h/24h/smoke）而 driver
  只认 `probe|rung` ⇒ 资格档此前无法端到端执行（此前 BMD 仅实跑过 probe 与线协议验证，
  bug 潜伏未爆）。已修：driver 接受任意非 probe/continuous 的 MODE 为 churn 档；
  连续档 `MODE=continuous` + `CONT_SECONDS`。
- WINDOW-PLAN.md 有界修正（§0-8/9、§1.2-7 备份校验阻止、§2-0 runner 让位、§3 现场信号确认、
  §4.4 staging 字节核对、§5 readiness 实际状态、§5.1 HLS 隔离输出、§5.2 cgroup 身份清理、
  §6.4 停止→确认→切换→启动、§7.2 cont 执行序、§10 双窗口时长）。

未执行 / 阻塞：
- **窗口 A（短程实机+回滚）已于 2026-12-12 执行完毕（PASS，见 §2 末行）**；
- churn 2h/8h/24h、cont-24h 资格档未执行 ⇒ **窗口 B 等 owner 指令**（真实 ≈66–67h；
  driver 每 rung 自含 65s 占位租约等待，已计入预算）；
- D5 Web Console 临时身份未落地（better-auth 无开放注册面）⇒ Web 旅程 NOT_RUN，
  窗口 B 前落地或维持；
- **F8 裁决请求（新增，实测依据）**：无信号输入在会话释放后 Degraded→ManualRequired
  （~30s，诚实告警、重启清除）是否为期望语义，待 owner 拍板。
- FF lane churn 阶梯资格档在 BMD 上从未端到端执行过（此前 MODE bug；已修，但
  smoke 链路真机验证也留窗口 A 首项执行）。

**开窗前执行时序修订（2026-12-12，owner 复核 WINDOW-PLAN 后指令关闭两处缺陷）**：
- 缺陷 1（安装/切换时序）：`ops/standalone/install.sh` 落成后自动切 current，
  WINDOW-PLAN §4.4 声称的"切 current 之前字节核对"不成立。修复：新增
  `--no-activate` 阶段安装（落成版本目录后不触碰 current，默认行为不变）；
  开窗序改为 非激活安装 → sha256/provenance 校验 → `switch-current.sh` 显式
  promote（脚本自带 provenance 复核，任何不符拒绝切换、current 不变）。
- 缺陷 2（端口争用时序）：§5/§6 结束时 systemd 候选服务持 8080/50051，而 harness
  preflight 要求端口空闲，无显式过渡。修复：WINDOW-PLAN §5 端口所有权状态机
  （FREE⇄CANDIDATE，每次转换 停止→确认释放→启动→确认就绪）+ §5.0 工具链真机
  首验提前到 promote 后、systemd 首次启动前（端口天然 FREE）+ §7.2 窗口 B 准入序；
  同时把 wrapper/driver 端口门从"ss 缺失即静默跳过"收紧为 fail-closed（无法验证
  端口空闲 ⇒ 拒绝；BMD 行为不变）。
- 隔离负例证据：installer 矩阵 53/53（AIOS-DEV-01 GNU/Linux 实测：staged 成功不切
  current、promote 篡改拒绝不切换、staged 构建失败无残留、双向回滚）；端口门矩阵
  11/11（macOS：:8080/:50051 v4/IPv6 占用拒绝、ss 缺失/失败 fail-closed、无关端口
  放行、wrapper+driver 双层各自验证）。两者已接入 CI `v3-harness-tooling`。
- WINDOW-PLAN 同步修订：§4 staged 流程、§5 状态机+§5.0 首验、§7.2 准入序、
  §10 窗口 B 预算统一 ≈66–67h 真实 wall-clock（churn 实测 ≈41h + cont-24h 24h，
  34h 仅 target 之和）、新增 §11 窗口 A 执行前最终核对表（15 项 GO/NO-GO）。
- **改动边界**：v3 冻结链五文件字节不动；FF v1.1 判据三文件（collector/analyzer/
  analyzer 测试）字节不动；产品 Runtime 零改动；候选 binary SHA 不变。

**验收**：每包独立 commit/push；BMD 软件矩阵 + 无硬件隔离证据已入
`evidence/bmd-10.30.15.10/2026-12-11-w2-bmd-01-preflight/`；exact-HEAD CI 以最新 HEAD 为准（见 §7）。


## 4. Next Task

1. **owner 指令启动窗口 B（正式长稳认证）**：真实 wall-clock ≈66–67h（churn rung
   实测 ≈41h + cont-24h 24h；34h 仅 target 之和）。按 WINDOW-PLAN §7.2 准入序：
   备份复核 → §2 停止顺序（runner 离线+释放门）→ protected 探针重建 → promote 候选 →
   端口 FREE 才 rung —— probe→smoke→cont-smoke→2h→8h→24h→cont-24h
   （churn 与持续运行结论分开表述）；结束后回滚或正式发布裁决。
2. 窗口 B 前置（非阻塞）：D5 临时身份落地（或 Web 旅程维持 NOT_RUN）；
   F8 裁决（ManualRequired 升级语义）建议随窗口 B 指令一并给出。
3. 残余架构裁决不变：受控 force-release、GStreamer HLS start-number/ENDLIST、
   control-plane/doc-consistency required 升格、PR #116 parked。
4. 残余架构裁决不变：受控 force-release、GStreamer HLS start-number/ENDLIST、control-plane/
   doc-consistency required 升格、PR #116 parked。未获窗口前不启动。


## 5. Canonical HEAD

- 预检写入时 live `main` = `92adad9`（W2 最终 CI 记录）；candidate code = `fc7abfa`；
  本轮 W2-BMD-01 预检证据/STATE 为一个 docs-only 收尾 commit（以 `git log -1 -- .project/STATE.md` 为准）。
- 本轮代码起点 `9fffc42` 前的 `b0dbe22`；W1 起点 `c9f84dc`。
- 工作树：干净（PR #116 旧改动在 `stash@{0}` 与远端分支双份保全）。
- required contexts（分支保护实际值，8 个）：`rust-format`、`rust-test-matrix`、`rust-clippy`、
  `hardware-test-compile`、`architecture-portability`、`gstreamer-build`、`session-lifecycle`、
  `v3-harness-tooling`。`control-plane` 会跑但当前不阻塞合并；`doc-consistency` 为新增非 required lane。
  无 required PR review；`enforce_admins=false`；direct push 技术上允许，但 push 前必须本地验证、push 后必须核对 exact-HEAD CI。


## 6. Current Authority

- Repository：`pwl1987-dev/vbmf`；canonical/default branch = `main`；禁止 destructive reset / force push / 历史重写。
- 设计 Authority：冻结 `docs/architecture/`（V0.2 / Contract / ADR）、`docs/architecture/DOCUMENT_STATUS_MODEL.md`。
  文档与代码冲突时，先按代码取证并回改文档；改 frozen Contract 须 assigned packet + 协调者审查。
- 动态 Authority：本文件。`AGENTS.md` 只保留入口/纪律；`current-work.yaml` 已退役。
- BMD：`lytv@10.30.15.10`；生产 standalone agent = `/opt/vbmf/current`（`0.1.0-885b766`，
  PID 1089012，2026-09-29 安装）；Control Plane = docker compose `/home/lytv/main-20261124`
  （HEAD `8b68f7b4` + 2 个本地 ops 修改），`ops-*` 容器 healthy。当前 `/health` = `Ready`、
  devices=3、active_pipelines=0；无 ffmpeg/gst 子进程、无 `/dev/blackmagic` fd
  ⇒ DeckLink 当前未被生产占用。控制面 DB：17.11、11 条 command 全 terminal、4 auth user、0 session。
- 验证环境：BMD `/home/lytv/vbmf-check/media-agent`（源码副本，非 git；预检后已恢复 candidate 版本）；
  `CARGO_HOME=/home/lytv/.cargo`、`RUSTUP_HOME=/home/lytv/.rustup`。macOS 不能完整编译 BMD/GStreamer 组合。
- W2 候选：源码 `git archive fc7abfa` → `/home/lytv/vbmf-candidate-fc7abfa`；可部署归档
  `/home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz`（sha256 `bbd0deb7…`，embedded
  `fc7abfa…`）；release binary `/home/lytv/vbmf-candidates/fc7abfa/bin/media-agent`
  （`e2f88617…`，未安装、未替换 `/opt/vbmf/current`）；gates `8e2736d0…`；候选 Fastify
  `f1efe8d7…` / Web `c42cbc68…`（未部署）。原始归档 `3410d7e7…` 文件未保留，已由内容/构建复现验证。
- Writer：本会话 = 唯一活跃 Writer。证据：无其他 git worktree；PR #116 自 2026-11-28 起无更新；
  BMD 无活跃 VBMF 构建/媒体子进程；`/opt/vbmf-dev/repo` 与 `main-20261124` 的本地修改为历史 ops 保育，
  预检未触碰。PR #116 属 parked artifact，不视为 Writer；不合并、不关闭、不改写其分支。


## 7. Verification Level

> 口径：`已实现 ≠ 软件验证 ≠ CI 验证 ≠ BMD Runtime 验证 ≠ DeckLink 硬件验证 ≠ 长期稳定性验证`。
> 不把旧版本 BMD 结果继承到当前 main。

| 验证面 | 当前结论 | 边界 / 证据 |
|---|---|---|
| 代码实现 | `fc7abfa` 含 Wave 0 + W1 + W2 | 见 §2 提交链 |
| 软件验证 | PASS（候选变更范围 + 可复现构建） | BMD：mock 591 / ffmpeg 416（2 ignored）/ gstreamer 419；clippy/fmt/ARCH/gates；真实 FFmpeg lifecycle；双 GStreamer SelfTest；docs 全量。release binary 从 exact 源码独立重建 = `e2f88617…` 字节相同。 |
| GitHub CI | PASS @ `92adad9`（candidate code `fc7abfa`） | media-agent 7 + `v3-harness-tooling` + `control-plane` + `doc-consistency` = 10/10；预检 docs commit 推送后另行核对 |
| BMD Runtime（当前候选） | **SHORT REAL-MACHINE PASS（窗口 A）/ 生产已恢复基线** | systemd 候选部署+readiness+会话生命周期+HLS 隔离+SIGKILL 自愈+双向回滚全 PASS（2026-12-12 窗口 A）；生产仍 `0.1.0-885b766` Ready |
| DeckLink 硬件（当前候选） | **窗口 A 短程 PASS**（input A 真实帧 ~25fps；input B 无信号登记） | probe r3 frames=527、状态轨迹 Starting→Capturing、SIGKILL 零孤儿；长稳未跑 |
| 长期稳定性（当前候选） | **NOT_VERIFIED** | churn 2h/8h/24h + cont-24h 资格档未跑（窗口 B 等 owner）；工具链已真机首验（probe/smoke/cont-smoke PASS） |
| PR-STAB-01 历史 | 2h/8h/24h 全 PASS（历史事实） | 只绑定 `8b68f7b4` / `c569aca7`（`bmd,gstreamer` debug）/ DV `16.5a1` / kernel `7.0.0-44`；不得表述为当前候选稳定 |


CI 事实记录：
- `92adad9`（W2 最终 HEAD，candidate code `fc7abfa`）：media-agent CI 7/7 job success
  + `v3-harness-tooling` success + `control-plane` success + `doc-consistency` success（10/10）。
- W2-BMD-01 预检证据/STATE 为 docs-only commit；推送后必须核对 exact-HEAD CI（预期 10/10）。
- `efbccf2`（W2 收口）：同上 10/10；`e960db5`（W2 初版收口）：10/10。
- 历史：`3f9b45a`、`53e9a48`、`6959f73`、`a6485b4`、`a164062` 各自 exact-HEAD 9/9 success；
  `65ffd10` 的 gstreamer-build 曾在 `actions/checkout` 因 BMD runner 访问 GitHub 超时失败
  （GnuTLS recv error -110 / curl 28，构建未开始），属基础设施失败。


补充事实：
- 历史 RSS 根因 = 闭源 Blackmagic Desktop Video SDK 每帧泄漏（≈16.3 B/帧），DV `16.5a1` 把 live 斜率
  `+5.97MB/h → +0.066MB/h`（24h 终段）。这是历史结论，当前 main 未重跑。
- `Starting` 取消/有界等待已由 W2-LIFECYCLE-01 修复；剩余缺口 = fail-closed stop 无 force-release、
  GStreamer hlssink2 无 start-number、operator stop 不写 ENDLIST：见 §8/§9。


## 8. Risks / Blockers

1. **v3 长稳 lane 冲突（Critical，最高）**：`r64-probe/run-long-v3.sh` 固定 `bmd,gstreamer`
   debug + diagnostic auto-start，不能绑定生产 `bmd,ffmpeg-backend` release `e2f88617`；
   历史 v3 也是 `bmd,gstreamer` debug（`c569aca7`），并非生产 binary。GStreamer v3 结果不得
   扩展为 FFmpeg 生产 binary 的稳定性证据。D1 裁决前不得启动 2h/8h/24h。
2. **BMD 生产漂移 / 窗口**：生产 agent `0.1.0-885b766` + Control Plane source `8b68f7b4` + 旧
   Fastify/Web 镜像 ≠ 候选 `fc7abfa`。部署候选必须按 PR-01B provenance 六环链；窗口需 owner
   授权并重建 protected device-2 基线（历史 PID 已不存在）。
3. **候选控制面/Web 未部署**：候选 Fastify `f1efe8d7…` / Web `c42cbc68…` 已构建，但生产仍是旧
   镜像；只替换 media-agent 时 Web Console 旅程验证的是旧控制面。D2 决定是否/何时替换。
4. **Rust 工具链 Authority 差异**：BMD 候选 `1.98.0`，CI runner Authority `1.98.1`，仓库无
   `rust-toolchain.toml`；未擅自重建。D3 决定接受或重建。
5. **源归档原文件缺失**：`3410d7e7…` 原文件未保留；重建 `bbd0deb7…` 内容/构建复现已验证，
   部署记录必须使用新哈希，不得伪造原哈希。
6. **Web Console 凭据**：生产 4 auth user/0 session；浏览器旅程需 owner 提供一次性 operator
   API key/session 或授权创建临时 test identity。D5。
7. **protected output 基线缺失**：历史 PID 992634/5725 均不存在；窗口内必须用真实
   `gst-launch … decklinkvideosink device-number=2` 重建并记录 PID/argv/owner/设备/连续性，
   不得伪造。
8. **真实 SDI 信号未知**：历史 2026-08-26 曾记录三卡 0 buffer；当前无媒体会话，窗口内先探测；
   无信号项登记 NOT_RUN，不得用 SelfTest 冒充真实硬件。
9. **健康语义文档/测试冲突**：`Degraded` 在最后一会话释放后保持（现有单测
   `released_with_degraded_pending_keeps_degraded` 有意如此），ops 文档写“会话归零回落”；
   未改代码。建议保留 fail-closed 语义并修正文档，待 owner 裁决。
10. **fail-closed stop 无 force-release**：backend.stop 永久不可确认时只能重启 agent/人工介入；
    受控 force-release API 属产品/安全决策（本轮明确不新增危险 API）。
11. **backend.start 永久 hung**：`start_timeout` 有界返回并登记 `StopPending`，资源保持在 Starting；
    materialize/instantiate 仍为进程内同步快速路径。若 backend.start 永不返回，停止无法完成，
    需 agent 重启（不释放资源给新会话）。
12. **GStreamer HLS 连续性缺口**：hlssink2（1.28.2）无 start-number；生产 HLS lane 已走 FFmpeg。
13. **operator stop 不写 ENDLIST**：live 语义如此；回放/VOD 场景需显式产品决策。
14. **Control Plane / 全量 doc-consistency 不在 required context**：required 化需 owner 分支保护变更。
15. **PR #116 parked**：分支保留、不合并/不改写；旧 STATE/STABILITY 声明未恢复。
16. **闭源 DeckLink SDK 黑盒 / direct push / 事件订阅队列**：DV 升级可改变泄漏/时延；稳定性
    证据绑定四元组；分支保护无 required PR review；订阅队列已为有界 4096 + drop 计数。


## 9. Verification Debt

- **当前候选（`fc7abfa`）的长稳 ladder**：**NOT STARTED / D1 BLOCKED**。v3 runner 只绑定
  `bmd,gstreamer` debug diagnostic，不能绑定生产 `bmd,ffmpeg-backend` release `e2f88617`；
  owner 需先裁决 lane。未完成前不得写 stability verified。
- **BMD 部署候选**：`fc7abfa` 的生产部署、rollback/forward、provenance 六环链；候选/回滚制品已核验，
  未安装。执行清单见 `2026-12-11-w2-bmd-01-preflight/WINDOW-PLAN.md`。
- **DeckLink live smoke**：授权窗口内验证输入/输出、真实音视频、SRT/切换/故障恢复；不得与生产争用。
  当前 **NOT_RUN**（硬件未打开）。
- **protected output 基线**：历史 PID 已不存在；窗口内用真实 `gst-launch … device-number=2` 重建并
  记录 PID/argv/owner/设备/连续性。当前 **NOT_RUN**。
- **Web Console 浏览器旅程**：隔离 Web 镜像静态 200；生产浏览器登录/命令/重连未跑（无 operator 凭据）。
  需 D5。
- **健康语义 F8**：ops 文档“Degraded 会话归零回落”与现有单测 `released_with_degraded_pending_keeps_degraded`
  冲突；未改代码，待 owner 裁决。
- **工具链 F3**：候选 1.98.0 vs CI Authority 1.98.1；需 D3 接受或重建。
- **源归档 F4**：原 `3410d7e7…` 文件未保留；重建 `bbd0deb7…` 已验证，部署记录用新哈希。
- **候选控制面/Web**：镜像 `f1efe8d7…` / `c42cbc68…` 已构建，未部署；D2 决定窗口范围。
- **force-release / 永久 hung backend**：受控 force-release 的产品/安全裁决；当前仅 StopPending + 重启。
- **GStreamer HLS 连续性**：自定义 playlist publisher 或统一到 FFmpeg lane 的产品裁决。
- **ENDLIST 语义**：operator stop / graceful shutdown 的播放列表收尾。
- **control-plane / 全量 doc-consistency 升格 required**：需 owner 分支保护变更。
- **PR #116 分支**：保留 parked；有效修复已提取，不合并/不改写。
- ~~W2-BMD-01 预检~~ **DONE（2026-12-11）**：候选归档/二进制复算与可复现构建；无硬件隔离
  network-only/gates/控制面旅程 PASS；生产只读盘点；窗口清单完成。证据
  `evidence/bmd-10.30.15.10/2026-12-11-w2-bmd-01-preflight/`。

- ~~Starting 取消~~ **DONE（W2-LIFECYCLE-01）**：stop 可记录取消、有界等待、迟到成功不发布 Running。
- ~~tick 预留过期与 start 竞态~~ **DONE（W2-LIFECYCLE-01）**：活动 phase 从 expiry 排除。
- ~~GStreamer 多会话 intake/agent_state~~ **DONE（W2-EVENT-01）**：单 drain + identity fan-out + 单全局 reducer。
- ~~`retired` 有界化~~ **DONE（W2-BOUND-01）**：recover-idle 回收；churn 测试为空。
- ~~文档门禁~~ **DONE（W2-CI-01）**：`check_docs.py` 全量 PASS；required 零依赖子集 + 非 required 全量 lane。
- ~~CI 完整性~~ — **CLEARED（2026-12-10）**：`efbccf2` exact-HEAD 10/10 success；BMD media runner 的
  GitHub checkout 间歇超时仍按基础设施问题 rerun，不降级代码门禁。

## 10. Task Queue

| 顺序 | Packet | 状态 | 准出 |
|---|---|---|---|
| 1 | `W0-AUTHORITY-01` Authority 对账 + STATE 压缩 | DONE | `3b74ea5` CI 9/9 |
| 2 | `W0-CODE-01` 折叠 `PipelineController` | DONE | BMD 全组合 check/test/clippy PASS |
| 3 | `W0-CODE-02` `RuntimeEventMapper` → 自由函数 | DONE | `3f9b45a` CI 9/9 |
| 4 | `W0-CODE-03` 诊断注入 + GStreamer 测试车道 | DONE | `53e9a48` CI 9/9；gstreamer 全量恢复 |
| 5 | `W0-CODE-04` gates feature-gating + CI | DONE | `6959f73` CI 9/9 |
| 6 | `W0-AUDIT-01` LeaseManager 证据审计 | DONE（不折叠） | owner/release/renew/tick 顺序证据 |
| 7 | `W1-AUDIT-01` 五路审计 + 分包装修复 | DONE | 见 §2；残余见 §8/§9 |
| 8 | `W2-PROCESS-01` FFmpeg 子进程生命周期 | DONE | `9fffc42`；真实 RPC/进程死亡回归 |
| 9 | `W2-LIFECYCLE-01` Starting 取消/有界等待/tick 竞态 | DONE | `1eafde0`；确定性并发测试 |
| 10 | `W2-EVENT-01` GStreamer 多会话身份路由 | DONE | `d8a22a8` + `c6c3bca`；双 SelfTest 回归 |
| 11 | `W2-BOUND-01` retired 有界 | DONE | `89016d9`；churn 集合为空 |
| 12 | `W2-CI-01` 文档门禁 | DONE | `e960db5`；全量 docs PASS + CI lane |
| 13 | `W2-BMD-01` 预检（制品/环境/隔离冒烟/窗口清单） | DONE | `2026-12-11-w2-bmd-01-preflight/`；生产未动 |
| 14 | `W2-BMD-01` FF lane 验收工具 v1.1（终审准入补强：连续媒体档 + 子进程资源判据 + MODE bug 修复） | DONE | 40 例反例 ALL PASS；阈值冻结于 FFMPEG-LANE-V1 §7；Runtime 零改动；CI 以本 HEAD 为准 |
| 15 | `W2-BMD-01` 实机窗口 A（部署/短程/回滚/恢复） | **DONE（2026-12-12）** | 全流程 PASS；证据 `2026-12-12-w2-bmd-01-windowA/`；首验 5 处工具缺陷修复（a80c0e0/740956d/f876ed5/bfcc560）；生产恢复基线 |
| 17 | `W2-BMD-01` 开窗前执行时序修订（staged 安装/promote + 端口 fail-closed + WINDOW-PLAN §5 状态机/§11 核对表/§10 预算 66–67h） | DONE | installer 矩阵 53/53（GNU/Linux）+ 端口门 11/11；v3 链与 FF 判据字节不动；Runtime 零改动；CI 以本 HEAD 为准 |
| 18 | `W2-BMD-01` 实机窗口 B（正式长稳认证 §7.2） | BLOCKED | 等 owner 指令（真实 ≈66–67h）；前置：D5 临时身份落地或 Web 维持 NOT_RUN；F8 裁决建议随令给出 |
| 16 | 长稳 lane 裁决（GStreamer v3 vs FFmpeg lane） | RESOLVED | D1=A（2026-12-11 owner 确认）；执行 WINDOW-PLAN §7.2 |
| — | Backlog：force-release / GStreamer HLS / ENDLIST / control-plane required / 全量 docs required | BACKLOG | 产品/架构/owner 裁决 |


## 11. Next Window Handoff

1. `git fetch`；核对 `git rev-parse HEAD`、`origin/main`、GitHub live main 三者一致；若 live main 有新 commit，
   只 reconcile 新 commit，不重读整份历史。
2. 读本文件 §3–§4（`scripts/agent/state-scope.sh 3-4`）。不要读 `current-work.yaml`（已退役）。
3. 先读 `evidence/bmd-10.30.15.10/2026-12-11-w2-bmd-01-preflight/PREFLIGHT.md`、
   `WINDOW-PLAN.md` 与 **`2026-12-12-w2-bmd-01-windowA/WINDOW-EXECUTION.md`**。
   BMD=开发/验证测试机（owner 确认）；窗口 A 已 PASS；**窗口 B（§7.2 长稳资格档）
   未获 owner 指令前不运行任何 rung**；rung 期间 runner 保持停用、rung 结束按 §8 恢复生产。
4. **D1 未裁决前不要运行 `r64-probe/run-long-v3.sh`**：它只构建/运行 `bmd,gstreamer` debug
   diagnostic，不能绑定生产 `e2f88617` FFmpeg release；不得用其结果替代生产 binary 稳定性。
5. 候选制品：source `fc7abfa`、release `e2f88617…`、gates `8e2736d0…`、归档 `bbd0deb7…`、
   候选 Fastify `f1efe8d7…` / Web `c42cbc68…`。生产回滚 `0.1.0-885b766` / `564a6d95…`。
   **窗口内部署必须用 `install.sh --no-activate` + `switch-current.sh` 显式 promote**：
   `ops/standalone/{install.sh,switch-current.sh}` 须与 main exact-HEAD sha256 一致
   （候选工作区 fc7abfa 里的旧副本没有 `--no-activate`，不得沿用）；8080/50051 遵守
   WINDOW-PLAN §5 端口状态机（harness rung 只在 FREE 执行）。
6. 无硬件验证可继续用隔离端口（如 `18080/18051/19351`）与隔离 compose；不得替换生产
   `/opt/vbmf/current`、不得改 `/home/lytv/main-20261124`、不得动 `/opt/vbmf-dev/repo`。
7. 不合并/不关闭/不改写 PR #116；不清理 Git 历史；不 force push；不新建临时开发分支。
8. 收工前更新本文件 §2/§3/§5/§7/§8/§9/§10，并报告：改动、验证级别、CI run、未验证项、live HEAD、working tree。


---

**History anchors**：`git show c9f84dc:.project/STATE.md`（2026-12-10 前完整 ledger）·
`docs/superpowers/reports/2026-11-25-pr-stab-01-sdk-leak-attribution.md`（RSS RCA）·
`evidence/bmd-10.30.15.10/EVIDENCE-INDEX.md`（硬件/长稳证据索引）·
`evidence/bmd-10.30.15.10/2026-12-10-w2-candidate/CANDIDATE.md`（W2 候选/回滚/未验证项）·
`evidence/bmd-10.30.15.10/2026-12-11-w2-bmd-01-preflight/`（预检/窗口清单/实测日志）。

