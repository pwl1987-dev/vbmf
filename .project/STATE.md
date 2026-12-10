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

**W1 独立工程审计与缺陷修复已收口；BMD 重新资格认证（W1-BMD-01）因生产窗口登记 DEFERRED。**

- 产品定位不变：Broadcast Runtime / Fabric；standalone first；与 `media-digital-*` compatible, not dependent；
  Runtime owns truth；Web Console / Control Plane 只观察与命令。
- 本轮 owner 指令（2026-12-10）：生产就绪整改 + 架构精简 + 技术债治理 + 可靠性验证；单 Writer；
  `main` 唯一开发主线；禁止 force push / 历史重写 / 新建临时开发分支。
- 已完成：`W0-AUTHORITY-01`、`W0-CODE-01..04`、`W0-AUDIT-01`、`W1-AUDIT-01`（五路只读审计 + 分包装修复）。
- 下一步：`W1-BMD-01` 需要 BMD 独占窗口与受保护输出基线；未获窗口前不停止/重启生产、不改 harness 口径。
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

### 历史基线（不得继承为当前验收）

| 日期 | 事项 | 结果 / 边界 |
|---|---|---|
| 2026-11-27 | PR-STAB-01 v3 ladder | 2h / 8h / 24h 全 PASS；绑定 Runtime `8b68f7b4` / binary `c569aca7` / Desktop Video `16.5a1` / kernel `7.0.0-44-generic`。**仅对该四元组成立；当前 main 已前进，绑定失效** |
| 2026-11-27 | WCO-01 operator UI | `4188981`（PR-STAB 账本）/ `51359bf`（WCO-01A/B/C） |
| 2026-12-10 | 旧 M0 文档工作保全 | PR #116 `feat/m0-doc-gate-required-context`（tip `c3e59d5`）与本地 stash 双份保全；未合并、未修改、未关闭 |

## 3. Current Task

**`W1-AUDIT-01` 已收口；无进行中的代码 packet。BMD 重新资格认证待窗口。**

五路只读审计覆盖：session lifecycle / vendor process-resource / health+evidence / control-plane +
web-console / transport extreme inputs。已修真实缺陷（见 §2）：
- 安全：network-only rpc_bind 绕过、internal control slowloris、连接计数 panic 泄漏、spawn 失败 panic。
- 生命周期：start rollback fail-open、双重 released/active_sessions 泄漏、tick 终止/close 不释放。
- 恢复：单次 recover 失败即退出、backoff 后未复核 owner/claim、死代际证据洗白预算。
- 资源：FFmpeg 无 PDEATHSIG、reader spawn panic、HLS/RTMP 输出目标冲突、GStreamer 并发 recover 双 Playing、bridge/anatomy 跨代际残留。
- 观测：FFmpeg 不在 `/health`、组 watchdog 无媒体证据即 SignalVerified、冷输入不报故障、控制面假 live/假成功、API 失败分类错误。
- 证据：Lease TTL 溢出 fail-open、HLS SegmentEvidence 串扰（由输出目标独占消除）。

**未修 / 残余（见 §8/§9）**：Starting 不可 stop、fail-closed stop 无 force-release、GStreamer HLS
start-number、operator stop 不写 ENDLIST、GStreamer 多会话共享 intake/全局 agent_state 的仲裁、
tick 预留过期与 start 的窄竞态、`retired` 集合无界增长、`check_docs.py` 27 个既有问题（PR #116 已修，未合并）。

**验收**：每包独立 commit/push；BMD check/test/clippy 证据；exact-HEAD CI 以最新 HEAD 为准（见 §7）。

## 4. Next Task

1. `W1-BMD-01`（**BLOCKED / DEFERRED**）：BMD exact-commit 部署 + 2h → 8h → 24h 重新资格认证。
   前置：owner 批准独占窗口；停止/隔离生产 agent（当前占用 8080）；重建 `PROTECTED_PID` 输出基线；
   绑定新四元组（commit/binary/Desktop Video/kernel）。未获窗口前不启动。
