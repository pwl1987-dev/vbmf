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
