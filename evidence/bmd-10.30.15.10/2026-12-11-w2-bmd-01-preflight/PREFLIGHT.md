# W2-BMD-01 候选重新核验 / 验收环境选择 / 维护窗口准备

> 状态：**PREFLIGHT COMPLETE — WINDOW NOT AUTHORIZED**。
> 生产服务、生产 DeckLink、生产制品均未被替换；无媒体启动、无设备占用。
> 结论：软件面与无硬件 Runtime 冒烟通过；**真实硬件、回滚演练、2h/8h/24h 均未执行**。
> 已发现一个必须先由 owner 裁决的冻结契约冲突：PR-STAB-01 v3 只能绑定 GStreamer
> 诊断 binary，无法绑定生产 FFmpeg release binary。详见 §9/F1。

## 1. 核验输入与基线

| 项 | 值 |
|---|---|
| GitHub live main / local HEAD / origin/main | `92adad94df8ccb721e27ca5ce0c896b41b11220a` |
| 工作树 | clean；无未推送提交 |
| 候选代码 commit | `fc7abfa8cd9ff03a47746f0bda6f0959af7a7aac` |
| main 与候选差异 | 仅 `.project/STATE.md` + `evidence/**`；产品代码零差异（`git diff fc7abfa..92adad9` 为空） |
| exact-HEAD CI @ `92adad9` | 10/10 success（media-agent 7 + v3-harness + control-plane + doc-consistency） |
| BMD | `lytv@10.30.15.10`，Ubuntu 26.04，kernel `7.0.0-44-generic` |
| 生产 agent | `/opt/vbmf/current -> /opt/vbmf/0.1.0-885b766`，PID `1089012`，`Restart=on-failure` |

## 2. 制品核验

### 2.1 media-agent

| 项 | 值 | 结论 |
|---|---|---|
| 冻结 binary | `/home/lytv/vbmf-candidates/fc7abfa/bin/media-agent`，sha256 `e2f88617…ee958b` | 存在、可执行 |
| 独立重建 | 从 exact 源码树以同一命令重建，sha256 同为 `e2f88617566bcb461a675ecb6ad09a54b958f6c5d24785f8ad0a9ae937ee958b` | **可复现** |
| gates binary | `/home/lytv/vbmf-candidate-target-fc7abfa/release/media-agent-gates`，sha256 `8e2736d0…f9fa6f` | 由 `bmd,ffmpeg-backend,gates` 构建 |
| 构建 features | `bmd,ffmpeg-backend`（release） | 与生产一致 |
| 源归档（CANDIDATE 记录值） | `3410d7e7…b4c5` | **原文件未保留，无法复算该哈希** |
| 源归档（本次重建） | `/home/lytv/vbmf-candidates/fc7abfa/vbmf-fc7abfa.tar.gz`，sha256 `bbd0deb7…b23d8f`，embedded commit `fc7abfa…` | 1,925 文件内容与 BMD 源码树逐文件一致；可作为部署归档 |
| 回滚制品 | `/opt/vbmf/0.1.0-885b766/bin/media-agent`，sha256 `564a6d95…a63b`，manifest `bmd,ffmpeg-backend` | 存在、可执行；`ldd` 仅 libc/libgcc |

> 归档哈希差异说明：原记录 `3410d7e7…` 的文件未在 BMD/本机保留；本次从本地 exact commit
> `fc7abfa` 重新 `git archive`，embedded commit 正确，解包内容与 BMD 候选树 1,925 个文件
> 逐文件 sha256 一致。重建 release binary 与冻结 binary 字节相同 ⇒ 归档打包差异不影响代码/制品身份。
> 部署 manifest 将记录**本次实际使用的** `bbd0deb7…`，不伪造原哈希。

### 2.2 Control Plane / Web Console（端到端认证必须记录）

