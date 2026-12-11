# PR-STAB-01-FF v1 工具构建与验证证据（2026-12-11）

> 状态：**TOOLING READY — 未执行任何资格档，未触碰生产/硬件**。
> 对应 W2-BMD-01 F1/D1：v3 冻结链只能绑定 GStreamer 诊断 binary；本证据记录
> FFmpeg 生产 lane 验收工具（`r64-probe/*ffmpeg-v1*`）的构建、真机线协议验证与
> fail-closed 验证。**2h/8h/24h 仍未运行；窗口仍未授权。**

## 1. 交付物（全部为新增文件；v3 冻结链字节不动）

| 文件 | 作用 |
|---|---|
| `r64-probe/run-long-ffmpeg-v1.sh` | rung wrapper：probe/smoke/2h/8h/24h；fail-closed preflight（PROTECTED_PID 无默认值、端口空闲、binary sha256 钉扎、manifest machine_id、拓扑 pin） |
| `r64-probe/r64-stability-ffmpeg-v1.sh` | 基础驱动：production 模式启动候选 + 每周期完整会话生命周期 + 证据产出（双层端口/protected 检查） |
| `r64-probe/collect-long-ffmpeg-v1.py` | sidecar collector：30s 采样 /proc + health HTTP + runtime JSON-RPC；无 -1 哨兵；postrun 残留/protected 前后 |
| `r64-probe/analyze-long-ffmpeg-v1.py` | 验收权威：阈值逐字拷贝自 v3；lane 映射见 `FFMPEG-LANE-V1.md` |
| `r64-probe/test_analyze_long_ffmpeg_v1.py` | analyzer 单测 22 例（红绿对），macOS 与 BMD Linux 双端 ALL PASS |
| `r64-probe/FFMPEG-LANE-V1.md` | 判据映射表 + 契约 + 显式偏差清单 |

CI：`v3-harness-tooling.yml` 扩展覆盖 FF 文件（analyzer 单测 / py_compile / bash -n /
shellcheck）；v3 检查项不变。

## 2. 承重事实（本次真机验证新证）

1. **FFmpeg 设备寻址按设计成立（F9 假阳性排除）**：上游 FFmpeg（恰为构建 commit
   `1019f8f`）`ff_decklink_init_device` 按 display name **与 `BMDDeckLinkDeviceHandle`**
   精确匹配；agent provider 读的是同一 SDK 属性 ⇒ `-i <bmd_device_handle>` 可寻址。
   `ffmpeg -sources decklink`（BMD 实测）列出 `DeckLink SDI (1)/(2)`；handle 匹配路径
   的真机回归 = `ffmpeg_rt_02`（`#[ignore]`，窗口内执行）。
2. **生产 FFmpeg 组合无 switch plane**：`switch_program` 按不可用拒绝、
   `program_switch` 投影诚实缺席（`null`，wire 实测）。v3 的 switch 循环映射为
   每 cycle 完整会话生命周期（start→dwell→stop→released）。
3. **`capabilities.can_input` 恒 `unknown`**（真机实测）——不是授权信号；授权输入面 =
   `ports[].direction=="input"`（真机实测恰为 2 个 SDI 输入 device UUID）。驱动发现
   逻辑据此实现并离线重放验证 PASS。
4. 内部控制面四方法（`runtime.query`/`command.dispatch`/`events.projection`/
   `agent.health`）线形实测符合 analyzer/collector 假设；快照顶层键
   `devices/ports/resources/sessions/capabilities/program_switch/…`。

## 3. fail-closed 验证矩阵（BMD 实测，生产运行中 ⇒ 全部拒绝）

| 用例 | 预期 | 实测 |
|---|---|---|
| 无参调用 | usage 退出非零 | rc=2 |
| 缺 `PROTECTED_PID` | 拒绝 | rc=1（`:?` 守卫） |
| probe 全 env、生产运行中 | 端口拒绝 | `preflight failed: 8080/50051 already listening…` rc=2 |
| 绕过 wrapper 直接调驱动 | 双层端口拒绝 | `driver preflight failed: 8080/50051…` rc=2，**未启动任何进程** |
| protected 检查对生产 agent PID | 身份不匹配拒绝 | `protected pid identity mismatch: /opt/vbmf/current/bin/media-agent` |
| 资格档缺 `EXPECTED_TOPOLOGY` | 拒绝 | `EXPECTED_TOPOLOGY is required…` |
| 每次拒绝后生产状态 | 不变 | PID 1089012 active，`/health Ready devices=3 pipelines=0` |

## 4. 线协议真机验证（隔离端口 18080/18051，零媒体启动，无设备占用）

- 候选 release binary（`e2f88617…`）+ 生产 manifest 以 production 组合启动：
  `/health Ready devices=3 pipelines=[]`；`runtime.query` 返回完整快照
  （见 `wire-runtime-query-real-snapshot.json`）；进程退场后 18080/18051 释放、
  无 ffmpeg 子进程；生产 PID/健康全程不变。
- 该验证同时证明：候选 production 组合在真机上可引导、可查询、可干净退出
  （端口冲突/管道关闭即退，无残留）。

## 5. 边界（如实声明）

- 驱动的**会话生命周期路径（start→Capturing→stop）与 analyzer 的真实数据面尚未在
  真机执行**——需要窗口（真实 SDI 信号 + protected output + 生产停止）。
  probe→smoke→2h→8h→24h 顺序见 `WINDOW-PLAN.md` §FF-lane。
- 若 SDI 无信号：probe 如实失败并登记 NOT_RUN（绝不以 SelfTest 冒充）。
- 本 lane 的 STABILITY VERIFIED 名义为 **PR-STAB-01-FF v1（FFmpeg 生产 lane）**；
  与 GStreamer v3 结果互不替代。

## 6. 本目录文件

- `EVIDENCE.md`（本文）
- `wire-runtime-query-real-snapshot.json` — 真实 runtime.query 快照（隔离端口实测）
- `logs/wire-validation-health.json` — 隔离启动 /health
- `logs/wire-validation-svc.log` — 隔离启动 svc 日志（RUST_LOG=info）
- 逐文件 sha256 见 `SHA256SUMS.txt`
