/** Unit tests for the wechat_push delivery state machine (no stdio, no HTTP). */

import assert from 'node:assert/strict';
import test from 'node:test';
import {
  checkAllowlist,
  generatePushKey,
  isTerminalState,
  lookupSend,
  PushKeyError,
  runSendFlow,
  validatePushKey,
  validatePushTarget,
  validatePushText,
} from '../src/delivery.ts';
import { DaemonError } from '../src/daemon/errors.ts';
import type { DaemonClient, SendIntent } from '../src/daemon/client.ts';

function intent(overrides: Partial<SendIntent> = {}): SendIntent {
  return {
    id: 'send-1',
    accountId: 'main',
    destination: 'wxid-a',
    state: 'queued',
    clientId: null,
    serverId: null,
    errorCode: null,
    createdAt: '2026-11-29T08:00:00.000Z',
    ...overrides,
  };
}

/** Minimal DaemonClient stub: only the two members the send flow touches. */
function stubClient(overrides: {
  sendText?: (account: string, target: string, text: string, key: string) => Promise<SendIntent>;
  sendByKey?: (account: string, key: string) => Promise<SendIntent>;
}): DaemonClient {
  return {
    status: async () => {
      throw new Error('not used');
    },
    accounts: async () => {
      throw new Error('not used');
    },
    sendText: overrides.sendText ?? (async () => intent()),
    sendByKey: overrides.sendByKey ?? (async () => intent()),
    sendById: async () => intent(),
  } as unknown as DaemonClient;
}

const DEPS = {
  client: stubClient({}),
  account: 'main',
  allows: ['wxid-a'],
  readbackTimeoutMs: 50,
  pollIntervalMs: 5,
};

test('validators reject malformed input', () => {
  assert.throws(() => validatePushKey(''), PushKeyError);
  assert.throws(() => validatePushKey('k'.repeat(201)), PushKeyError);
  assert.throws(() => validatePushKey('bad\nkey'), PushKeyError);
  assert.throws(() => validatePushText(''), PushKeyError);
  assert.throws(() => validatePushText('nul\0byte'), PushKeyError);
  assert.throws(() => validatePushText('x'.repeat(65_537)), PushKeyError);
  assert.throws(() => validatePushTarget(''), PushKeyError);
  assert.throws(() => validatePushTarget('a\tb'), PushKeyError);
  assert.equal(validatePushKey('ok-key'), 'ok-key');
  assert.equal(validatePushText('你好'), '你好');
  assert.equal(validatePushTarget('wxid-a'), 'wxid-a');
});

test('allowlist is an exact match and blocks everything else', () => {
  checkAllowlist(['wxid-a', '@chatroom-b'], 'wxid-a');
  assert.throws(() => checkAllowlist(['wxid-a'], 'wxid-a '), PushKeyError);
});

test('an unset (empty) allowlist imposes no restriction', () => {
  checkAllowlist([], 'wxid-anyone');
});

test('generated keys look like mcp:<uuid> and are accepted by the validator', () => {
  const key = generatePushKey();
  assert.match(key, /^mcp:[0-9a-f-]{36}$/);
  assert.equal(validatePushKey(key), key);
});

test('runSendFlow polls until terminal and reports delivered', async () => {
  let keySeenInPost = '';
  let keySeenInLookup = '';
  const client = stubClient({
    sendText: async (_account, target, text, key) => {
      keySeenInPost = key;
      assert.equal(target, 'wxid-a');
      assert.equal(text, 'hello');
      return intent({ state: 'queued' });
    },
    sendByKey: async (_account, key) => {
      keySeenInLookup = key;
      return intent({ state: 'accepted', serverId: 'wx-9' });
    },
  });
  const result = await runSendFlow({ ...DEPS, client }, { target: 'wxid-a', text: 'hello', key: undefined });
  assert.equal(keySeenInPost, result.key, 'POST must carry the same key that is reported');
  assert.equal(keySeenInLookup, result.key, 'readback must use the same key');
  assert.equal(result.state, 'accepted');
  assert.equal(result.pending, false);
  assert.equal(result.serverId, 'wx-9');
  assert.match(result.note, /Delivered/);
});