| 项 | 生产当前 | 候选 `fc7abfa` |
|---|---|---|
| Control Plane source | `8b68f7b4b6a840e979db500d38502b1c5a3624d0` + 2 个本地 ops 修改 | `fc7abfa…` |
| Fastify image | `sha256:3ff36ebb8be8db613f4578780e133fb95572027c9d74f303768f80af910d05b7`（2026-11-26） | `sha256:f1efe8d7a27413cc876b82bc8dad3ed5993242225337eee0b7ae9501e2719961`（2026-12-11，label revision=fc7abfa） |
| Web Console image | `sha256:9103b513b6e4ca605097e06e1678bb3030bb04e192310d8cd9833358e339b874`（2026-11-12，**未打 tag**） | `sha256:c42cbc68c119d1729b1e57581bf7cf7eda81c5dfa18d5db7b427c6da3a14bd24`（2026-12-11，label revision=fc7abfa） |
| nginx | `nginx:1.27-alpine` `sha256:65645c7b…2a10`（运行 1.27.5） | 不重建 |
| PostgreSQL | `postgres:17-alpine` `sha256:b0f9560a…2b24`，server 17.11 | 不重建 |
| DB migrations | `0000`–`0004` | **无新增 migration**；仅 `db/index.ts` 增加 pool/statement 超时 |
| Compose/nginx | `ops/compose.bmd-acceptance.yml` sha256 `a1fc31a4…d2ed`；`ops/nginx/default.conf` sha256 `675c0a97…beb91` | 与生产本地修改内容一致（HLS ro mount + `/hls/`） |

> 候选 control-plane 代码含 W1/WCO 修复（`8b68f7b4..fc7abfa` 共 49 文件），但生产仍是旧
> Fastify/Web 镜像。是否在维护窗口替换生产控制面，属于 owner 决策（§10/D2）。

## 3. 环境与硬件

| 项 | 观测值 |
|---|---|
| Rust | `rustc 1.98.0` / `cargo 1.98.0` |
| Desktop Video | `16.5a1`（sysfs / dpkg / modinfo 一致） |
| GStreamer | 1.28.2（decklink 插件 1.28.2） |
| FFmpeg | `git-2026-08-23-1019f8f` + allcodec |
| machine-id | `709ceacda35847a6b61350397eef8a39` |
| PCIe | `04:00.0` DeckLink Mini Monitor 4K；`44:00.0` / `45:00.0` DeckLink SDI/Duo/Quad |
| /dev | `dv0`、`dv1`、`io0`，均 root:root 0666 |
| DeviceBindingManifest | `SDI-IN-1` handle `46:00000000:002e4500` → gst 0；`SDI-IN-2` handle `46:00000000:002e4400` → gst 1；`MINI-MON-4K` handle `83:1a66443b:00000000` → gst 2（output） |

## 4. 生产现状（只读核验）

- `vbmf-media-agent.service`：active/running，PID `1089012`，NRestarts=0；`/health` =
  `{"state":"Ready","devices":3,"active_pipelines":0,"dropped_bus_events":0,"clock_lost_events":0}`。
- 生产 agent 无 `/dev/blackmagic` fd；无 ffmpeg/gst 子进程 ⇒ 当前未占用 DeckLink 媒体面。
- 端口：`127.0.0.1:8080`、`172.17.0.1:50051` 属生产 agent；`0.0.0.0:8081` 为控制面 nginx。
- 控制面：project `ops`，config files `ops/docker-compose.yml` + `ops/compose.bmd-acceptance.yml`；
  容器 `ops-nginx-1` / `ops-fastify-1` / `ops-db-1` / `ops-web-1` 均 healthy；nginx 已挂载
  `/var/lib/vbmf/hls` 到 `/usr/share/nginx/html/hls`。
- DB：11 条 command（10 completed / 1 failed，均 terminal；最后一条 2026-11-27T13:00Z）；
  `auth_user=4`，`auth_session=0`；无活跃命令/会话。
- `/var/lib/vbmf/hls` 有 2026-11-27/12-02 的旧切片与 `index.m3u8`（非活跃会话残留）；
  窗口内应备份后清理，不能把旧切片当成本次证据。
