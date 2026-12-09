/**
 * Same-origin API client (WCE-01B)。
 *
 * 永久边界：
 * - 浏览器只允许打 `/api/v1/*`、`/events/v1/stream`、`/health/*`；
 * - 禁止 http(s):// 远程 host、禁止 `:50051`、禁止 `/internal/*`；
 * - x-api-key 从内存注入；不写 URL，不写日志，不写 telemetry；
 * - HTTP 4xx/5xx 必须真实展示——HTTP 200 ≠ Runtime success；
 * - 所有响应经 ErrorEnvelope surface mapping。
 */
import { getApiKey } from "../auth/credentials.ts";
import { noteRateLimited } from "./rateLimit.ts";
import type {
  CommandOperationBody,
  ErrorEnvelope,
  HealthLayersResponse,
  HealthLiveResponse,
  RuntimeSnapshot,
  StartSessionBody,
} from "./schemas.ts";

export type ApiResult<T> =
  | { kind: "ok"; status: number; body: T }
  | { kind: "error"; status: number; envelope: ErrorEnvelope };

export class ApiClientError extends Error {
  readonly status: number;
  readonly envelope: ErrorEnvelope;
  constructor(status: number, envelope: ErrorEnvelope) {
    super(`api error ${envelope.error.code} (${status}): ${envelope.error.message}`);
    this.name = "ApiClientError";
    this.status = status;
    this.envelope = envelope;
  }
}

/** 静态机检：禁止任何运行时出现直接连 agent 的字面量。 */
const FORBIDDEN_PATTERNS = [
  /:\/\/[^/]*media-agent/i,
  /:50051\b/,
  /\/internal\//i,
  /localhost:5173\/internal/i,
];

function assertSameOrigin(url: string): void {
  if (!url.startsWith("/")) {
    throw new Error(
      `WEB-CONSOLE-ENTRY-01 red line: api client only accepts same-origin absolute paths, got ${url}`,
    );
  }
  for (const pattern of FORBIDDEN_PATTERNS) {
    if (pattern.test(url)) {
      throw new Error(
        `WEB-CONSOLE-ENTRY-01 red line: api client refused path matching ${pattern} (${url})`,
      );
    }
  }
}

/** 客户端默认超时（ms）：挂起的 fetch 不再永久 pending。后端 command.dispatch
 *  上限 10s（agentControlClient），此处取 30s 兜底网络/排队抖动；可被 timeoutMs 覆盖。 */
const API_FETCH_TIMEOUT_MS = 30_000;

interface RequestInit {
  method?: "GET" | "POST" | "DELETE";
  body?: unknown;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  /** 覆盖默认超时（ms）；特殊长请求或测试用。 */
  timeoutMs?: number;
  /** 测试注入：替代全局 fetch。生产路径不传。 */
  fetchImpl?: typeof fetch;
}

export async function apiFetch<T>(path: string, init: RequestInit = {}): Promise<ApiResult<T>> {
  assertSameOrigin(path);
  const headers: Record<string, string> = { ...(init.headers ?? {}) };
  const apiKey = getApiKey();
  if (apiKey !== null) {
    headers["x-api-key"] = apiKey;
  }
  if (init.body !== undefined && headers["content-type"] === undefined) {
    headers["content-type"] = "application/json";
  }

  const fetchImpl = init.fetchImpl ?? fetch;
  // 默认超时 + 调用方 signal 取先触发者：挂起的 fetch 不再永久 pending。
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), init.timeoutMs ?? API_FETCH_TIMEOUT_MS);
  const relayCallerAbort = (): void => controller.abort();
  init.signal?.addEventListener("abort", relayCallerAbort, { once: true });
  let response: Response;
  let text: string;
  try {
    response = await fetchImpl(path, {
      method: init.method ?? "GET",
      headers,
      ...(init.body !== undefined ? { body: JSON.stringify(init.body) } : {}),
      signal: controller.signal,
    });
    // 2026-12-10 复核：body 读取必须仍在超时/取消覆盖内——原实现拿到响应头
    // 就 clearTimeout，服务端 send headers 后卡 body 会永久 pending。
    text = await response.text();
  } catch (err) {
    // 网络层失败（Fastify 不可达、CORS、abort/超时）→ 统一视为 DEPENDENCY_UNAVAILABLE。
    const message = err instanceof Error ? err.message : String(err);
    const envelope: ErrorEnvelope = {
      error: {
        code: "DEPENDENCY_UNAVAILABLE",
        message: `network failure: ${message.slice(0, 240)}`,
        request_id: "client-generated",
        retryable: true,
      },
    };
    return { kind: "error", status: 0, envelope };
  } finally {
    clearTimeout(timer);
    init.signal?.removeEventListener("abort", relayCallerAbort);
  }

  if (response.status === 429) {
    const raw = response.headers.get("retry-after");
    const sec = raw === null ? Number.NaN : Number(raw);
    noteRateLimited(Number.isFinite(sec) && sec > 0 ? sec * 1000 : null);
  }

  let parsed: unknown;
  try {
    parsed = text.length === 0 ? null : JSON.parse(text);
  } catch {
    const envelope: ErrorEnvelope = {
      error: {
        code: "INTERNAL_ERROR",
        message: "response body is not JSON",
        request_id: "client-generated",
        retryable: false,
      },
    };
    return { kind: "error", status: response.status, envelope };
  }

  if (response.ok) {
    return { kind: "ok", status: response.status, body: parsed as T };
  }
  if (isErrorEnvelope(parsed)) {
    return { kind: "error", status: response.status, envelope: parsed };
  }
  // 5xx 且非 envelope 形态：兜底 INTERNAL_ERROR envelope，绝不假装成功。
  const envelope: ErrorEnvelope = {
    error: {
      code: response.status >= 500 ? "INTERNAL_ERROR" : "VALIDATION_ERROR",
      message: typeof parsed === "object" && parsed !== null ? JSON.stringify(parsed).slice(0, 240) : String(parsed).slice(0, 240),
      request_id: "client-generated",
      retryable: response.status >= 500,
    },
  };
  return { kind: "error", status: response.status, envelope };
}

