/**
 * `wechat_push` delivery flow: allowlist enforcement, idempotency-key
 * handling and the at-most-once readback loop. The daemon accepts sends
 * asynchronously (the POST returns an intent whose `serverId` stays null
 * until WeChat acknowledges), so after POSTing we poll by key until a
 * terminal state or the readback budget expires. A send is NEVER retried
 * with a different key — an ambiguous failure is reported with its key so
 * the outcome can be looked up later via action `status`.
 */

import { randomUUID } from 'node:crypto';
import type { DaemonClient, SendIntent } from './daemon/client.ts';
import { DaemonError } from './daemon/errors.ts';

/** States after which the outcome is final (or explicitly manual). */
const TERMINAL_STATES: ReadonlySet<string> = new Set([
  'accepted',
  'failed',
  'needs_review',
  'cancelled',
]);

export function isTerminalState(state: string): boolean {
  return TERMINAL_STATES.has(state);
}

export class PushKeyError extends Error {
  readonly code: 'invalid_key' | 'invalid_target' | 'invalid_text';

  constructor(code: 'invalid_key' | 'invalid_target' | 'invalid_text', message: string) {
    super(message);
    this.name = 'PushKeyError';
    this.code = code;
  }
}

/**
 * Daemon idempotency keys: 1–200 chars, no control characters (mirrors the
 * shared client's `key.length > 200` / `\r\n` checks, tightened to all
 * controls so a hostile key cannot smuggle header breaks).
 */
export function validatePushKey(key: string): string {
  if (key.length === 0 || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) {
    throw new PushKeyError('invalid_key', `idempotency key must be 1-200 characters without control characters, got ${key.length} chars`);
  }
  return key;
}

export function generatePushKey(): string {
  return `mcp:${randomUUID()}`;
}

/** Text rules mirrored from the shared client: non-empty, no NUL, <= 65536 UTF-8 bytes. */
export function validatePushText(text: string): string {
  if (text.length === 0 || text.includes('\0')) {
    throw new PushKeyError('invalid_text', 'text must be a non-empty string without NUL characters');
  }
  if (new TextEncoder().encode(text).length > 65_536) {
    throw new PushKeyError('invalid_text', 'text exceeds 65536 UTF-8 bytes');
  }
  return text;
}

export function validatePushTarget(target: string): string {
  if (target.length === 0 || /[\u0000-\u001f\u007f]/.test(target) || target.length > 256) {
    throw new PushKeyError('invalid_target', 'target must be a chat id (1-256 characters, no control characters)');
  }
  return target;
}

export interface SendFlowDeps {
  readonly client: DaemonClient;
  readonly account: string;
  readonly allows: readonly string[];
  readonly readbackTimeoutMs: number;
  /** Injectable for tests; defaults to 600 ms. */
  readonly pollIntervalMs?: number | undefined;
}

export interface SendFlowInput {
  readonly target: string;
  readonly text: string;
  readonly key: string | undefined;
}

export interface SendFlowResult {
  readonly key: string;
  readonly sendId: string | null;
  readonly state: string;
  readonly serverId: string | null;
  readonly errorCode: string | null;
  readonly pending: boolean;
  readonly note: string;
}

/** Throws PushKeyError when an allowlist is configured and the target is not on it. An empty allowlist means unrestricted. */
export function checkAllowlist(allows: readonly string[], target: string): void {
  if (allows.length === 0) return;
  if (!allows.includes(target)) {
    throw new PushKeyError(
      'invalid_target',
      `target is not on the push allowlist (allowed: ${allows.join(', ')})`,
    );
  }
}

const POLL_INTERVAL_MS_DEFAULT = 600;

export async function runSendFlow(deps: SendFlowDeps, input: SendFlowInput): Promise<SendFlowResult> {
  checkAllowlist(deps.allows, input.target);
  const target = validatePushTarget(input.target);
  const text = validatePushText(input.text);
  const key = input.key === undefined ? generatePushKey() : validatePushKey(input.key);

  // At-most-once: exactly one POST. If it throws after the request may have
  // reached the daemon, we do not retry — the key is always reported so the
  // send can be looked up with action `status` (never resend with a new key).
  let intent: SendIntent;
  try {
    intent = await deps.client.sendText(deps.account, target, text, key);
  } catch (error) {
    throw ambiguousSendError(key, error);
  }
  if (typeof intent?.id !== 'string' || intent.id.length === 0) {
    throw new DaemonError(
      'unexpected_response',
      `send POST did not return a send intent with an id; look up key ${key} with action status`,
    );
  }

  const deadline = Date.now() + deps.readbackTimeoutMs;
  const pollIntervalMs = deps.pollIntervalMs ?? POLL_INTERVAL_MS_DEFAULT;
  while (!isTerminalState(intent.state) && Date.now() < deadline) {
    await sleep(pollIntervalMs);
    try {
      intent = await deps.client.sendByKey(deps.account, key);
    } catch (error) {
      throw ambiguousSendError(key, error);
    }
  }

  const pending = !isTerminalState(intent.state);
  const note = pending
    ? `Send is still ${intent.state} after the readback window. Look it up later with action "status" and key ${key}. Do NOT resend with a new key.`
    : intent.state === 'accepted'
      ? `Delivered to WeChat (serverId ${intent.serverId ?? 'unknown'}).`
      : `Send ended in state ${intent.state}${intent.errorCode ? ` (${intent.errorCode})` : ''}.`;
  return {
    key,
    sendId: intent.id,
    state: intent.state,
    serverId: intent.serverId,
    errorCode: intent.errorCode,
    pending,
    note,
  };
}

/** Look up one send by idempotency key or send id (read-only). */
export async function lookupSend(
  client: DaemonClient,
  account: string,
  ref: { key?: string | undefined; id?: string | undefined },
): Promise<SendIntent> {
  if ((ref.key === undefined) === (ref.id === undefined)) {
    throw new PushKeyError('invalid_key', 'provide exactly one of key or id');
  }
  if (ref.key !== undefined) return client.sendByKey(account, validatePushKey(ref.key));
  return client.sendById(account, validatePushTarget(ref.id as string));
}

/** Preserve DaemonError code/status but always surface the key for later lookup. */
function ambiguousSendError(key: string, error: unknown): DaemonError {
  const detail = error instanceof Error ? error.message : String(error);
  const code = error instanceof DaemonError ? error.code : 'unexpected_response';
  const status = error instanceof DaemonError ? error.status : undefined;
  return new DaemonError(
    code,
    `send outcome uncertain; look up key ${key} with action status: ${detail}`,
    status,
  );
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}