2. 残余架构裁决（需 owner/协调者）：Starting 取消安全、stop force-release API、GStreamer HLS 连续性
   （自定义 playlist publisher 或统一 FFmpeg lane）、ENDLIST 语义、GStreamer 多会话 intake 仲裁。
3. 文档门禁：PR #116 已修 `check_docs.py` 27 问题并接 CI；在 owner 裁决前不合并/不改写。

## 5. Canonical HEAD

- 写入时 live `main` = `a164062`（`W1` 治理收口）；上一个代码包 `40abce3`；Wave 0 起点 `c9f84dc`。
- 本 STATE 所在 commit 以 `git log -1 -- .project/STATE.md` 为准；不在文件内硬编码自引用 SHA。
- 工作树：PR #116 旧改动在 `stash@{0}` 与远端分支双份保全；其余干净。
- required contexts（分支保护实际值，8 个）：`rust-format`、`rust-test-matrix`、`rust-clippy`、
  `hardware-test-compile`、`architecture-portability`、`gstreamer-build`、`session-lifecycle`、
  `v3-harness-tooling`。`control-plane` 会跑但不阻塞合并。无 required PR review；`enforce_admins=false`；
  direct push 技术上允许，但 push 前必须本地验证、push 后必须核对 exact-HEAD CI。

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
- Writer：本会话 = 唯一活跃 Writer。证据：无其他 git worktree；PR #116 自 2026-11-28 起无更新；
  工作树文件 mtime 停在 2026-11-27/28；BMD 无构建/媒体子进程。PR #116 属 parked artifact，不视为 Writer；
  不合并、不关闭、不改写其分支。

## 7. Verification Level

> 口径：`已实现 ≠ 软件验证 ≠ CI 验证 ≠ BMD Runtime 验证 ≠ DeckLink 硬件验证 ≠ 长期稳定性验证`。
> 不把旧版本 BMD 结果继承到当前 main。

| 验证面 | 当前结论 | 边界 / 证据 |
|---|---|---|
| 代码实现 | `40abce3` 含 Wave 0 + W1 修复 | 见 §2 提交链 |
| 软件验证 | PASS（变更范围内） | BMD check clone：mock 582 / ffmpeg 408（2 ignored real-binary）/ gstreamer 410 / clippy mock+ffmpeg+bmd+gstreamer / fmt / ARCH gate；真实 HLS 连续性 4.08s（历史本机证据） |
| GitHub CI | PASS @ exact `a164062` | 9/9 check runs success（8 required + control-plane；gstreamer-build 经 failed-job rerun 后 success） |
| BMD Runtime（当前 main） | **NOT DEPLOYED / 长稳 DEFERRED** | 生产 agent 仍是 `0.1.0-885b766`；Control Plane source `8b68f7b4`。v3 ladder 需独占 BMD：8080 被生产占用、`PROTECTED_PID=992634` 已不存在 ⇒ **verification deferred** |
| DeckLink 硬件（当前 main） | **NOT EXERCISED** | 未跑 live smoke；旧 RF-FF / RF-SRC hardware evidence 只绑定当时 exact commit，不继承 |
| 长期稳定性（当前 main） | **NOT VERIFIED** | PR-STAB-01 只绑定 `8b68f7b4` / `c569aca7` / DV `16.5a1` / kernel `7.0.0-44-generic`；main 已前进 ⇒ 绑定失效 |
| PR-STAB-01 历史 | 2h/8h/24h 全 PASS（历史事实） | 不得表述为“当前 main 稳定”；重跑必须从 2h 起步，禁止缩短/替代 |

CI 事实记录：
- `3f9b45a`、`53e9a48`、`6959f73`、`a6485b4`：9/9 success。
- `65ffd10`：control-plane / rust-format / rust-test-matrix / rust-clippy / session-lifecycle /
  architecture-portability / hardware-test-compile success；gstreamer-build 与
  `hardware-test-compile` 曾在 `actions/checkout` 阶段因 BMD runner 访问 GitHub 超时失败
  （GnuTLS recv error -110 / curl 28，构建未开始），属基础设施失败。