test('runSendFlow reports pending (never resends) when the send does not settle', async () => {
  let postCount = 0;
  const client = stubClient({
    sendText: async () => {
      postCount += 1;
      return intent({ state: 'queued' });
    },
    sendByKey: async () => intent({ state: 'submitting' }),
  });
  const result = await runSendFlow({ ...DEPS, client, readbackTimeoutMs: 30 }, { target: 'wxid-a', text: 'hello', key: undefined });
  assert.equal(postCount, 1, 'exactly one POST — retries are forbidden');
  assert.equal(result.pending, true);
  assert.equal(isTerminalState(result.state), false);
  assert.match(result.note, /action "status"/);
  assert.match(result.note, new RegExp(result.key));
});

test('runSendFlow uses a caller-supplied key verbatim', async () => {
  let keySeenInPost = '';
  const client = stubClient({
    sendText: async (_account, _target, _text, key) => {
      keySeenInPost = key;
      return intent({ state: 'failed', errorCode: 'WeChatOffline' });
    },
  });
  const result = await runSendFlow({ ...DEPS, client }, { target: 'wxid-a', text: 'hello', key: 'caller-key-1' });
  assert.equal(keySeenInPost, 'caller-key-1');
  assert.equal(result.key, 'caller-key-1');
  assert.equal(result.state, 'failed');
  assert.equal(result.errorCode, 'WeChatOffline');
  assert.equal(result.pending, false);
});

test('runSendFlow rejects non-allowlisted targets before any HTTP call', async () => {
  let called = false;
  const client = stubClient({
    sendText: async () => {
      called = true;
      return intent();
    },
  });
  await assert.rejects(
    () => runSendFlow({ ...DEPS, client }, { target: 'wxid-evil', text: 'x', key: undefined }),
    /allowlist/,
  );
  assert.equal(called, false, 'no HTTP call may happen for a blocked target');
});

test('runSendFlow with no allowlist delivers to any target', async () => {
  let postedTarget = '';
  const client = stubClient({
    sendText: async (_account, target) => {
      postedTarget = target;
      return intent({ state: 'accepted', serverId: 'wx-1' });
    },
  });
  const result = await runSendFlow(
    { ...DEPS, client, allows: [] },
    { target: 'wxid-anyone', text: 'hi', key: undefined },
  );
  assert.equal(postedTarget, 'wxid-anyone');
  assert.equal(result.state, 'accepted');
  assert.equal(result.pending, false);
});

test('lookupSend requires exactly one reference', async () => {
  await assert.rejects(() => lookupSend(stubClient({}), 'main', {}), /exactly one/);
  await assert.rejects(() => lookupSend(stubClient({}), 'main', { key: 'k', id: 'i' }), /exactly one/);
});

test('runSendFlow reports the key when the POST fails ambiguously', async () => {
  const client = stubClient({
    sendText: async () => {
      throw new DaemonError('daemon_unreachable', 'connection reset');
    },
  });
  await assert.rejects(
    () => runSendFlow({ ...DEPS, client }, { target: 'wxid-a', text: 'hello', key: 'caller-key-ambig' }),
    (error: unknown) => {
      assert.ok(error instanceof DaemonError);
      assert.equal(error.code, 'daemon_unreachable');
      assert.match(error.message, /caller-key-ambig/);
      assert.match(error.message, /action status/);
      return true;
    },
  );
});

test('runSendFlow reports the key when readback polling fails', async () => {
  const client = stubClient({
    sendText: async () => intent({ state: 'queued' }),
    sendByKey: async () => {
      throw new DaemonError('daemon_unreachable', 'poll timeout');
    },
  });
  await assert.rejects(
    () => runSendFlow({ ...DEPS, client }, { target: 'wxid-a', text: 'hello', key: 'poll-key-1' }),
    (error: unknown) => {
      assert.ok(error instanceof DaemonError);
      assert.equal(error.code, 'daemon_unreachable');
      assert.match(error.message, /poll-key-1/);
      assert.match(error.message, /action status/);
      return true;
    },
  );
});
