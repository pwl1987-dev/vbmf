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

**Post-PR-STAB-01 Runtime Hardening → Wave 0：Authority 对账、治理压缩、有界代码精简、独立工程审计。**

- 产品定位不变：Broadcast Runtime / Fabric；standalone first；与 `media-digital-*` compatible, not dependent；
  Runtime owns truth；Web Console / Control Plane 只观察与命令。
- 本轮 owner 指令（2026-12-10）：生产就绪整改 + 架构精简 + 技术债治理 + 可靠性验证；单 Writer；
  `main` 唯一开发主线；禁止 force push / 历史重写 / 新建临时开发分支。
- 当前 Work Packet：`W1-AUDIT-01`（Principal Engineer 独立审计 + 缺陷修复）；`W0-AUTHORITY-01`、`W0-CODE-01..04`、`W0-AUDIT-01` 已完成。
  随后 `W1-AUDIT-01`（Principal Engineer 审计）。
- RD-01A 功能实现不在本轮队列；改 frozen Contract 须 assigned packet + owner/协调者审查。
- 不自行宣称 COMPLETE / stability verified；BMD 证据必须绑定 exact commit / binary / Desktop Video / kernel。

## 2. Last Completed

| 日期 | 事项 | 结果 / 证据 |
|---|---|---|
| 2026-12-10 | 五个 hardening PR 合并入 `main` | #122 `6a1d114` 生产监督接线 + lease owner 代际；#123 `9fde621` fail-closed stop + FFmpeg HLS 续号；#125 `c16899c` FFmpeg agent_state reducer + HLS 分片证据；#126 `ce93418` RTMP 帧进度证据 + 真实 HLS 连续性回归；#127 `c9f84dc` per-pipeline Bus 丢弃/ClockLost 归因 |
| 2026-12-10 | 五 PR 软件验证（BMD check clone） | mock 569 passed；ffmpeg 400 passed（2 ignored real-binary）；clippy `-D warnings` mock/ffmpeg PASS；gstreamer check + clippy PASS；fmt PASS；ARCH-PORTABILITY-01 PASS；真实 HLS 连续性 ignored test 在 BMD 4.08s PASS |
| 2026-12-10 | GitHub CI @ `c9f84dc` | 9/9 check runs success：rust-format / rust-test-matrix / rust-clippy / hardware-test-compile / architecture-portability / gstreamer-build / session-lifecycle / v3-harness-tooling / control-plane |
| 2026-12-10 | `W0-CODE-01` 折叠 `PipelineController` | 删除单实现 trait；`prepare/start/recover` 改为 `GStreamerPipelineController` 固有方法；BMD check：default/mock/simulation/ffmpeg/bmd+ffmpeg/bmd+gstreamer 全 PASS；mock 569 / ffmpeg 400（2 ignored）PASS；clippy mock/ffmpeg PASS；fmt PASS |
| 2026-12-10 | `W0-CODE-02` 删除 `RuntimeEventMapper` | 归一化改为 `events::map_upstream` / `map_upstream_for_device` 自由函数；supervisor 与单测同步；BMD 全组合 check PASS；mock 569 / ffmpeg 400（2 ignored）PASS；clippy mock/ffmpeg PASS；fmt PASS |
| 2026-12-10 | `W0-CODE-04` gates 出生产编译面 | `gates = []` feature + `required-features`；`pub mod gates` 仅 feature 编译；生产 bin 的硬件注册表打印要求 `hardware-test,gates`；`install.sh` 分离构建 media-agent（无 gates）与 media-agent-gates（`features,gates`），manifest 增 `gates_features`。BMD：gates × neutral/simulation/mock/ffmpeg/hardware-test/bmd+gstreamer 全 PASS；gates test 360/360；clippy gates/prod PASS；生产 bmd+gstreamer 构建 0 warning；gstreamer lib（无 gates）403/403；mock 570 / ffmpeg 401。CI：rust-test-matrix 增 gates 组合 build/test，clippy 增 gates，hardware-test 与 gstreamer job 各增 gates bin build |
| 2026-11-27 | PR-STAB-01 v3 ladder 三档 PASS（历史绑定） | 2h / 8h / 24h 全 PASS；绑定 Runtime `8b68f7b4` / binary `c569aca7` / Desktop Video `16.5a1` / kernel `7.0.0-44-generic`。**仅对该四元组成立，当前 main 已失效** |
| 2026-11-27 | WCO-01 operator UI 落 main | `4188981`（PR-STAB 账本）/ `51359bf`（WCO-01A/B/C） |
| 2026-12-10 | 旧 M0 文档工作保全 | PR #116 `feat/m0-doc-gate-required-context`（tip `c3e59d5`）与本地 stash 双份保全；未合并、未修改、未关闭 |