- 历史受保护输出进程 `PID 992634`（后期 v3 为 `PID 5725`）已不存在；当前无
  `gst-launch-1.0 … decklinkvideosink device-number=2` 进程。

### 4.1 核验方法边界（如实披露）

在只读核验中曾执行 `/opt/vbmf/current/bin/media-agent --version`。该 binary 没有 version
flag，实际进入了一次 bootstrap；因 `8080/50051` 已被生产实例占用而退出。复核结果：
生产 PID `1089012`、端口、`/health`、设备 fd、媒体子进程均未变化；无持续进程/无持久
lease。后续不再对生产 binary 做任何执行式探测。

## 5. 验收环境选择

### 5.1 可行的隔离验证（已完成）

- **无 DeckLink、无生产端口**：候选 release binary 以 `MEDIA_AGENT_NETWORK_BINDING` +
  独立 `18080/18051/19351` 端口启动；`/health Ready devices=0`，无 `/dev/blackmagic` fd，
  SIGTERM exit 0。
- **候选 gates 的 RTMP→FFmpeg→HLS gate**：`VBMF_FFMPEG_RTMP_SOURCE=1` 隔离运行，
  `RF_SRC_RTMP_01_BMD_SOURCE_RECOVERY_PASS`：D10 startup、source h264/aac signal_verified、
  publisher disconnect recovery、teardown、publisher_orphan=NONE、listener released。
- **候选 Fastify + Web + 隔离 Postgres + 候选 agent**：在 `127.0.0.1:18081`（Fastify host
  network）、`18082`（Web 静态）、`15434`（隔离 DB）运行；未触碰生产容器/端口/DB。
  - 未认证 `/api/v1/runtime` → 401；认证后 → 200 规范化 runtime snapshot。
  - `POST /api/v1/sessions` → `executed`；session `running/outputs=hls`。
  - 真实 RTMP 推流 → FFmpeg child 164 帧、HLS 分片、`state=Capturing`、SignalVerified。
  - `POST /api/v1/sessions/{id}/stop` → `executed`；runtime `released`、resource `available`、
    无 ffmpeg 残留、19351 listener 关闭。
  - Web 静态 `GET /` → 200；浏览器 UI 登录/操作旅程未执行（无生产 operator 凭据）。

> 隔离测试第一次因 Docker 容器无法访问宿主 `172.17/172.19` 的 agent RPC 而超时；
> 改用 Fastify `network_mode: host` + `127.0.0.1` 后通过。这是测试拓扑问题，不是产品缺陷。

### 5.2 必须独占窗口的部分

- v3 冻结 preflight 要求 `8080/50051` 空闲且存在 protected device-2 PID/argv；生产 agent
  当前占用 `8080/50051`，protected 进程不存在。
- 生产当前未占用 DeckLink 媒体面，但验收要打开设备、真实 SDI 输入/输出、重建 protected
  output；按 owner 指令，未获窗口不得占用生产 DeckLink。
- 无备用 DeckLink 主机；无法用 VM/容器替代真实硬件证据。
- 结论：软件/无硬件部分可隔离完成；**真实硬件、回滚、长稳必须独占窗口**。

## 6. Protected Output 基线（待窗口重建）

历史命令（多份 evidence 一致）：

```bash
gst-launch-1.0 -e videotestsrc is-live=true pattern=ball \
  ! video/x-raw,format=UYVY,width=1920,height=1080,framerate=25/1 \
  ! decklinkvideosink device-number=2 mode=1080p25
```

- 物理设备：`MINI-MON-4K`（PCI `04:00.0`），binding `gst_device_number=2`，direction=output。
- 历史 PID `992634` / `5725` 已不存在；**不得复用历史 PID，不得伪造 protected process**。
- 窗口内重建时必须记录：新 PID、启动时间、argv、owner、实际 `device-number` 与物理设备
  对应、输出信号/连续性、验收期间是否中断/被抢占。
- v3 runner 的 preflight 会校验 `/proc/<pid>/cmdline` 含
  `decklinkvideosink*device-number=2*`；collector 会记录 before/after cmdline 并要求不变。

## 7. 实测结果（无硬件）

