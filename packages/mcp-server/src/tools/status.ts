/** `wechat_status` — read-only daemon status + account list. Never returns the token. */

import type { DaemonClient } from '../daemon/client.ts';

export interface StatusToolDeps {
  readonly client: DaemonClient;
  readonly account: string | undefined;
}

export interface McpToolResult {
  readonly content: readonly { readonly type: 'text'; readonly text: string }[];
  readonly isError?: true;
}

export interface StatusToolDefinition {
  readonly name: 'wechat_status';
  readonly description: string;
  readonly inputSchema: {
    readonly type: 'object';
    readonly properties: Record<string, never>;
    readonly additionalProperties: false;
  };
  readonly annotations: { readonly readOnlyHint: true };
}

export const statusToolDefinition: StatusToolDefinition = {
  name: 'wechat_status',
  description:
    'Show the agent-wechat daemon connection status and the available WeChat accounts. '
    + 'Read-only; the API token is never included.',
  inputSchema: {
    type: 'object' as const,
    properties: {},
    additionalProperties: false,
  },
  annotations: { readOnlyHint: true },
};

export async function runStatusTool(deps: StatusToolDeps): Promise<McpToolResult> {
  const [status, accounts] = await Promise.all([deps.client.status(), deps.client.accounts()]);
  const value = {
    status,
    accounts: accounts.items,
    selectedAccount: deps.account ?? null,
  };
  return { content: [{ type: 'text', text: JSON.stringify(value, null, 2) }] };
}
