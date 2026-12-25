/**
 * End-to-end over stdio: spawn the CLI against the fake daemon, speak MCP
 * (initialize → tools/list → tools/call), and assert stdout hygiene.
 */

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { startFakeDaemon, type FakeDaemon } from './fake-daemon.ts';

const CLI_PATH = fileURLToPath(new URL('../src/cli.ts', import.meta.url));
const TOKEN = 'e2e-fake-token-0123456789abcdef';

interface ChildHandle {
  readonly child: ReturnType<typeof spawn>;
  readonly stdoutLines: string[];
  stderrText(): string;
  request(message: Record<string, unknown>): Promise<Record<string, unknown>>;
  waitExited(): Promise<void>;
}

async function spawnServer(
  daemonUrl: string,
  token: string,
  options: { account?: string; allow?: string } = {},
): Promise<ChildHandle> {
  const child = spawn(process.execPath, ['--experimental-strip-types', CLI_PATH], {
    env: {
      ...process.env,
      // Pin the config away from the developer's real client.toml.
      AGENT_WECHAT_CONFIG: '/nonexistent/agent-wechat/client.toml',
      AGENT_WECHAT_URL: daemonUrl,
      AGENT_WECHAT_TOKEN: token,
      ...(options.account === undefined ? {} : { AGENT_WECHAT_ACCOUNT: options.account }),
      ...(options.allow === undefined ? {} : { AGENT_WECHAT_MCP_ALLOW: options.allow }),
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  if (!child.stdin || !child.stdout || !child.stderr) {
    throw new Error('spawned child is missing stdio pipes');
  }
  const stdin = child.stdin;
  const stdoutLines: string[] = [];
  let stderrText = '';
  const pending = new Map<number, { resolve: (value: Record<string, unknown>) => void; reject: (error: Error) => void }>();
  const stdoutReader = createInterface({ input: child.stdout });
  stdoutReader.on('line', (line) => {
    stdoutLines.push(line);
    if (line.trim().length === 0) return;
    let message: Record<string, unknown>;
    try {
      message = JSON.parse(line) as Record<string, unknown>;
    } catch {
      return;
    }
    const id = message['id'];
    if (typeof id === 'number' && pending.has(id)) {
      const entry = pending.get(id);
      pending.delete(id);
      entry?.resolve(message);
    }
  });
  child.stderr.on('data', (chunk: Buffer) => {
    stderrText += chunk.toString();
  });
  const exited = new Promise<void>((resolve) => {
    child.on('exit', () => resolve());
  });
  let nextId = 1;
  return {
    child,
    stdoutLines,
    stderrText: () => stderrText,
    request(message): Promise<Record<string, unknown>> {
      const id = nextId;
      nextId += 1;
      const withId = { ...message, jsonrpc: '2.0', id };
      return new Promise<Record<string, unknown>>((resolve, reject) => {
        pending.set(id, { resolve, reject });
        stdin.write(`${JSON.stringify(withId)}\n`);
        setTimeout(() => {
          if (pending.has(id)) {
            pending.delete(id);
            reject(new Error(`timeout waiting for response id ${id}`));
          }
        }, 10_000).unref();
      });
    },
    waitExited: () => exited,
  };
}

async function withDaemon(token: string, fn: (daemon: FakeDaemon) => Promise<void>): Promise<void> {
  const daemon = await startFakeDaemon({ token });
  try {
    await fn(daemon);
  } finally {
    await daemon.close();
  }
}

async function initialize(handle: ChildHandle): Promise<void> {
  await handle.request({
    method: 'initialize',
    params: {
      protocolVersion: '2025-06-18',
      capabilities: {},
      clientInfo: { name: 'e2e-test', version: '0.0.0' },
    },
  });
  handle.child.stdin?.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' })}\n`);
}

test('stdio e2e: initialize, list tools, call wechat_status', async (t) => {
  await withDaemon(TOKEN, async (daemon) => {
    const handle = await spawnServer(daemon.url, TOKEN);
    t.after(async () => {
      handle.child.kill('SIGTERM');
      await handle.waitExited();
    });

    await initialize(handle);

    const listed = await handle.request({ method: 'tools/list', params: {} });
    const tools = (listed['result'] as { tools: { name: string }[] } | undefined)?.tools;
    assert.ok(Array.isArray(tools), 'tools/list must return tools');
    assert.deepEqual(tools.map((tool) => tool.name), ['wechat_status', 'wechat_push']);

    const called = await handle.request({
      method: 'tools/call',
      params: { name: 'wechat_status', arguments: {} },
    });
    const result = called['result'] as
      | { isError?: boolean; content: { type: string; text: string }[] }
      | undefined;
    assert.ok(result !== undefined, 'tools/call must return a result');
    assert.notEqual(result.isError, true, `tools/call failed: ${JSON.stringify(result)}`);
    const payload = JSON.parse(result.content[0]?.text ?? '{}') as {
      status: { state: string };
      accounts: unknown[];
      selectedAccount: string | null;
    };
    assert.equal(payload.status.state, 'serving');
    assert.equal(payload.accounts.length, 1);
    assert.equal(payload.selectedAccount, null);

    // stdout hygiene: every frame must be JSON-RPC.
    for (const line of handle.stdoutLines) {
      if (line.trim().length === 0) continue;
      const parsed = JSON.parse(line) as { jsonrpc?: string };
      assert.equal(parsed.jsonrpc, '2.0');
    }
    // Token hygiene: stderr must not echo the token.
    assert.ok(!handle.stderrText().includes(TOKEN), 'stderr leaked the token');
  });
});

test('stdio e2e: bad token surfaces as an isError tool result', async (t) => {
  await withDaemon(TOKEN, async (daemon) => {
    const handle = await spawnServer(daemon.url, 'wrong-token-00000000');
    t.after(async () => {
      handle.child.kill('SIGTERM');
      await handle.waitExited();
    });
    await initialize(handle);
    const called = await handle.request({
      method: 'tools/call',
      params: { name: 'wechat_status', arguments: {} },
    });
    const result = called['result'] as { isError?: boolean; content: { text: string }[] } | undefined;
    assert.ok(result !== undefined);
    assert.equal(result.isError, true, 'bad token must produce an isError result');
    const body = JSON.parse(result.content[0]?.text ?? '{}') as { error?: { code?: string } };
    assert.equal(body.error?.code, 'unauthorized');
  });
});

interface ToolCallResult {
  isError?: boolean;
  content: { type: string; text: string }[];
}

async function callTool(handle: ChildHandle, name: string, args: Record<string, unknown>): Promise<ToolCallResult> {
  const called = await handle.request({
    method: 'tools/call',
    params: { name, arguments: args },
  });
  const result = called['result'] as ToolCallResult | undefined;
  assert.ok(result !== undefined, `tools/call ${name} must return a result`);
  return result;
}

function parsePayload(result: ToolCallResult): Record<string, unknown> {
  return JSON.parse(result.content[0]?.text ?? '{}') as Record<string, unknown>;
}

test('stdio e2e: wechat_push send → delivered, key lookup works, one POST only', async (t) => {
  await withDaemon(TOKEN, async (daemon) => {
    const handle = await spawnServer(daemon.url, TOKEN, {
      account: 'main',
      allow: 'wxid-friend-a,wxid-friend-b',
    });
    t.after(async () => {
      handle.child.kill('SIGTERM');
      await handle.waitExited();
    });
    await initialize(handle);

    const result = await callTool(handle, 'wechat_push', {
      action: 'send',
      target: 'wxid-friend-a',
      text: 'hello from mcp',
    });
    assert.notEqual(result.isError, true, `push send failed: ${JSON.stringify(result)}`);
    const payload = parsePayload(result);
    assert.equal(payload['action'], 'send');
    assert.equal(payload['state'], 'accepted');
    assert.equal(payload['pending'], false);
    assert.equal(payload['target'], 'wxid-friend-a');
    assert.ok(typeof payload['key'] === 'string' && payload['key'].startsWith('mcp:'), 'key must be generated as mcp:<uuid>');
    const key = payload['key'] as string;

    // Exactly one POST, carrying the Idempotency-Key.
    const posts = daemon.requests.filter((request) => request.method === 'POST');
    assert.equal(posts.length, 1, `expected exactly one POST, got ${posts.length}`);

    // The generated key is retrievable via action=status.
    const status = await callTool(handle, 'wechat_push', { action: 'status', key });
    assert.notEqual(status.isError, true, `push status failed: ${JSON.stringify(status)}`);
    const statusPayload = parsePayload(status);
    assert.equal(statusPayload['state'], 'accepted');
    assert.equal(statusPayload['sendId'], payload['sendId']);

    // stdout + token hygiene.
    for (const line of handle.stdoutLines) {
      if (line.trim().length === 0) continue;
      const parsed = JSON.parse(line) as { jsonrpc?: string };
      assert.equal(parsed.jsonrpc, '2.0');
    }
    assert.ok(!handle.stderrText().includes(TOKEN), 'stderr leaked the token');
  });
});

test('stdio e2e: wechat_push respects the allowlist', async (t) => {
  await withDaemon(TOKEN, async (daemon) => {
    const handle = await spawnServer(daemon.url, TOKEN, {
      account: 'main',
      allow: 'wxid-friend-a',
    });
    t.after(async () => {
      handle.child.kill('SIGTERM');
      await handle.waitExited();
    });
    await initialize(handle);

    const result = await callTool(handle, 'wechat_push', {
      action: 'send',
      target: 'wxid-not-allowed',
      text: 'should not go out',
    });
    assert.equal(result.isError, true, 'non-allowlisted target must fail');
    const payload = parsePayload(result);
    const error = payload['error'] as { code: string } | undefined;
    assert.equal(error?.code, 'invalid_target');
    assert.equal(daemon.requests.filter((request) => request.method === 'POST').length, 0, 'no POST may reach the daemon');
  });
});

test('stdio e2e: wechat_push without account and list action', async (t) => {
  await withDaemon(TOKEN, async (daemon) => {
    // No AGENT_WECHAT_ACCOUNT: push send must fail with no_account.
    const handle = await spawnServer(daemon.url, TOKEN, { allow: 'wxid-friend-a' });
    t.after(async () => {
      handle.child.kill('SIGTERM');
      await handle.waitExited();
    });
    await initialize(handle);

    const send = await callTool(handle, 'wechat_push', { action: 'send', target: 'wxid-friend-a', text: 'x' });
    assert.equal(send.isError, true, 'push without account must fail');
    const sendPayload = parsePayload(send);
    const sendError = sendPayload['error'] as { code: string } | undefined;
    assert.equal(sendError?.code, 'no_account');

    // list works regardless of account and reports push config.
    const list = await callTool(handle, 'wechat_push', { action: 'list' });
    assert.notEqual(list.isError, true, `push list failed: ${JSON.stringify(list)}`);
    const listPayload = parsePayload(list);
    assert.deepEqual(listPayload['allows'], ['wxid-friend-a']);
    assert.equal(listPayload['restricted'], true);
    assert.equal(listPayload['account'], null);
  });
});

test('stdio e2e: wechat_push without an allowlist delivers to any target', async (t) => {
  await withDaemon(TOKEN, async (daemon) => {
    const handle = await spawnServer(daemon.url, TOKEN, { account: 'main' });
    t.after(async () => {
      handle.child.kill('SIGTERM');
      await handle.waitExited();
    });
    await initialize(handle);

    const result = await callTool(handle, 'wechat_push', {
      action: 'send',
      target: 'wxid-anyone-at-all',
      text: 'no allowlist configured',
    });
    assert.notEqual(result.isError, true, `push send failed: ${JSON.stringify(result)}`);
    const payload = parsePayload(result);
    assert.equal(payload['state'], 'accepted');
    assert.equal(payload['target'], 'wxid-anyone-at-all');
    assert.equal(daemon.requests.filter((request) => request.method === 'POST').length, 1);

    // list reports the unrestricted configuration.
    const list = await callTool(handle, 'wechat_push', { action: 'list' });
    const listPayload = parsePayload(list);
    assert.deepEqual(listPayload['allows'], []);
    assert.equal(listPayload['restricted'], false);
  });
});
