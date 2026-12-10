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

**W2 生产资格认证前风险收口已完成软件面；BMD 资格认证候选冻结，部署/长稳仍待 owner 窗口。**

- 产品定位不变：Broadcast Runtime / Fabric；standalone first；与 `media-digital-*` compatible, not dependent；
  Runtime owns truth；Web Console / Control Plane 只观察与命令。
- 本轮 owner 指令（2026-12-10）：W2 优先收口生产生命周期、资源所有权、故障恢复、状态真实性；单 Writer；
  `main` 唯一开发主线；禁止 force push / 历史重写 / 新建临时开发分支。
- 已完成：`W0-AUTHORITY-01`、`W0-CODE-01..04`、`W0-AUDIT-01`、`W1-AUDIT-01`、W2 六个 packet。
- 当前候选：exact commit `fc7abfa`，软件门禁/回归通过，BMD 候选 binary 已构建冻结（未部署）。
- 下一步：`W2-BMD-01` 需 BMD 独占窗口与受保护输出基线；未获窗口前不停止/重启生产、不改 harness 口径。
- RD-01A 功能实现不在本轮队列；改 frozen Contract 须 assigned packet + owner/协调者审查。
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
| 2026-12-10 | `W2-CANDIDATE` 资格认证候选冻结 | exact commit `fc7abfa`；release `bmd,ffmpeg-backend` binary sha256 `e2f88617…958b`；源归档 sha256 `3410d7e7…b4c5`；记录 Rust 1.98.0 / DV 16.5a1 / kernel 7.0.0-44 / machine-id；生产回滚 `0.1.0-885b766`（binary `564a6d95…`）。**未部署、未占 DeckLink、未跑长稳**。见 `evidence/bmd-10.30.15.10/2026-12-10-w2-candidate/CANDIDATE.md` |
| 2026-12-10 | `W2-AUDIT-02` 独立复审修复 | spawn 失败只重建 BrokenPipe spawner（不再误杀全部 FFmpeg 子进程）；GStreamer bus thread join 有界 2s（失败保留实例）；gates 补全局 reducer（E2 不假失败）；nil 身份故障保留 supervisor fallback；事件订阅队列有界 4096 + drop 计数；canceled start 补 Releasing→Released 粗态；required docs 门禁增 FI-id 覆盖；FI 范围/清单补齐。`0736961` `95b89e1` `7a04d4e` `fc7abfa` |

### 历史基线（不得继承为当前验收）

| 日期 | 事项 | 结果 / 边界 |
|---|---|---|
| 2026-11-27 | PR-STAB-01 v3 ladder | 2h / 8h / 24h 全 PASS；绑定 Runtime `8b68f7b4` / binary `c569aca7` / Desktop Video `16.5a1` / kernel `7.0.0-44-generic`。**仅对该四元组成立；当前 main 已前进，绑定失效** |
| 2026-11-27 | WCO-01 operator UI | `4188981`（PR-STAB 账本）/ `51359bf`（WCO-01A/B/C） |
| 2026-12-10 | 旧 M0 文档工作保全 | PR #116 `feat/m0-doc-gate-required-context`（tip `c3e59d5`）与本地 stash 双份保全；未合并、未修改、未关闭 |

## 3. Current Task

**W2 软件整改已收口（6 packets）；资格认证候选冻结于 `fc7abfa`；BMD 部署/长稳待窗口。**

W2 覆盖：FFmpeg 子进程生命周期、Starting 取消/有界等待、tick/start 预留竞态、GStreamer 多会话事件身份、
retired 有界、health 后端身份、文档门禁。新增关键测试：
- 真实 internal RPC → Start → 连接线程退出后 ffmpeg 存活并推进帧；真实 recover 代际重置。
- agent SIGTERM/SIGKILL/SIGABRT 后无 ffmpeg 孤儿（BMD loopback probe）。
- Starting 超时/取消/迟到成功/重复 stop/慢启动 tick 的确定性 mock 测试。
- 双 GStreamer SelfTest 会话：A 故障不触发 B、停 A 后 B 继续、迟到 A 事件不归因 B。
- retired churn 20 次后集合为空。

