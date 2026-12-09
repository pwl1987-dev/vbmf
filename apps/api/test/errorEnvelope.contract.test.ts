/**
 * ErrorEnvelope 契约回归（2026-12-10 复核）。
 *
 * 背景：command 面的 409（幂等冲突 / agent conflict）与 503（dispatch 依赖失败）
 * 曾返回缺 `request_id` 的手写错误体。SDK/Web 的 isErrorEnvelope 要求
 * code/message/request_id/retryable 四字段，缺一即把响应误分类为
 * INTERNAL_ERROR（丢 RESOURCE_CONFLICT / DEPENDENCY_UNAVAILABLE / retryable 语义）。
 *
 * 本测试直接锁死不变量：错误出口必须是契约 envelope，且未知 agent 裁决必须
 * 抛可识别错误（否则 claim 永久 pending，直到租约回收）。
 */
import test from "node:test";
import assert from "node:assert/strict";
import {
  mapVerdict,
  timeoutResponse,
  UnrecognizedVerdictError,
} from "../src/command/verdictMapper.ts";
import { conflictEnvelope } from "../src/command/commandService.ts";

function assertErrorEnvelope(body: unknown, code: string, retryable: boolean): void {
  assert.ok(typeof body === "object" && body !== null, "body must be an object");
  const env = body as { error?: Record<string, unknown> };
  assert.ok(typeof env.error === "object" && env.error !== null, "body.error must be an object");
  assert.equal(env.error.code, code);
  assert.equal(env.error.retryable, retryable);
  assert.equal(typeof env.error.message, "string");
  assert.equal(typeof env.error.request_id, "string");
  assert.ok((env.error.request_id as string).length > 0, "request_id must be non-empty");
}

test("timeoutResponse（503 依赖失败）是含 request_id 的契约 ErrorEnvelope", () => {
  const tr = timeoutResponse();
  assert.equal(tr.responseStatus, 503);
  assert.equal(tr.state, "timeout");
  assertErrorEnvelope(tr.body, "DEPENDENCY_UNAVAILABLE", true);
});

test("conflictEnvelope（409 幂等冲突）是含 request_id 的契约 ErrorEnvelope", () => {
  assertErrorEnvelope(conflictEnvelope, "RESOURCE_CONFLICT", false);
});

test("未知 agent 裁决抛 UnrecognizedVerdictError（可落 failed 终态，不永久 pending）", () => {
  assert.throws(
    () => mapVerdict({ command_id: "c", kind: "start_session", status: { status: "wat" } }),
    UnrecognizedVerdictError,
  );
});
