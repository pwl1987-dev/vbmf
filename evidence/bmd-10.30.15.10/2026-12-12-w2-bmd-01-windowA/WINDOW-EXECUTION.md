# W2-BMD-01 窗口 A 执行报告（2026-12-12）

> **结论：窗口 A 完成，全流程 PASS，生产已恢复窗口前基线。**
> 前提：owner 于 2026-12-12 确认 **BMD（lytv, 10.30.15.10）= 开发/验证测试机**
> （无播出业务/下游路由，播出安全仪式不适用）并下达开跑指令；SDI 信号源
> = 发生器 + 本卡环接（实测 input A 真实出帧 ~25fps）。
> 执行窗口：09:52–09:58 CST 前后（备份始于 08:59）；单 Writer 全程 SSH 远程执行。
> 候选 `fc7abfa` / binary `e2f88617…` 未变；Runtime 产品代码零改动。

## 1. 执行序与结果（对照 WINDOW-PLAN §1–§8、§11 核对表）

| 步 | 内容 | 结果 |
|---|---|---|
| §1.2 | 备份 + 四门可读校验 | ✅ `/var/backups/vbmf-w2-bmd-01-20261212T085937`（ENV_RESTORED_SHA_MATCH 于 §8 复验）|
| §2 | runner 停净（真名 `actions.runner.pwl1987-dev-vbmf.vbmf-bmd-media`，§2-0 原猜测名有误已订正）→ 无活跃命令 → 停参考 agent | ✅ 端口/进程/设备三释放门全绿 |
| §3 | protected 探针重建（合成测试图 = 通道所有权探针） | ✅ PID 3226776，argv/fd 记录，≥5min 稳定 |
| §4 | `install.sh --no-activate` 非激活安装（release 重建 53s+35s）→ 六环核对（current 全程指生产）→ 字节核对 | ✅ 重建 binary = `e2f88617…`（第三次字节复现）|
| §4.5 | `switch-current.sh` 显式 promote | ✅ provenance 复核通过后切换 |
| §5.0 | probe / smoke / cont-smoke 工具链真机首验 | ✅（经 5 处缺陷修复，见 §3）probe r3 PASS + 两 smoke `SMOKE_PASS_NOT_QUALIFICATION` |
| §5 | systemd 候选启动 + readiness（实测相位词） | ✅ Ready/Degraded/Starting/Capturing 语义按 §5.3 修订判读 |
| §5.1 | 短程矩阵 | 见 §2 逐项 |
| §5.2 | cgroup 身份资源确认 | ✅ 无残留；探针全程无损 |
| §6 | 双向回滚演练（停止→确认释放→切换→启动 ×2） | ✅ 两向 provenance 复核 + 端口释放门 + 旧版 `/health Ready devices=3` |
| §8 | 恢复原状态 | ✅ current→885b766、env sha 恢复、HLS 目录从备份还原、探针拆除、runner 复位、生产 Ready devices=3 |

## 2. §5.1 短程矩阵实测

| 项 | 结果 |
|---|---|
| DeckLink 枚举/所有权 | ✅ devices=3；会话期两 ffmpeg 子进程；停止后零残留 |
| 真实 SDI 信号 | ✅ input A（`4fa33dcb…`）真实帧推进 ~25fps（probe r3 frames=527；状态轨迹 Ready→Starting→Capturing t+8s）；**input B（`6ede00d0…`）无信号**（测试台现状） |
| 会话生命周期（经 systemd 候选 + 内部命令面） | ✅ start executed → Capturing poll 6 → frames Δ300–750 → stop executed → released poll 1 |
| Alpha-1 单输出承诺（实测澄清） | 仅首输入物化输出，次设备声明 hls ⇒ 强制纯分析（journal WARN 原文入档）——单路 25fps 是**设计形态**而非信号缺失 |
| HLS | ✅ 隔离目录产出 playlist+segment（首跑曾因 override 失效污染旧目录，见 §3-⑤，已修复并留证 `hls-pollution-evidence/`，旧目录已从备份还原）|
| Watchdog/恢复语义 | ✅ 实测：无信号输入（B）在会话释放后 Degraded → **~30s 升级 ManualRequired**（诚实告警，不假 Capturing；F8 语义的实测样本，**留 owner 裁决**）；重启服务即清除（人工介入路径验证）|
| 正常/异常退出/孤儿 | ✅ SIGKILL MainPID → systemd Restart=on-failure 自愈（NRestarts=1）、零 ffmpeg 孤儿、protected fd 无损、立即回 Ready |
| 控制面一致性 | ✅ 四容器 healthy（Up 2 weeks），双向往返后无串扰 |
| Web Console（D5） | **NOT_RUN**——better-auth 无开放注册面，临时 test identity 未落地；不阻塞其余项，留窗口 B 前置 |
| 故障反例（Starting 取消/迟到成功等） | 隔离单测已覆盖（W2-LIFECYCLE-01），本窗口未重跑真机反例，登记说明 |