## 3. Current Task

**`W1-AUDIT-01` — Principal Engineer 独立审计（进行中）。**

已完成（Wave 0）：
- `W0-AUTHORITY-01`：live main/CI/BMD/frozen Contract 对账；STATE 561KB→14KB；`current-work.yaml` 退役；
  引用更新；`RUNTIME_SESSION_MODEL` 生命周期与 `/health` additive 字段代码对齐；exact-HEAD CI 9/9。
- `W0-CODE-01`：`PipelineController` 单实现 trait 删除，生命周期并入 `GStreamerPipelineController` 固有 impl。
- `W0-CODE-02`：`RuntimeEventMapper` trait → `events::map_upstream` / `map_upstream_for_device` 自由函数。
- `W0-CODE-03`：`DiagnosticFaultInjection` → inherent `inject_runtime_stall` + registry 中性闭包；补
  `SessionInput.source_ref` 测试初始化、GStreamer SelfTest lavfi 源、rollback 有界收敛；gstreamer 415/415。
- `W0-CODE-04`：`gates` feature + `required-features`；install.sh 分离构建；CI gates × backend 组合；
  BMD gates test 360/360、gstreamer 403/403、生产 bmd+gstreamer 0 warning。
- `W0-AUDIT-01`（LeaseManager，**不折叠**）：owner/release/renew + stale-release 双测；tick 续期先于清扫
  （Leased/Binding/Starting/Running/Stopping 均在册）；TTL 60s / renew 15s / tick 5s。残余：TTL 溢出
  fail-open 边缘、FFmpeg 子进程无 PDEATHSIG（systemd KillMode=control-group 兜底）。

剩余（Phase 4）：
- 汇总五路只读审计（session lifecycle / vendor process-resource / health+evidence / control-plane +
  web-console / transport extreme inputs）；对每个真实缺陷执行 复现 → 证据 → RCA → 最小正确修复 →
  focused/regression → CI。禁止吞错、删测试、降标准。
- `W1-BMD-01`：代码冻结后 BMD exact-commit 部署 + 2h→8h→24h ladder（需确认硬件窗口）。

**验收**：无行为变化（Wave 0）；focused + 全量测试；BMD check/clippy；exact-HEAD CI；每包独立回滚。

## 4. Next Task

按队列顺序，一次一个 Work Packet、独立提交、独立 CI、可独立回滚：

1. `W1-AUDIT-01`：Principal Engineer 独立审计（含 FFmpeg 孤儿进程、Starting 窗口、HLS/证据可靠性）；
   发现实际缺陷按 复现 → 证据 → RCA → 最小修复 → focused/regression → CI。

## 5. Canonical HEAD

- 写入时 live `main` = `6959f73`（`W0-CODE-04`）；上一个包 `53e9a48`；
  上一个代码锚点 `c9f84dcb1859ae4d06631fd3ff1b2f50a1f2bcc9`
  （本地 `main` = `origin/main` = GitHub live main；37 commits after `8b68f7b4`，其中 15 个触及 `services/media-agent`）。
- 本 STATE 所在 commit 以 `git log -1 -- .project/STATE.md` 为准；不在文件内硬编码自引用 SHA。
- 工作树在 `W0-AUTHORITY-01` 开始前干净；PR #116 旧改动在 `stash@{0}` 与远端分支双份保全。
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
  Control Plane = docker compose `/home/lytv/main-20261124`（HEAD `8b68f7b4`），`ops-*` 容器 13 天 healthy。
  当前 `/health` = `Ready`、devices=3、active_pipelines=0；无 ffmpeg/gst 子进程 ⇒ DeckLink 当前未被生产占用。
- 验证环境：BMD `/home/lytv/vbmf-check/media-agent`（源码副本，非 git；用于编译/测试）；
  `CARGO_HOME=/home/lytv/.cargo`、`RUSTUP_HOME=/home/lytv/.rustup`。macOS 不能完整编译 BMD/GStreamer 组合。
- Writer：本会话 = 唯一活跃 Writer。证据：无其他 git worktree；PR #116 自 2026-11-28 起无更新；
  工作树文件 mtime 停在 2026-11-27/28；BMD 无构建/媒体子进程。PR #116 属 parked artifact，不视为 Writer；
  不合并、不关闭、不改写其分支。

## 7. Verification Level

> 口径：`已实现 ≠ 软件验证 ≠ CI 验证 ≠ BMD Runtime 验证 ≠ DeckLink 硬件验证 ≠ 长期稳定性验证`。
> 不把旧版本 BMD 结果继承到当前 main。

