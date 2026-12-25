/** In-memory daemon implementing the openapi subset the MCP server touches. */

import { createServer, type Server as HttpServer, type IncomingMessage, type ServerResponse } from 'node:http';

export interface FakeDaemonOptions {
  readonly token: string;
}

export interface FakeDaemon {
  readonly url: string;
  readonly requests: { method: string; url: string | undefined; auth: string | null }[];
  /** Sends created via POST /sends, keyed by idempotency key. */
  readonly sendsByKey: Map<string, SendRecord>;
  readonly sendsById: Map<string, SendRecord>;
  close(): Promise<void>;
}

export interface SendRecord {
  id: string;
  accountId: string;
  destination: string;
  text: string;
  state: string;
  serverId: string | null;
  errorCode: string | null;
  createdAt: string;
}

const STATUS = {
  dataDir: '/tmp/fake-agent-wechat',
  ownershipGeneration: 'gen-1',
  pid: 4242,
  serverId: 'fake-server',
  state: 'serving',
  version: { apiVersion: 1, backend: 'fake', capabilities: {} },
};

export async function startFakeDaemon(options: FakeDaemonOptions): Promise<FakeDaemon> {
  const requests: FakeDaemon['requests'] = [];
  const sendsByKey = new Map<string, SendRecord>();
  const sendsById = new Map<string, SendRecord>();
  let sendCounter = 0;
  const server: HttpServer = createServer((request: IncomingMessage, response: ServerResponse) => {
    requests.push({
      method: request.method ?? '',
      url: request.url,
      auth: request.headers.authorization ?? null,
    });
    const deny = (): void => {
      response.writeHead(401, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ error: { code: 'unauthorized' } }));
    };
    const json = (status: number, body: unknown): void => {
      response.writeHead(status, { 'content-type': 'application/json' });
      response.end(JSON.stringify(body));
    };
    const notFound = (): void => json(404, { error: { code: 'not_found' } });
    if (request.headers.authorization !== `Bearer ${options.token}`) return deny();
    if (request.url === '/health') return json(200, {});
    if (request.url === '/v1/status') return json(200, STATUS);
    if (request.url === '/v1/accounts') {
      return json(200, { items: [{ id: 'main', alias: 'Main', connected: true }] });
    }
    const sendMatch = /^\/v1\/accounts\/([^/]+)\/sends(?:\/by-idempotency-key|\/([^/]+))?$/.exec(request.url ?? '');
    if (request.method === 'POST' && sendMatch !== null && sendMatch[2] === undefined) {
      let body = '';
      request.on('data', (chunk: Buffer) => {
        body += chunk.toString();
      });
      request.on('end', () => {
        const key = request.headers['idempotency-key'];
        if (typeof key !== 'string' || key.length === 0 || key.length > 200) {
          return json(400, { error: { code: 'invalid_idempotency_key' } });
        }
        let parsed: { threadId?: unknown; text?: unknown };
        try {
          parsed = JSON.parse(body) as { threadId?: unknown; text?: unknown };
        } catch {
          return json(400, { error: { code: 'invalid_body' } });
        }
        if (typeof parsed.threadId !== 'string' || typeof parsed.text !== 'string') {
          return json(400, { error: { code: 'invalid_body' } });
        }
        sendCounter += 1;
        const record: SendRecord = {
          id: `send-${sendCounter}`,
          accountId: decodeURIComponent(sendMatch[1] ?? ''),
          destination: parsed.threadId,
          text: parsed.text,
          state: 'queued',
          serverId: null,
          errorCode: null,
          createdAt: new Date().toISOString(),
        };
        sendsByKey.set(key, record);
        sendsById.set(record.id, record);
        json(202, intentOf(record));
      });
      return;
    }
    if (request.method === 'GET' && sendMatch !== null) {
      const byKey = request.url?.includes('/by-idempotency-key') ?? false;
      const record = byKey
        ? sendsByKey.get(new URL(request.url ?? 'http://x', 'http://x').searchParams.get('key') ?? '')
        : sendsById.get(decodeURIComponent(sendMatch[2] ?? ''));
      if (record === undefined) return notFound();
      // Simulate async WeChat acceptance: the first readback after the POST
      // flips queued → accepted with a serverId.
      if (record.state === 'queued') {
        record.state = 'accepted';
        record.serverId = `wx-${record.id}`;
      }
      return json(200, intentOf(record));
    }
    notFound();
  });
  await new Promise<void>((resolve) => {
    server.listen(0, '127.0.0.1', resolve);
  });
  const address = server.address();
  if (address === null || typeof address === 'string') throw new Error('fake daemon failed to bind');
  return {
    url: `http://127.0.0.1:${address.port}`,
    requests,
    sendsByKey,
    sendsById,
    close: () =>
      new Promise<void>((resolve, reject) => {
        server.close((error) => (error === undefined ? resolve() : reject(error)));
      }),
  };
}

/** Shape of the daemon's SendIntent response (subset used by the tools). */
function intentOf(record: SendRecord): {
  id: string;
  accountId: string;
  destination: string;
  state: string;
  serverId: string | null;
  errorCode: string | null;
  createdAt: string;
} {
  return {
    id: record.id,
    accountId: record.accountId,
    destination: record.destination,
    state: record.state,
    serverId: record.serverId,
    errorCode: record.errorCode,
    createdAt: record.createdAt,
  };
}
