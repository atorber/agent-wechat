/**
 * Minimal HTTP client for the agent-wechat daemon API v1. Written against the
 * public contract (`interfaces/http/openapi.json`); `test/contract.test.ts`
 * verifies every route below still exists there. Deliberately dependency-free
 * so this package stays decoupled from the rest of the monorepo.
 */

import { DaemonError } from './errors.ts';

export interface DaemonRoute {
  readonly method: 'GET' | 'POST';
  /** Path template exactly as it appears in openapi.json. */
  readonly path: string;
}

/** Every route this client uses; the contract test pins the whole table. */
export const DAEMON_ROUTES: readonly DaemonRoute[] = [
  { method: 'GET', path: '/v1/status' },
  { method: 'GET', path: '/v1/accounts' },
  { method: 'POST', path: '/v1/accounts/{a}/sends' }, // M2 (wechat_push)
  { method: 'GET', path: '/v1/accounts/{a}/sends/by-idempotency-key' }, // M2
  { method: 'GET', path: '/v1/accounts/{a}/sends/{id}' }, // M2
];

export interface DaemonClientOptions {
  /** Validated origin (see config/resolve.ts). */
  readonly url: string;
  readonly token: string;
  readonly fetchImpl?: typeof fetch | undefined;
  readonly timeoutMs?: number | undefined;
}

export interface RequestOptions {
  readonly body?: unknown;
  readonly idempotencyKey?: string | undefined;
  readonly signal?: AbortSignal | undefined;
}

const DEFAULT_TIMEOUT_MS = 30_000;

/** Mirror of the daemon's NativeSendIntent (packages/shared native.generated.ts). */
export interface SendIntent {
  readonly id: string;
  readonly accountId: string;
  readonly destination: string;
  /** queued | submitting | accepted | failed | needs_review | cancelled */
  readonly state: string;
  readonly clientId: string | null;
  readonly serverId: string | null;
  readonly errorCode: string | null;
  readonly localMessageId?: string | undefined;
  readonly createdAt: string;
}

export class DaemonClient {
  readonly #origin: string;
  readonly #token: string;
  readonly #fetchImpl: typeof fetch;
  readonly #timeoutMs: number;

  constructor(options: DaemonClientOptions) {
    this.#origin = options.url;
    this.#token = options.token;
    this.#fetchImpl = options.fetchImpl ?? globalThis.fetch;
    this.#timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  }

  async status(): Promise<unknown> {
    return this.#request('GET', '/v1/status');
  }

  async accounts(): Promise<{ items: unknown[] }> {
    const payload = await this.#request('GET', '/v1/accounts');
    if (
      payload === null ||
      typeof payload !== 'object' ||
      !Array.isArray((payload as { items?: unknown }).items)
    ) {
      throw new DaemonError('unexpected_response', 'GET /v1/accounts returned no items array');
    }
    return payload as { items: unknown[] };
  }

  /** POST /v1/accounts/{a}/sends — plain text send under an idempotency key. */
  async sendText(account: string, threadId: string, text: string, idempotencyKey: string): Promise<SendIntent> {
    return this.#request('POST', `/v1/accounts/${encodeURIComponent(account)}/sends`, {
      body: { threadId, text },
      idempotencyKey,
    }) as Promise<SendIntent>;
  }

  /** GET /v1/accounts/{a}/sends/by-idempotency-key?key=… */
  async sendByKey(account: string, key: string): Promise<SendIntent> {
    return this.#request(
      'GET',
      `/v1/accounts/${encodeURIComponent(account)}/sends/by-idempotency-key?key=${encodeURIComponent(key)}`,
    ) as Promise<SendIntent>;
  }

  /** GET /v1/accounts/{a}/sends/{id} */
  async sendById(account: string, id: string): Promise<SendIntent> {
    return this.#request(
      'GET',
      `/v1/accounts/${encodeURIComponent(account)}/sends/${encodeURIComponent(id)}`,
    ) as Promise<SendIntent>;
  }

  async #request(
    method: 'GET' | 'POST',
    path: string,
    options: RequestOptions = {},
  ): Promise<unknown> {
    const headers = new Headers({ accept: 'application/json' });
    headers.set('authorization', `Bearer ${this.#token}`);
    let body: string | undefined;
    if (options.body !== undefined) {
      headers.set('content-type', 'application/json');
      body = JSON.stringify(options.body);
    }
    if (options.idempotencyKey !== undefined) {
      headers.set('idempotency-key', options.idempotencyKey);
    }
    const signal = options.signal ?? AbortSignal.timeout(this.#timeoutMs);
    const init: RequestInit = { method, headers, redirect: 'error', signal };
    if (body !== undefined) init.body = body;
    let response: Response;
    try {
      // redirect:'error' mirrors the wx client: tokens must never follow a redirect.
      response = await this.#fetchImpl(`${this.#origin}${path}`, init);
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      throw new DaemonError('daemon_unreachable', `daemon at ${this.#origin} is unreachable: ${reason}`);
    }
    if (!response.ok) throw await this.#failure(response);
    const payload: unknown = await response.json().catch(() => undefined);
    if (payload === undefined) {
      throw new DaemonError('unexpected_response', `${method} ${path} returned a non-JSON body`, response.status);
    }
    return payload;
  }

  async #failure(response: Response): Promise<DaemonError> {
    const payload: unknown = await response.json().catch(() => undefined);
    const apiCode =
      payload !== null && typeof payload === 'object'
        ? (payload as { error?: { code?: unknown } }).error?.code
        : undefined;
    const apiCodeText = typeof apiCode === 'string' ? apiCode : 'unknown';
    if (response.status === 401) {
      return new DaemonError('unauthorized', `daemon rejected the token (401, ${apiCodeText})`, 401);
    }
    if (response.status === 403) {
      return new DaemonError('forbidden', `token lacks the required scope (403, ${apiCodeText})`, 403);
    }
    return new DaemonError('api_error', `daemon request failed: ${response.status} ${apiCodeText}`, response.status);
  }
}
