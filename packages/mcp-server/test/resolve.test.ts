/** Unit tests for config resolution precedence (token, allowlist, URL). */

import assert from 'node:assert/strict';
import test from 'node:test';
import { resolveConfig } from '../src/config/resolve.ts';
import { ConfigError } from '../src/config/errors.ts';

const BASE_ENV: Record<string, string | undefined> = {
  AGENT_WECHAT_CONFIG: '/nonexistent/agent-wechat/client.toml',
  AGENT_WECHAT_URL: 'http://127.0.0.1:6174',
};

test('--token-file wins over AGENT_WECHAT_TOKEN', async () => {
  const config = await resolveConfig({
    argv: ['--token-file', '/tmp/cli-token'],
    env: { ...BASE_ENV, AGENT_WECHAT_TOKEN: 'env-token-should-lose' },
    readFile: async (path) => {
      assert.equal(path, '/tmp/cli-token');
      return 'cli-file-token\n';
    },
  });
  assert.equal(config.token, 'cli-file-token');
});

test('AGENT_WECHAT_TOKEN wins over AGENT_WECHAT_TOKEN_FILE', async () => {
  const config = await resolveConfig({
    argv: [],
    env: {
      ...BASE_ENV,
      AGENT_WECHAT_TOKEN: 'direct-env-token',
      AGENT_WECHAT_TOKEN_FILE: '/tmp/env-token-file',
    },
    readFile: async () => {
      throw new Error('token file must not be read when AGENT_WECHAT_TOKEN is set');
    },
  });
  assert.equal(config.token, 'direct-env-token');
});

test('AGENT_WECHAT_TOKEN_FILE is used when no CLI file or direct token', async () => {
  const config = await resolveConfig({
    argv: [],
    env: { ...BASE_ENV, AGENT_WECHAT_TOKEN_FILE: '/tmp/only-file' },
    readFile: async (path) => {
      assert.equal(path, '/tmp/only-file');
      return 'file-token';
    },
  });
  assert.equal(config.token, 'file-token');
});

test('missing token fails closed', async () => {
  await assert.rejects(
    () => resolveConfig({ argv: [], env: { ...BASE_ENV }, readFile: async () => '' }),
    (error: unknown) => {
      assert.ok(error instanceof ConfigError);
      assert.equal(error.field, 'token');
      return true;
    },
  );
});
