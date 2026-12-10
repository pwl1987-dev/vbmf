/**
 * W1 audit: verifyApiKey itself reads the api_keys table. A DB outage/pool
 * timeout must surface as AuthBackendUnavailableError (503 retryable), not a
 * generic 500. Invalid keys keep their 401 semantics.
 */
import test from "node:test";
import assert from "node:assert/strict";
import {
  AuthBackendUnavailableError,
  BetterAuthAuthenticator,
} from "../src/security/auth.ts";

test("verifyApiKey DB throw -> AuthBackendUnavailableError (503 dependency)", async () => {
  const auth = {
    api: {
      verifyApiKey: async () => {
        throw new Error("connect ECONNREFUSED / pool timeout");
      },
    },
  };
  const authenticator = new BetterAuthAuthenticator(auth as never, {} as never);
  await assert.rejects(
    () => authenticator.verifyApiKey("vbmf_test_key"),
    (err: unknown) => err instanceof AuthBackendUnavailableError,
  );
});

test("invalid API key still returns ok:false (not a dependency failure)", async () => {
  const auth = {
    api: {
      verifyApiKey: async () => ({
        valid: false,
        key: null,
        error: { code: "INVALID_API_KEY" },
      }),
    },
  };
  const authenticator = new BetterAuthAuthenticator(auth as never, {} as never);
  const result = await authenticator.verifyApiKey("vbmf_bad_key");
  assert.equal(result.ok, false);
});