- `a164062`：**9/9 success**（gstreamer-build 在 runner 网络恢复后 failed-job rerun；构建 + SelfTest
  lib test 全绿；hardware-test-compile 亦 success）。中间 packet 的部分 run 因连续 push 被
  concurrency 取消；其代码被后续 exact-HEAD run 覆盖，不冒充绿。
- `control-plane` 在 `a164062` success（含 web 100/100、API DB F4b、API 非 DB 81 pass），但该 lane 仍非 required context。

补充事实：
- 历史 RSS 根因 = 闭源 Blackmagic Desktop Video SDK 每帧泄漏（≈16.3 B/帧），DV `16.5a1` 把 live 斜率
  `+5.97MB/h → +0.066MB/h`（24h 终段）。这是历史结论，当前 main 未重跑。
- `Starting` 不可 stop、fail-closed stop 无 force-release、GStreamer hlssink2 无 start-number、
  operator stop 不写 ENDLIST：均为已登记缺口，见 §8/§9。

## 8. Risks / Blockers

1. **稳定性绑定已失效（最高）**：当前 main 不能引用 PR-STAB-01 PASS；W1 代码变更完成后必须重新
   走 exact-commit 2h → 8h → 24h ladder。禁止用旧证据/短跑/循环加速替代。
2. **BMD 生产漂移 / 窗口**：生产 agent `885b766` + Control Plane source `8b68f7b4` ≠ 当前 main。
   部署当前 main 必须按 PR-01B provenance 六环链；当前 v3 ladder **DEFERRED**（8080 占用、protected
   device-2 PID 992634 不存在）。需 owner 批准窗口 + 重建保护基线。
3. **`Starting` 窗口不可 stop**：hung start 可长期持有 DeckLink；需 start deadline / 取消安全（未修）。
4. **fail-closed stop 无 force-release**：SIGKILL 后仍存活只能重启 agent/人工介入；需受控 API（未修）。
5. **GStreamer HLS 连续性缺口**：hlssink2（1.28.2）无 start-number；生产 HLS lane 已走 FFmpeg。
6. **operator stop 不写 ENDLIST**：live 语义如此；回放/VOD 场景需显式产品决策。
7. **Control Plane 不在 required context**：`control-plane` CI 会跑但不阻塞合并；TS 车道回归仍可能带病入 main。
8. **PR #116 parked**：与当前 main 的 STATE/文档改动会冲突；在 owner 裁决前不合并/不关闭。
9. **闭源 DeckLink SDK 黑盒**：DV 升级可再次改变泄漏/时延行为；稳定性证据绑定四元组，任一项变更即作废。
10. **direct push 治理风险**：分支保护无 required PR review；依赖本地验证 + exact-HEAD CI 纪律。
11. **GStreamer 多会话共享 intake/全局 agent_state（未修）**：多个单输入会话各 spawn watchdog，均
    destructive `consume()` 同一 `InternalEventIntake` 并写全局 `agent_state`；`reduce` 身份盲，存在
    跨会话污染/抖动。生产 BMD 为 FFmpeg lane（单一全局 reducer）；GStreamer 多会话需单 owner 仲裁。
12. **tick 预留过期 vs start 窄竞态（未修）**：`expire_due` 先 Abort claims，再读 phase；Starting 慢启动
    可能被过期清理命中，导致合法 start 失败/误报。窗口窄，属 P2。
13. **`retired` 集合无界增长（未修，轻微）**：每 stop 一个 handle，进程生命周期内不回收；句柄单调递增，
    实际增长受会话 churn 限制。
14. **文档门禁既有债**：`scripts/check_docs.py` 仍报 27 个既有问题（20 FI 计数 + 1 锚点 + 5 归档链接 +
    PyYAML harness）；PR #116 已修并接 CI，但未合并。不得冒充 doc gate 绿。

