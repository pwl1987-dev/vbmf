# VBMF 智能体宪章

[`CLAUDE.md`](CLAUDE.md) 仅指向本文。命令/验证按需 → [`docs/agent-toolchain.md`](docs/agent-toolchain.md)。Cursor 配置 → [`docs/cursor-setup.md`](docs/cursor-setup.md)。

**Authority**：[`.project/STATE.md`](.project/STATE.md)（**唯一**动态状态权威；冷启动只读 §3–§4 + 相关 Work Packet）+ 冻结 `docs/architecture/` / Contract / ADR。`current-work.yaml` 已退役（旧快照：`git show c9f84dc:.project/current-work.yaml`）。`.cursorignore` 已降索引；勿用 README/Roadmap/旧聊天推断完成度。

**当前（摘要 2026-12-10）**：五个 hardening PR（#122/#123/#125/#126/#127）已合并入 `main`，HEAD `c9f84dc`，exact-HEAD CI 9/9 green。PR-STAB-01 的 2h/8h/24h PASS **只绑定** Runtime `8b68f7b4` / binary `c569aca7` / Desktop Video `16.5a1` / kernel `7.0.0-44-generic`；`main` 已前进 37 commits（其中 15 个 runtime commit）⇒ **当前 main 不是 stability verified**，重跑须从 2h 起步。BMD 生产仍是 `0.1.0-885b766` + Control Plane source `8b68f7b4`，当前 main 未部署。Wave 0 队列见 STATE §10；RD-01A 不在本轮。

## 动手前

1. `git fetch`，对齐 `origin/main`（live HEAD 优先于聊天记忆）。
2. 读 STATE **§3–§4**（`scripts/agent/state-scope.sh 3-4`；不要读已退役的 current-work）。
3. 打开任务相关 frozen Authority → **先看代码**再改。
4. **单 Work Packet、单 Writer**；无平行 STATUS/TODO/HANDOFF。

## 门控

- Comet 已退役；勿 `comet resume-probe` 除非用户显式调用 Comet。
- **Cursor = 默认**；Pi/Claude 仅用户显式 `_shared` dispatch。
- Git：仅 `main`；禁止 destructive reset / force push；默认 **不 commit/push**（除非用户要求）。
- BMD 硬件/长稳证据绑定 exact commit/binary；VM 软件 PASS 不替代。

## 边界

VBMF = Broadcast Runtime / Fabric；standalone first；**Runtime owns truth**；与 `media-digital-*` compatible, not dependent。改 frozen Contract 须 assigned packet + 协调者审查。Executor 不得自写 AGENTS/STATE Authority 模型。

## 收工前

1. 跑变更范围内**最低充分**验证（见 agent-toolchain）；不行则 **`NOT RUN`**。
2. 汇报：测试/CI 范围/frozen 偏差（`NONE`）/是否需 BMD deferred。
3. `git status`；不自行标 COMPLETE / stability verified；不 commit（除非要求）。