| 验证面 | 当前结论 | 边界 / 证据 |
|---|---|---|
| 代码实现 | `c9f84dc` 已含 #122/#123/#125/#126/#127 | 见 §2 merge commits |
| 软件验证 | PASS（变更范围内） | BMD check clone：mock 570 / ffmpeg 401（2 ignored real-binary）/ **gstreamer lib 415** / clippy mock+ffmpeg+bmd+gstreamer / fmt / ARCH gate；真实 HLS 连续性 4.08s |
| GitHub CI | PASS @ exact `3f9b45a`（W0-CODE-02） | 9/9 check runs success（含 8 个 required contexts）；本包推送后复核 exact HEAD |
| BMD Runtime（当前 main） | **NOT DEPLOYED** | 生产 agent 仍是 `0.1.0-885b766`（2026-09-29）；Control Plane source 是 `8b68f7b4`（2026-11-24 checkout），不是当前 main |
| DeckLink 硬件（当前 main） | **NOT EXERCISED** | 未跑 live smoke；旧 RF-FF / RF-SRC hardware evidence 只绑定当时 exact commit，不继承 |
| 长期稳定性（当前 main） | **NOT VERIFIED** | PR-STAB-01 只绑定 `8b68f7b4` / `c569aca7` / DV `16.5a1` / kernel `7.0.0-44-generic`；main 已前进 37 commits（15 个 runtime commit）⇒ 绑定失效 |
| PR-STAB-01 历史 | 2h/8h/24h 全 PASS（历史事实） | 不得表述为“当前 main 稳定”；重跑必须从 2h 起步，禁止缩短/替代 |

补充事实：
- 历史 RSS 根因 = 闭源 Blackmagic Desktop Video SDK 每帧泄漏（≈16.3 B/帧），DV `16.5a1` 把 live 斜率
  `+5.97MB/h → +0.066MB/h`（24h 终段）。这是历史结论，当前 main 未重跑。
- `Starting` 不可 stop、fail-closed stop 无 force-release、GStreamer hlssink2 无 start-number、
  operator stop 不写 ENDLIST：均为已登记缺口，见 §8/§9。

## 8. Risks / Blockers

1. **稳定性绑定已失效（最高）**：当前 main 不能引用 PR-STAB-01 PASS；Wave 0 代码变更完成后必须重新
   走 exact-commit 2h → 8h → 24h ladder。禁止用旧证据/短跑/循环加速替代。
2. **BMD 生产漂移**：生产 agent `885b766` + Control Plane source `8b68f7b4` ≠ 当前 main。部署当前 main
   必须按 PR-01B provenance 六环链，并先取得 BMD 硬件窗口；不得抢占生产。
3. **`Starting` 窗口不可 stop**：hung start 可长期持有 DeckLink；需 start deadline / 取消安全。
4. **fail-closed stop 无 force-release**：SIGKILL 后仍存活只能重启 agent/人工介入；需受控 force-release API。
5. **GStreamer HLS 连续性缺口**：hlssink2（1.28.2）无 start-number；生产 HLS lane 已走 FFmpeg。
6. **operator stop 不写 ENDLIST**：live 语义如此；回放/VOD 场景需显式产品决策。
7. **Control Plane 不在 required context**：`control-plane` CI 会跑但不阻塞合并；TS 车道回归可能带病入 main。
8. **PR #116 parked**：与当前 main 的 STATE/文档改动会冲突；在 owner 裁决前不合并/不关闭。
9. **闭源 DeckLink SDK 黑盒**：DV 升级可再次改变泄漏/时延行为；稳定性证据绑定四元组，任一项变更即作废。
10. **direct push 治理风险**：分支保护无 required PR review；依赖本地验证 + exact-HEAD CI 纪律，不能靠分支保护兜底。
11. **Lease TTL 溢出边缘**：`is_expired` 对超大 TTL 的 `checked_add_signed` 溢出回落 `Utc::now()`，
    语义上 fail-open；当前 TTL 固定 60s（配置来源）不可达，但属静默失败类别，W1 硬化。
12. **FFmpeg 子进程孤儿窗口**：无 `PR_SET_PDEATHSIG`；systemd `KillMode=control-group` 在 service 停止/
    重启时清 cgroup，但手工启动或 start-limit 命中后残留子进程可能继续占 DeckLink。W1 加 PDEATHSIG
    或启动 orphan 扫描。

## 9. Verification Debt

- **当前 main 的长稳 ladder**：Wave 0 代码冻结后，exact commit/binary 在 BMD 上 2h(≥2h true wall-clock) →
  8h → 24h；绑定 Runtime commit / binary hash / Desktop Video / kernel。未完成前不得写 stability verified。