**未修 / 残余（见 §8/§9）**：fail-closed stop 无 force-release（backend 永久 hung 时只能重启 agent）；
GStreamer HLS start-number / operator stop ENDLIST；control-plane 仍非 required context；
`start_timeout` 仅覆盖 backend.start（materialize/instantiate 为进程内快速路径）；PR #116 分支仍 parked。

**验收**：每包独立 commit/push；BMD 软件矩阵 + `--ignored` 真实 FFmpeg 回归；exact-HEAD CI 以最新 HEAD 为准（见 §7）。

## 4. Next Task

1. `W2-BMD-01`（**BLOCKED / DEFERRED**）：BMD exact-commit `fc7abfa` 部署 + 2h → 8h → 24h 重新资格认证。
   前置：owner 批准独占窗口；停止/隔离生产 agent（当前占用 8080）；重建 `PROTECTED_PID` 输出基线；
   绑定新四元组（commit/binary/Desktop Video/kernel）。未获窗口前不启动。候选与回滚制品见
   `evidence/bmd-10.30.15.10/2026-12-10-w2-candidate/CANDIDATE.md`。
2. 残余架构裁决（需 owner/协调者）：fail-closed stop 的受控 force-release（禁止危险 API）、
   GStreamer HLS 连续性（自定义 playlist publisher 或统一 FFmpeg lane）、ENDLIST 语义。
3. 文档门禁：全量 `doc-consistency` 仍非 required；是否升格为 required context 由 owner 决定。
   PR #116 parked 分支保留，不合并/不改写。
4. control-plane 已连续 exact-HEAD success；是否加入 required contexts 由 owner 按分支保护流程决定。

## 5. Canonical HEAD

- 写入时 live `main` = `efbccf2`（W2 软件收口 + 最终 CI 记录）；candidate code = `fc7abfa`；
  本轮代码起点 `9fffc42` 前的 `b0dbe22`；W1 起点 `c9f84dc`。
- 本 STATE 所在 commit 以 `git log -1 -- .project/STATE.md` 为准；不在文件内硬编码自引用 SHA。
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
- BMD：`lytv@10.30.15.10`；生产 standalone agent = `/opt/vbmf/current`（`0.1.0-885b766`，2026-09-29 安装）；
  Control Plane = docker compose `/home/lytv/main-20261124`（HEAD `8b68f7b4`），`ops-*` 容器 healthy。
  当前 `/health` = `Ready`、devices=3、active_pipelines=0；无 ffmpeg/gst 子进程 ⇒ DeckLink 当前未被生产占用。
- 验证环境：BMD `/home/lytv/vbmf-check/media-agent`（源码副本，非 git）；
  `CARGO_HOME=/home/lytv/.cargo`、`RUSTUP_HOME=/home/lytv/.rustup`。macOS 不能完整编译 BMD/GStreamer 组合。
- W2 候选：源码 `git archive fc7abfa` → `/home/lytv/vbmf-candidate-fc7abfa`；release binary 保留在
  `/home/lytv/vbmf-candidates/fc7abfa/bin/media-agent`（未安装、未替换 `/opt/vbmf/current`）。
- Writer：本会话 = 唯一活跃 Writer。证据：无其他 git worktree；PR #116 自 2026-11-28 起无更新；
  工作树文件 mtime 停在 2026-11-27/28；BMD 无构建/媒体子进程。PR #116 属 parked artifact，不视为 Writer；
  不合并、不关闭、不改写其分支。

## 7. Verification Level

> 口径：`已实现 ≠ 软件验证 ≠ CI 验证 ≠ BMD Runtime 验证 ≠ DeckLink 硬件验证 ≠ 长期稳定性验证`。
> 不把旧版本 BMD 结果继承到当前 main。

