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

async function spawnServer(daemonUrl: string, token: string): Promise<ChildHandle> {
  const child = spawn(process.execPath, ['--experimental-strip-types', CLI_PATH], {
    env: {
      ...process.env,
      // Pin the config away from the developer's real client.toml.
      AGENT_WECHAT_CONFIG: '/nonexistent/agent-wechat/client.toml',
      AGENT_WECHAT_URL: daemonUrl,
      AGENT_WECHAT_TOKEN: token,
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
    assert.deepEqual(tools.map((tool) => tool.name), ['wechat_status']);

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