## 9. Verification Debt

- **当前 main 的长稳 ladder**：代码冻结后，exact commit/binary 在 BMD 上 2h(≥2h true wall-clock) →
  8h → 24h；绑定 Runtime commit / binary hash / Desktop Video / kernel。未完成前不得写 stability verified。
  **2026-12-10：DEFERRED** —— 生产 agent 占用 8080；runner 要求的 protected device-2 PID `992634`
  已不存在；需 owner 批准独占窗口 + 重新建立受保护输出基线。
- **BMD 部署当前 main**：生产/非生产 lane 的 exact-commit 部署、rollback/forward、provenance 六环链。
- **DeckLink live smoke**：授权窗口内验证输入/输出、真实音视频、SRT/切换/故障恢复；不得与生产争用。
- **Starting 取消与 stop force-release**：设计 + 实现 + 竞态测试（未修）。
- **GStreamer HLS 连续性**：自定义 playlist publisher 或统一到 FFmpeg lane 的产品裁决。
- **ENDLIST 语义**：operator stop / graceful shutdown 的播放列表收尾。
- **GStreamer 多会话 intake/agent_state 单 owner**：需统一 reducer 或身份过滤（未修）。
- **tick 预留过期与 start 原子性**：需 claim 续期/phase 决策同锁（未修）。
- **`retired` 有界化**：可选 ring buffer / 代际裁剪（未修，轻微）。
- **文档门禁**：PR #116 修 27 问题 + `doc-consistency` workflow；合并前 `check_docs.py` 仍 exit 1。
- ~~CI 完整性~~ — **CLEARED（2026-12-10）**：`a164062` exact-HEAD 9/9 success；BMD media runner 的
  GitHub checkout 间歇超时经网络恢复 + failed-job rerun 通过；后续 push 若再遇 runner 出网失败，
  先按基础设施问题 rerun，不降级代码门禁。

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
| 8 | `W1-BMD-01` 当前 main 部署 + 2h/8h/24h | BLOCKED（需 BMD 窗口） | exact-tuple 证据 |
| — | Backlog：Starting stop / force-release / GStreamer HLS / ENDLIST / 多会话 intake / tick 原子性 | BACKLOG | 产品/架构裁决后入队 |

## 11. Next Window Handoff

1. `git fetch`；核对 `git rev-parse HEAD`、`origin/main`、GitHub live main 三者一致；若 live main 有新 commit，
   只 reconcile 新 commit，不重读整份历史。
2. 读本文件 §3–§4（`scripts/agent/state-scope.sh 3-4`）。不要读 `current-work.yaml`（已退役）。
3. 先确认 `W1-BMD-01` 是否获窗口；未获窗口前不启动媒体、不占 DeckLink、不重启生产。
4. 若继续工程工作：只接受 owner 明确授权的残余项；优先 GStreamer 多会话 intake 单 owner、tick 原子性、
   Starting 取消/force-release。每包独立 commit/push/CI + BMD 软件验证。
5. 本地不能完整编译 BMD/GStreamer 组合时，用 BMD `/home/lytv/vbmf-check/media-agent` 验证；
   不把 macOS 编译失败当作代码缺陷。
6. 不合并/不关闭/不改写 PR #116；不清理 Git 历史；不 force push；不新建临时开发分支。
7. 收工前更新本文件 §2/§3/§5/§7/§8/§9/§10，并报告：改动、验证级别、CI run、未验证项、live HEAD、working tree。

---

**History anchors**：`git show c9f84dc:.project/STATE.md`（2026-12-10 前完整 ledger）·
`docs/superpowers/reports/2026-11-25-pr-stab-01-sdk-leak-attribution.md`（RSS RCA）·
`evidence/bmd-10.30.15.10/EVIDENCE-INDEX.md`（硬件/长稳证据索引）。
