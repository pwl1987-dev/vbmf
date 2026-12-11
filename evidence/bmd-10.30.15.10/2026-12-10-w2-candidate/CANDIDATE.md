# W2 BMD 资格认证候选（2026-12-10）

> 状态：**FROZEN_SOFTWARE_CANDIDATE**。仅构建与软件验证；**未部署、未占用 DeckLink、未跑长稳**。
> 生产 `/opt/vbmf/current` 与 `vbmf-media-agent.service` 未被修改。

## 代码与制品

| 项 | 值 |
|---|---|
| Source commit | `fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac` |
| Source archive sha256 | `3410d7e780da5d2e7ea357ebf931b93395429b52f8c175fc92823719252db4c5` |
| Build host | `10.30.15.10` (lytv) |
| Build command | `DECKLINK_SDK_INCLUDE=<SDK>/Linux/include cargo build --release --features bmd,ffmpeg-backend --bin media-agent` |
| Toolchain | rustc/cargo `1.98.0` (`88d9e12ae` / `797e8a9bc`) |
| Artifact | `/home/lytv/vbmf-candidates/fc7abfa/bin/media-agent` (2,916,696 bytes) |
| Artifact sha256 | `e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b` |
| Built at | `2026-12-10T22:08:43+08:00` |

## 环境与配置引用

| 项 | 值 |
|---|---|
| Desktop Video | `16.5a1` |
| Kernel | `7.0.0-44-generic` |
| Machine ID | `709ceacda35847a6b61350397eef8a39` |
| Hardware | `04:00.0` DeckLink Mini Monitor 4K；`44:00.0` / `45:00.0` DeckLink SDI/Duo/Quad |
| Device nodes | `/dev/blackmagic/dv0`, `dv1`, `io0` |
| Production env | `/etc/vbmf/media-agent.env` sha256 `f96a290e…9418` |
| Device binding | `/etc/vbmf/device-binding.json` sha256 `712b580a…b9f` |
| RPC bind / HLS dir | `172.17.0.1:50051` / `/var/lib/vbmf/hls` |

## 回滚

| 项 | 值 |
|---|---|
| Version | `0.1.0-885b766` |
| Path | `/opt/vbmf/0.1.0-885b766` |
| Binary sha256 | `564a6d95dfcac970d9a3a4721d22694809dafee631d65d509547125f0e26a63b` |
| Install manifest | `/opt/vbmf/0.1.0-885b766/install-manifest.json` |
| Archive sha256 | `fa71dae3c67847cb8deb6e98475ffbf561152ed72d6b2a9e7c77757c3bcc082a` |

## 验证范围（软件）

- mock 591 / ffmpeg 416（2 ignored real-binary）/ gstreamer 419，全部 0 failed。
- 真实 FFmpeg lifecycle ignored 测试：RPC start → 连接线程退出 → 帧推进 → recover 代际重置 PASS。
- 双 GStreamer SelfTest 会话：A 故障不触发 B、停 A 后 B 继续、A 迟到事件不归因 B PASS。
- clippy mock/ffmpeg/bmd+gstreamer `-D warnings`、fmt、gates 371、docs 全量 PASS。
- 历史 exact-HEAD CI `e960db5` 10/10；最终候选 `fc7abfa` 的 exact-HEAD CI 以 GitHub run 记录为准。

## 未验证（不得继承）

- BMD 部署候选、rollback/forward drill、provenance 六环链。
- DeckLink live smoke、真实音视频/SRT/硬件切换/故障恢复。
- 2h → 8h → 24h 长稳 ladder（需 owner 独占窗口；8080 被生产占用，protected device-2 PID 992634 不存在）。
- 生产 control-plane 对本候选的完整旅程。

## 授权边界

无生产窗口授权。候选仅构建冻结；不得替换 `/opt/vbmf/current`、不得停止/重启生产服务、不得抢占 DeckLink。

## 2026-12-11 W2-BMD-01 preflight addendum

- **源归档**：CANDIDATE 原记录 `3410d7e780…b4c5` 的归档文件未在 BMD/本机保留；已从 exact
  commit `fc7abfa` 重新 `git archive` 为
  `/home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz`
  （sha256 `bbd0deb7dbf092d2c4845f724e48fa62c5d7d07838fc869267ef1d9c64b23d8f`，
  embedded commit `fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac`）。解包 1,925 文件与 BMD
  候选源码树逐文件 sha256 一致；从该树独立重建 release binary 得到与冻结值完全相同的
  `e2f88617…ee958b`。部署记录必须使用 `bbd0deb7…`，不得伪造原哈希。
- **gates binary**：`bmd,ffmpeg-backend,gates` release
  `/home/lytv/vbmf-candidate-target-fc7abfa/release/media-agent-gates`
  sha256 `8e2736d0670f15147826327715fc1433baf93b63a57857470d927d2634f9fa6f`。
- **Control Plane / Web Console 候选制品**（exact source `fc7abfa`）：
  Fastify `sha256:f1efe8d7a27413cc876b82bc8dad3ed5993242225337eee0b7ae9501e2719961`；
  Web `sha256:c42cbc68c119d1729b1e57581bf7cf7eda81c5dfa18d5db7b427c6da3a14bd24`。
  生产当前仍为 Fastify `3ff36ebb…` / Web `9103b513…`（未替换）。
- **工具链差异**：BMD 候选构建/验证使用 Rust `1.98.0`；CI runner Authority 为 `1.98.1`
  （`CI_RUNNER_STRATEGY.md` §15.7），仓库无 `rust-toolchain.toml`。未擅自重建；候选身份
  绑定 `1.98.0`。
- **v3 lane 冲突**：`r64-probe/run-long-v3.sh` 固定 `bmd,gstreamer` debug + diagnostic
  auto-start，无法绑定本候选的 `bmd,ffmpeg-backend` release binary。GStreamer v3 结果
  不得扩展为 FFmpeg 生产 binary 的稳定性证据；长稳启动前须 owner 裁决 lane。
- **无硬件 runtime smoke（2026-12-11）**：候选 release network-only 启动/停止 PASS；
  gates RTMP source/recovery/teardown PASS；隔离 Fastify+Web+DB+候选 agent 的
  start→RTMP→HLS→Capturing→stop→released 旅程 PASS。**DeckLink 未打开、未占用**。
- 详见 `evidence/bmd-10.30.15.10/2026-12-11-w2-bmd-01-preflight/PREFLIGHT.md` 与
  `WINDOW-PLAN.md`。