| 测试 | 结果 |
|---|---|
| 候选 release network-only 启动/停止 | PASS：health 200 `Ready devices=0`，无 device fd，SIGTERM exit 0，listener clean |
| 候选 gates RTMP source/recovery/teardown | PASS：见 `logs/candidate-gates-rtmp-source.log` |
| 候选控制面 + 候选 agent + 隔离 DB | PASS：401 未认证；认证 200 runtime；start/stop executed |
| RTMP 推流 → FFmpeg → HLS | PASS：164 帧、HLS 分片、Capturing、SignalVerified |
| stop 后资源/进程 | PASS：session released、resource available、无 ffmpeg 残留 |
| 生产未受影响 | PASS：PID/端口/health 未变，无媒体子进程 |

## 8. 验证等级（严格区分）

| 等级 | 结论 | 依据 |
|---|---|---|
| SOFTWARE VERIFIED | **YES（候选变更范围）** | exact-HEAD CI 10/10；BMD 软件矩阵；二进制可复现；隔离控制面/agent 旅程 |
| RUNTIME SMOKE VERIFIED | **YES（仅无硬件 network-only / FFmpeg→HLS）** | §7；不含 DeckLink |
| HARDWARE VERIFIED | **NOT_RUN** | 未打开 DeckLink、未接真实 SDI、未重建 protected output |
| STABILITY VERIFIED | **NOT_VERIFIED** | v3 2h/8h/24h 未运行；且存在 §9/F1 lane 绑定冲突 |
| PRODUCTION READY | **NOT_VERIFIED** | 未部署、未硬件验收、未长稳、生产控制面仍为旧镜像 |
| NOT_RUN / DEFERRED | DeckLink live smoke、真实音视频/SRT/切换、Web Console 浏览器旅程、rollback drill、protected output、2h/8h/24h | 需 owner 窗口/授权 |

## 9. 阻塞与发现

### F1（Critical，冻结契约冲突）v3 只能绑定 GStreamer 诊断 binary

- 候选生产 binary `e2f88617…` 构建 features = `bmd,ffmpeg-backend`。
- `r64-probe/run-long-v3.sh` → 基础驱动固定 `scripts/build-bmd.sh`（`bmd,gstreamer` debug）
  → `target/debug/media-agent`，并以 `MEDIA_AGENT_MODE=diagnostic` + `VBMF_DIAG_INPUTS=2`
  自动启动 GStreamer 诊断管线；analyzer 还含 GStreamer pad-probe/topology 判据。
- 因此 v3 **无法**运行/绑定生产 FFmpeg release binary；历史 v3 也是
  `bmd,gstreamer` debug（source `8b68f7b4`，binary md5 `c569aca7`），并非生产 binary。
- 结论：不能把 GStreamer v3 结果扩展为 FFmpeg 生产 binary 的稳定性证据（也与用户
  “不把 FFmpeg 认证结果扩展为 GStreamer 硬件认证”的边界一致）。
- 需要 owner 裁决：A) 为 FFmpeg 生产 lane 增加受控长稳验收工具；B) 明确 GStreamer v3
  stability + FFmpeg smoke 的双 lane 认证边界；C) 暂缓长稳。**在裁决前不得启动 2h/8h/24h。**

### F2（High，部署范围）候选控制面/Web 未部署

- 生产 Fastify/Web 镜像早于 `fc7abfa`；候选镜像已构建并记录，但未替换生产。
- 若只部署 media-agent，端到端 Web Console 旅程验证的是旧控制面 + 新 agent；
  若同时部署候选控制面/Web，需增加镜像回滚与 DB 兼容验证（无新 migration，风险可控）。
- 建议第一窗口只替换 media-agent，控制面保持生产；候选控制面在隔离端口已验证，
  生产替换另开 owner 授权窗口。

### F3（Medium，工具链 Authority 差异）

- 候选在 BMD 用 Rust `1.98.0` 构建/测试；`CI_RUNNER_STRATEGY.md` §15.7 的 runner
  Authority 为 `1.98.1`；仓库无 `rust-toolchain.toml` 固定版本。