| 验证面 | 当前结论 | 边界 / 证据 |
|---|---|---|
| 代码实现 | `fc7abfa` 含 Wave 0 + W1 + W2 | 见 §2 提交链 |
| 软件验证 | PASS（变更范围内） | BMD check clone：mock 591 / ffmpeg 416（2 ignored real-binary）/ gstreamer 419 / clippy mock+ffmpeg+bmd+gstreamer / fmt / ARCH gate；真实 FFmpeg lifecycle ignored test PASS；双 GStreamer SelfTest 隔离 PASS；gates 371；docs 全量 PASS |
| GitHub CI | PASS @ exact final HEAD `efbccf2`（candidate code `fc7abfa`） | media-agent 7 job + `v3-harness-tooling` + `control-plane` + `doc-consistency` 全 success（10/10） |
| BMD Runtime（当前 main） | **NOT DEPLOYED / 长稳 DEFERRED** | 生产 agent 仍是 `0.1.0-885b766`；候选 `fc7abfa` 仅构建冻结。v3 ladder 需独占 BMD：8080 被生产占用、`PROTECTED_PID=992634` 已不存在 ⇒ **verification deferred** |
| DeckLink 硬件（当前 main） | **NOT EXERCISED** | 未跑 live smoke；旧 RF-FF / RF-SRC hardware evidence 只绑定当时 exact commit，不继承 |
| 长期稳定性（当前 main） | **NOT VERIFIED** | PR-STAB-01 只绑定 `8b68f7b4` / `c569aca7` / DV `16.5a1` / kernel `7.0.0-44-generic`；main 已前进 ⇒ 绑定失效 |
| PR-STAB-01 历史 | 2h/8h/24h 全 PASS（历史事实） | 不得表述为“当前 main 稳定”；重跑必须从 2h 起步，禁止缩短/替代 |

CI 事实记录：
- `efbccf2`（W2 最终 HEAD，candidate code `fc7abfa`）：media-agent CI 7/7 job success
  + `v3-harness-tooling` success + `control-plane` success + `doc-consistency` success（10/10）。
- `e960db5`（W2 初版收口）：media-agent CI 7/7 job success（rust-format / gstreamer-build /
  rust-clippy / session-lifecycle / rust-test-matrix / architecture-portability / hardware-test-compile）
  + `v3-harness-tooling` success（含新增零依赖 docs links/numbers 步骤）+ `control-plane` success +
  `doc-consistency` success（PyYAML 6.0.2 全量 docs gate）。合计 10/10。
- 历史：`3f9b45a`、`53e9a48`、`6959f73`、`a6485b4`、`a164062` 各自 exact-HEAD 9/9 success；
  `65ffd10` 的 gstreamer-build 曾在 `actions/checkout` 因 BMD runner 访问 GitHub 超时失败
  （GnuTLS recv error -110 / curl 28，构建未开始），属基础设施失败。

补充事实：
- 历史 RSS 根因 = 闭源 Blackmagic Desktop Video SDK 每帧泄漏（≈16.3 B/帧），DV `16.5a1` 把 live 斜率
  `+5.97MB/h → +0.066MB/h`（24h 终段）。这是历史结论，当前 main 未重跑。
- `Starting` 不可 stop、fail-closed stop 无 force-release、GStreamer hlssink2 无 start-number、
  operator stop 不写 ENDLIST：均为已登记缺口，见 §8/§9。

## 8. Risks / Blockers

1. **稳定性绑定已失效（最高）**：当前 main（`efbccf2`，code `fc7abfa`）不能引用 PR-STAB-01 PASS；候选冻结后必须
   走 exact-commit 2h → 8h → 24h ladder。禁止用旧证据/短跑/循环加速替代。
2. **BMD 生产漂移 / 窗口**：生产 agent `0.1.0-885b766` + Control Plane source `8b68f7b4` ≠ 候选 `fc7abfa`。
   部署候选必须按 PR-01B provenance 六环链；当前 v3 ladder **DEFERRED**（8080 占用、protected
   device-2 PID 992634 不存在）。需 owner 批准窗口 + 重建保护基线。
3. **fail-closed stop 无 force-release**：backend.stop 永久不可确认时只能重启 agent/人工介入；
   受控 force-release API 属产品/安全决策（本轮明确不新增危险 API）。
4. **backend.start 永久 hung**：`start_timeout` 有界返回并登记 `StopPending`，资源保持在 Starting；
   但 materialize/instantiate 仍为进程内同步快速路径。若 backend.start 永不返回，停止无法完成，
   需 agent 重启（不释放资源给新会话）。
5. **GStreamer HLS 连续性缺口**：hlssink2（1.28.2）无 start-number；生产 HLS lane 已走 FFmpeg。
6. **operator stop 不写 ENDLIST**：live 语义如此；回放/VOD 场景需显式产品决策。
7. **Control Plane 不在 required context**：`control-plane` CI 已连续 exact-HEAD success，但当前不阻塞合并；
   required 化需 owner 分支保护变更。
