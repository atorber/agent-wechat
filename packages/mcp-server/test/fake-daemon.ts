/** In-memory daemon implementing the openapi subset the MCP server touches. */

import { createServer, type Server as HttpServer, type IncomingMessage, type ServerResponse } from 'node:http';

export interface FakeDaemonOptions {
  readonly token: string;
}

export interface FakeDaemon {
  readonly url: string;
  readonly requests: { method: string; url: string | undefined; auth: string | null }[];
  close(): Promise<void>;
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
    if (request.headers.authorization !== `Bearer ${options.token}`) return deny();
    if (request.url === '/health') {
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end('{}');
      return;
    }
    if (request.url === '/v1/status') {
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify(STATUS));
      return;
    }
    if (request.url === '/v1/accounts') {
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ items: [{ id: 'main', alias: 'Main', connected: true }] }));
      return;
    }
    response.writeHead(404, { 'content-type': 'application/json' });
    response.end(JSON.stringify({ error: { code: 'not_found' } }));
  });
  await new Promise<void>((resolve) => {
    server.listen(0, '127.0.0.1', resolve);
  });
  const address = server.address();
  if (address === null || typeof address === 'string') throw new Error('fake daemon failed to bind');
  return {
    url: `http://127.0.0.1:${address.port}`,
    requests,
    close: () =>
      new Promise<void>((resolve, reject) => {
        server.close((error) => (error === undefined ? resolve() : reject(error)));
      }),
  };
}