function isErrorEnvelope(value: unknown): value is ErrorEnvelope {
  if (typeof value !== "object" || value === null) return false;
  const err = (value as { error?: unknown }).error;
  if (typeof err !== "object" || err === null) return false;
  const obj = err as Record<string, unknown>;
  return (
    typeof obj["code"] === "string" &&
    typeof obj["message"] === "string" &&
    typeof obj["request_id"] === "string" &&
    typeof obj["retryable"] === "boolean"
  );
}

/**
 * `apiCall` 抛出 ApiClientError（非 2xx）；OK 路径返回 typed body。
 * 调用方应捕获 ApiClientError 并把 envelope 渲染给 operator——不得吞掉。
 */
export async function apiCall<T>(path: string, init?: RequestInit): Promise<T> {
  const result = await apiFetch<T>(path, init);
  if (result.kind === "error") {
    throw new ApiClientError(result.status, result.envelope);
  }
  return result.body;
}

// ---------- 强类型 endpoint helpers（与 ROUTE_SCHEMAS 一一对应） ----------

/**
 * SDK-01D dogfood：端点 helpers 切换到 @vbmf/sdk（VbmfClient）。本文件保留：
 * - `apiFetch`（泛型 ApiResult 包装 + same-origin 红线拦截器 ——
 *   check_web_console_red_lines.py 静态 gate 依赖的运行时自防回归）；
 * - `ApiClientError` 与既有导出形态（pages/tests 消费面不变）。
 * SDK 的 VbmfApiError 在此被映射回 ApiResult error 分支 —— UI 消费语义零变化。
 */
import { VbmfClient, VbmfApiError, type AlarmItem } from "@vbmf/sdk";

let testFetchImpl: typeof fetch | null = null;

export function setTestFetchImpl(impl: typeof fetch | null): void {
  testFetchImpl = impl;
}

function sdkClient(): VbmfClient {
  return new VbmfClient({
    baseUrl: "",
    credentialProvider: () => getApiKey() ?? "",
    ...(testFetchImpl !== null ? { fetchImpl: testFetchImpl } : {}),
  });
}

/** SDK 抛错 → ApiResult error 分支（保留 status/envelope 形态）。 */
async function toResult<T>(p: Promise<T>): Promise<ApiResult<T>> {
  try {
    return { kind: "ok", status: 200, body: await p };
  } catch (err) {
    if (err instanceof VbmfApiError) {
      if (err.status === 429) noteRateLimited(err.retryAfterMs);
      return { kind: "error", status: err.status, envelope: err.envelope };
    }
    throw err;
  }
}

export function getRuntime(signal?: AbortSignal): Promise<ApiResult<RuntimeSnapshot>> {
  return toResult(sdkClient().getRuntime(undefined, signal));
}

export function postStartSession(
  body: StartSessionBody,
  idempotencyKey: string,
  signal?: AbortSignal,
): Promise<ApiResult<CommandOperationBody>> {
  return toResult(sdkClient().startSession(body, idempotencyKey, signal));
}

export function postStopSession(
  sessionId: string,
  idempotencyKey: string,
  signal?: AbortSignal,
): Promise<ApiResult<CommandOperationBody>> {
  return toResult(sdkClient().stopSession(sessionId, idempotencyKey, signal));
}

export function postReleaseSession(
  sessionId: string,
  idempotencyKey: string,
  signal?: AbortSignal,
): Promise<ApiResult<CommandOperationBody>> {
  return toResult(sdkClient().releaseSession(sessionId, idempotencyKey, signal));
}

export function getCommand(
  commandId: string,
  signal?: AbortSignal,
): Promise<ApiResult<CommandOperationBody>> {
  return toResult(sdkClient().getCommand(commandId, signal));
}

export function getHealthz(signal?: AbortSignal): Promise<ApiResult<HealthLayersResponse>> {
  return toResult(sdkClient().health(signal));
}

export function getHealthLive(signal?: AbortSignal): Promise<ApiResult<HealthLiveResponse>> {
  return toResult(sdkClient().healthLive(signal));
}

// ---------- HI-01D: alarms（投影派生事实 + awareness ack） ----------

export function getAlarms(
  opts: { active?: boolean; severity?: "warning" | "error"; limit?: number; beforeId?: string } = {},
  signal?: AbortSignal,
): Promise<ApiResult<{ alarms: AlarmItem[]; count: number }>> {
  return toResult(sdkClient().listAlarms(opts, signal));
}

export function getAlarm(alarmId: string, signal?: AbortSignal): Promise<ApiResult<AlarmItem>> {
  return toResult(sdkClient().getAlarm(alarmId, signal));
}

/**
 * Operator awareness ACK（幂等；只写 ack_* 三字段）。UI 语义红线：acked ≠
 * healthy —— 页面必须继续以 alarm.active 与 Runtime 真实状态展示。
 */
export function postAckAlarm(
  alarmId: string,
  note?: string,
  signal?: AbortSignal,
): Promise<ApiResult<AlarmItem>> {
  return toResult(sdkClient().ackAlarm(alarmId, note, signal));
}