- **BMD 部署当前 main**：生产/非生产 lane 的 exact-commit 部署、rollback/forward、provenance 六环链。
- **DeckLink live smoke**：授权窗口内验证输入/输出、真实音视频、SRT/切换/故障恢复；不得与生产争用。
- **Starting 取消与 stop force-release**：设计 + 实现 + 竞态测试。
- **GStreamer HLS 连续性**：自定义 playlist publisher 或统一到 FFmpeg lane 的产品裁决。
- **ENDLIST 语义**：operator stop / graceful shutdown 的播放列表收尾。
- **LeaseManager 审计**：owner generation、release、并发竞争、进程死亡确认、重试语义；证据不足不折叠。
- **Wave 0 代码精简回归**：每个 packet 的 focused tests + 全量 matrix + clippy/fmt + ARCH gate + exact-HEAD CI。
- ~~GStreamer lib test target 不可编译~~ — **CLEARED（2026-12-10）**：补 `SessionInput.source_ref` 测试初始化 +
  GStreamer SelfTest lavfi 源后，BMD `cargo test --lib --features bmd,gstreamer` **415/415 PASS**；
  CI `gstreamer-build` 已新增 test step（SelfTest，不触 DeckLink）。
- ~~gates 编译组合~~ — **CLEARED（2026-12-10，W0-CODE-04）**：`gates` feature + `required-features`；
  BMD 覆盖 neutral/simulation/mock/ffmpeg/hardware-test/bmd+gstreamer；CI 已加组合 build/test/clippy。
- **LeaseManager 硬化**：不折叠（frozen SoT §15.2 + SessionManager trait 消费）；待处理 TTL 溢出
  fail-open 边缘；FFmpeg 子进程 PDEATHSIG / 启动 orphan 扫描（W1）。

## 10. Task Queue

| 顺序 | Packet | 状态 | 准出 |
|---|---|---|---|
| 1 | `W0-AUTHORITY-01` Authority 对账 + STATE 压缩 | DONE | 14KB STATE + 引用更新 + exact-HEAD CI 9/9 |
| 2 | `W0-CODE-01` 折叠 `PipelineController` | DONE | BMD 全组合 check/test/clippy PASS |
| 3 | `W0-CODE-02` `RuntimeEventMapper` → 自由函数 | DONE | BMD 全组合 check/test/clippy PASS |
| 4 | `W0-CODE-03` 精简 `DiagnosticFaultInjection` + 修复 gstreamer 测试车道 | DONE | diagnostic 3/3、mock 570、ffmpeg 401、clippy 三组合 PASS |
| 5 | `W0-CODE-04` gates feature-gating + CI | DONE | BMD 全组合 + gates test 360/360 + CI 步骤落地 |
| 6 | `W0-AUDIT-01` LeaseManager 证据审计 | DONE（不折叠） | owner/release/renew/并发/tick 顺序证据；残余 TTL 溢出边缘 + 孤儿进程风险 |
| 7 | `W1-AUDIT-01` Principal Engineer 独立审计 | IN PROGRESS | 缺陷清单 + 复现/证据/RCA/最小修复 |
| 8 | `W1-BMD-01` 当前 main 部署 + 2h/8h/24h | BLOCKED（需代码冻结 + BMD 窗口） | exact-tuple 证据 |
| — | Backlog：Starting stop / force-release / GStreamer HLS / ENDLIST | BACKLOG | 产品/架构裁决后入队 |

## 11. Next Window Handoff

1. `git fetch`；核对 `git rev-parse HEAD`、`origin/main`、GitHub live main 三者一致；若 live main 有新 commit，
   只 reconcile 新 commit，不重读整份历史。
2. 读本文件 §3–§4（`scripts/agent/state-scope.sh 3-4`）。不要读 `current-work.yaml`（已退役）。
3. 按 §10 顺序执行一个 Work Packet；先读相关代码与 frozen Contract，再改；每包独立 commit/push/CI。
4. 本地不能完整编译 BMD/GStreamer 组合时，用 BMD `/home/lytv/vbmf-check/media-agent` 验证；
   不把 macOS 编译失败当作代码缺陷。
5. 不合并/不关闭/不改写 PR #116；不清理 Git 历史；不 force push；不新建临时开发分支。
6. BMD 硬件窗口未确认前，只做非侵入探测；不启动 media pipeline、不占用 DeckLink、不重启生产。
7. 收工前更新本文件 §2/§3/§7/§8/§9/§10，并报告：改动、验证级别、CI run、未验证项、live HEAD、working tree。

---

**History anchors**：`git show c9f84dc:.project/STATE.md`（2026-12-10 前完整 ledger）·
`docs/superpowers/reports/2026-11-25-pr-stab-01-sdk-leak-attribution.md`（RSS RCA）·
`evidence/bmd-10.30.15.10/EVIDENCE-INDEX.md`（硬件/长稳证据索引）。