- 候选 binary 与 CI 代码同一 commit，但工具链 patch 不同。未擅自重建。
- 建议：接受 `1.98.0`（所有 BMD 构建/测试同源）或由 owner 决定用 `1.98.1` 重建并
  重走软件矩阵；不得静默混用。

### F4（Medium，源归档原文件缺失）

- CANDIDATE 记录的 `3410d7e7…` 归档文件未保留；已从 exact commit 重建
  `bbd0deb7…`，内容/embedded commit/二进制可复现性均已验证。部署记录使用新哈希。

### F5（High，Web Console 认证）

- 生产 DB 有 4 个 auth user、0 个 auth session；无可用 operator 凭据。
- 浏览器 Web Console 旅程需要 owner 提供一次性 operator API key/session，或授权在
  维护窗口创建临时 test identity（仅验收、事后撤销）。不得把凭据写入日志/证据。

### F6（Low，HLS 残留）

- `/var/lib/vbmf/hls` 有旧切片；窗口内先备份再清理，避免旧证据污染新会话。

### F7（Unknown，真实 SDI 信号）

- 历史 2026-08-26 曾记录三块卡 `0 buffer`（无 SDI 信号）；当前无媒体会话，无法确认。
- 窗口内必须先做非破坏性信号探测；无信号则相关项登记 NOT_RUN，不得用 SelfTest 冒充
  真实硬件证据。

### F8（Medium，健康语义文档/测试冲突）

- 实测：session 因 publisher disconnect 进入 `Degraded`，`stop_session` 释放后
  `/health` 仍为 `Degraded`（0 active sessions）。
- 现有单测 `health::tests::released_with_degraded_pending_keeps_degraded` **有意**要求
  Degraded 保持，直到 `recovered` 或新会话（`SessionCreated` 空闲重置）。
- 冻结 `STANDALONE_MEDIA_AGENT_OPERATIONS.md` §Readiness 写“Degraded … 等 recovered/
  会话归零回落”，与测试语义不完全一致。
- 本轮未改代码（保持 candidate 不变）。建议 owner 裁决：保留 fail-closed 的
  “Degraded 需 recovered/新会话”语义并修正文档，或明确要求会话归零清除 Degraded。
  **这不是当前硬件验收的阻塞项**，但属于状态真实性/文档一致性债务。

## 10. 需要 owner 的决策

| # | 决策 | 推荐 |
|---|---|---|
| D1 | v3 长稳绑定哪个 lane？ | 若目标是认证生产 `e2f88617`，必须新增 FFmpeg lane 验收工具；否则明确 STABILITY 只对 GStreamer lane 成立，PRODUCTION READY 不成立 |
| D2 | 窗口是否替换候选控制面/Web？ | 第一窗口只替换 media-agent；候选控制面保持隔离验证，另开窗口 |
| D3 | 是否接受 Rust 1.98.0 候选？ | 接受（BMD 全量同源）；若要 1.98.1，先重建+重跑软件矩阵再冻结 |
| D4 | 是否接受重建归档 `bbd0deb7…`？ | 接受；原 `3410d7e7…` 文件已不可得，内容/二进制已逐字节验证 |
| D5 | Web Console 浏览器旅程如何认证？ | 提供一次性 operator API key/session；或授权创建临时 test identity |
| D6 | 健康语义 F8 | 保留 fail-closed，修正文档；不建议在无裁决时改 reducer |
| D7 | force-release / HLS start-number / ENDLIST / required contexts | 维持本轮延期，不新增危险 API |

## 11. 证据文件

`logs/preflight-capture.txt`、`logs/candidate-network-only-boot.log`、
`logs/candidate-gates-rtmp-source.log`、`logs/isolated-cp-agent.log`、
`logs/isolated-api-evidence.txt`、`logs/isolated-publisher.log`、`logs/isolated-compose.yml`、
`logs/health-semantics-conflict.txt`。逐文件 sha256 见同目录 `SHA256SUMS.txt`。