## 3. 首验暴露并按缺陷流程修复的 5 处（全部 main exact-HEAD，资格档执行前）

| # | 缺陷 | 修复 commit |
|---|---|---|
| ① | driver `start_session` 以 `$( )` 调用 ⇒ `RESP_LAST` 困在子 shell，probe/churn/cont 全部在判定前中止（12-11 线协议验证只覆盖 query/capabilities，该路径从未真机执行） | `a80c0e0` |
| ② | bootstrap 占位租约 TTL 60s 无属主豁免 ⇒ TTL 内 start_session retryable-Fail；driver 现就绪后固定等待 65s（实测 t+2s Fail / t+77s Pass+25fps） | `a80c0e0` |
| ③ | protected cmdline before/after 捕获不对称（bash tr 留尾空格 vs python strip）⇒ probe r2 误判 protected_unchanged=false | `740956d` |
| ④ | 斜率门 120s 窗无统计意义（实测暖机 +4.6MB/h）⇒ `SLOPE_MIN_WINDOW_S=1800s` 以下 NOT_APPLICABLE（资格档 span≥7140s 不受影响） | `f876ed5` |
| ⑤ | 连续档浸泡窗未裁剪 bring-up/teardown 尾（实测观察时间线 `0,0,0,2,2,2,2,0`）⇒ 浸泡窗=`sessions_active==1` 行；a80c0e0 另含 readiness 相位词修订的 §5.3 判据 | `bfcc560` |

反例测试 40 → **45** 全绿（`test_analyze_long_ffmpeg_v1.py`）；`WINDOW-PLAN §5.3`
readiness 判据按实测修订（{Ready,Degraded,Starting,Capturing}）。

## 4. 首验执行时间线（证据目录）

- `ff-lane-runs/…probe/`：首验失败（缺陷①证据）；`…probe-xdiag/`、`…probe-sigdiag/`：
  strace 定位（SIGTERM si_pid=driver 自身 abort kill）+ 占位租约实验；
- `…probe-r2/`：完整生命周期首次走通，止于缺陷③；
- `…probe-r3/`：**PROBE PASS**（拓扑钉扎：devices=3、ff_children=2、sessions=1、
  frames=527、protected_unchanged=true）；
- `…smoke-092508/`（缺陷④⑤暴露）、`…smoke-093735/`：**SMOKE_PASS**；
- `…cont-smoke-092942/094210/`（⑤暴露）、`…cont-smoke-094811/`：**SMOKE_PASS**；
- `hls-pollution-evidence/`：override 失效污染实证（首跑会话片段入旧目录，
  编号接续 201949+）；`orchestration-logs/`：全部编排日志。
- BMD 侧另有完整 `.ts` 分片与 `hls-before.tgz` 备份（保留于
  `/var/backups/vbmf-w2-bmd-01-20261212T085937`，7 天后可清理）。

## 5. 终态（窗口后）

- `/opt/vbmf/current → 0.1.0-885b766`（provenance verified），agent PID 3272175
  `/health Ready devices=3 active_pipelines=0`——与窗口前基线一致（PID 不同属正常）。
- 端口 127.0.0.1:8080 + 172.17.0.1:50051 由生产持有；无 ffmpeg/gst 残留；
  无 protected 探针残留（窗口前即无）；runner 复位在线。
- 候选目录 `/opt/vbmf/0.1.0-fc7abfa` 保留（目录 + manifest，未激活）；
  工具目录 `~/vbmf-candidates/ff-lane-v1` 与 main `bfcc560` 同步。

## 6. 遗留与窗口 B 前置

1. **窗口 B（正式长稳认证）等 owner 指令**：§7.2 准入序 → probe→smoke→cont-smoke→
   2h→8h→24h→cont-24h（真实 ≈66–67h；driver 每 rung 自含 65s 租约等待，已计入）。
2. **input B 无信号**：不影响资格门（帧推进按 pipelines 总和，input A 单路即可
   满足），但两输入矩阵项如实登记。
3. **D5（Web Console 临时身份）**：窗口 B 前落地或维持 NOT_RUN。
4. **F8 裁决请求**：无信号输入在会话释放后 Degraded→ManualRequired（~30s）是否
   为期望语义，请 owner 拍板（实测入档）。