8. **全量 doc-consistency 不在 required context**：required `v3-harness-tooling` 只跑零依赖
   links/numbers；完整 Phase 0.6/G-DOC-READY 门禁依赖钉版 PyYAML，在非 required lane。
9. **PR #116 parked**：已提取仍有效的 anchor/link/FI 修复；分支保留、不合并/不改写；旧 STATE/STABILITY
   声明未恢复。
10. **闭源 DeckLink SDK 黑盒**：DV 升级可再次改变泄漏/时延行为；稳定性证据绑定四元组，任一项变更即作废。
11. **direct push 治理风险**：分支保护无 required PR review；依赖本地验证 + exact-HEAD CI 纪律。
12. **事件订阅队列**：已改为有界 4096 + try_send；卡死消费者丢弃事件并累计 `subscriber_event_drops()`（2 的幂次日志），不再无界增长。

## 9. Verification Debt

- **当前候选（`fc7abfa`）的长稳 ladder**：exact commit/binary 在 BMD 上 2h(≥2h true wall-clock) →
  8h → 24h；绑定 Runtime commit / binary hash / Desktop Video / kernel。未完成前不得写 stability verified。
  **2026-12-10：DEFERRED** —— 生产 agent 占用 8080；runner 要求的 protected device-2 PID `992634`
  已不存在；需 owner 批准独占窗口 + 重新建立受保护输出基线。
- **BMD 部署候选**：`fc7abfa` 的生产部署、rollback/forward、provenance 六环链；候选与回滚制品已冻结，
  未安装。
- **DeckLink live smoke**：授权窗口内验证输入/输出、真实音视频、SRT/切换/故障恢复；不得与生产争用。
- **force-release / 永久 hung backend**：受控 force-release 的产品/安全裁决；当前仅 StopPending + 重启。
- **GStreamer HLS 连续性**：自定义 playlist publisher 或统一到 FFmpeg lane 的产品裁决。
- **ENDLIST 语义**：operator stop / graceful shutdown 的播放列表收尾。
- **control-plane / 全量 doc-consistency 升格 required**：需 owner 分支保护变更。
- **PR #116 分支**：保留 parked；有效修复已提取，不合并/不改写。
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
| 13 | `W2-BMD-01` 候选 `fc7abfa` 部署 + 2h/8h/24h | BLOCKED（需 BMD 窗口） | exact-tuple 证据 |
| — | Backlog：force-release / GStreamer HLS / ENDLIST / control-plane required / 全量 docs required | BACKLOG | 产品/架构/owner 裁决 |

## 11. Next Window Handoff

1. `git fetch`；核对 `git rev-parse HEAD`、`origin/main`、GitHub live main 三者一致；若 live main 有新 commit，
   只 reconcile 新 commit，不重读整份历史。
2. 读本文件 §3–§4（`scripts/agent/state-scope.sh 3-4`）。不要读 `current-work.yaml`（已退役）。
3. 先确认 `W2-BMD-01` 是否获窗口；未获窗口前不启动媒体、不占 DeckLink、不重启生产。
4. 候选 `fc7abfa` 已冻结；若继续工程工作，只接受 owner 明确授权的残余项（force-release、
   GStreamer HLS/ENDLIST、required-context 升格）。每包独立 commit/push/CI + BMD 软件验证。
5. 本地不能完整编译 BMD/GStreamer 组合时，用 BMD `/home/lytv/vbmf-check/media-agent` 验证；
   macOS 的 libc target 依赖限制不是代码缺陷。候选构建用 `git archive` 干净源。
6. 不合并/不关闭/不改写 PR #116；不清理 Git 历史；不 force push；不新建临时开发分支。
7. 收工前更新本文件 §2/§3/§5/§7/§8/§9/§10，并报告：改动、验证级别、CI run、未验证项、live HEAD、working tree。

---

**History anchors**：`git show c9f84dc:.project/STATE.md`（2026-12-10 前完整 ledger）·
`docs/superpowers/reports/2026-11-25-pr-stab-01-sdk-leak-attribution.md`（RSS RCA）·
`evidence/bmd-10.30.15.10/EVIDENCE-INDEX.md`（硬件/长稳证据索引）·
`evidence/bmd-10.30.15.10/2026-12-10-w2-candidate/CANDIDATE.md`（W2 候选/回滚/未验证项）。
