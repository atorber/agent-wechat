/**
 * MCP stdio server assembly. Host-agnostic: receives already-resolved deps,
 * registers tools, and reports daemon failures as isError tool results instead
 * of protocol errors so clients see the reason.
 */

import { Server } from '@modelcontextprotocol/sdk/server/index.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import {
  CallToolRequestSchema,
  ListToolsRequestSchema,
  type CallToolResult,
} from '@modelcontextprotocol/sdk/types.js';
import type { DaemonClient } from './daemon/client.ts';
import { DaemonError } from './daemon/errors.ts';
import { runStatusTool, statusToolDefinition, type McpToolResult } from './tools/status.ts';

export interface WechatMcpServerDeps {
  readonly version: string;
  readonly client: DaemonClient;
  readonly account: string | undefined;
  /** Called after the transport closes so the host can exit cleanly. */
  readonly onExit?: (() => void) | undefined;
}

interface ToolEntry {
  readonly name: string;
  readonly description: string;
  readonly inputSchema: {
    readonly type: 'object';
    readonly properties: Record<string, unknown>;
    readonly additionalProperties: false;
  };
  readonly annotations?: { readonly readOnlyHint?: boolean } | undefined;
  readonly run: (args: Record<string, unknown>) => Promise<McpToolResult>;
}

function errorResult(code: string, message: string): McpToolResult {
  return {
    content: [{ type: 'text', text: JSON.stringify({ error: { code, message } }, null, 2) }],
    isError: true,
  };
}

export async function runWechatMcpServer(deps: WechatMcpServerDeps): Promise<void> {
  const tools: readonly ToolEntry[] = [
    {
      ...statusToolDefinition,
      run: () => runStatusTool({ client: deps.client, account: deps.account }),
    },
  ];
  const server = new Server(
    { name: 'agent-wechat', version: deps.version },
    {
      instructions:
        'Tools in this server talk to the local agent-wechat daemon (HTTP API v1). '
        + 'wechat_status is read-only. One configured WeChat account set is shared by every client of the daemon.',
      capabilities: { tools: {} },
    },
  );
  server.setRequestHandler(ListToolsRequestSchema, async () => ({
    tools: tools.map(({ run: _run, ...definition }) => definition),
  }));
  server.setRequestHandler(CallToolRequestSchema, async (request): Promise<CallToolResult> => {
    const tool = tools.find((entry) => entry.name === request.params.name);
    if (tool === undefined) {
      return errorResult('unknown_tool', `unknown tool: ${request.params.name}`) as unknown as CallToolResult;
    }
    try {
      return (await tool.run(request.params.arguments ?? {})) as unknown as CallToolResult;
    } catch (error) {
      if (error instanceof DaemonError) {
        return errorResult(error.code, error.message) as unknown as CallToolResult;
      }
      return errorResult(
        'internal_error',
        error instanceof Error ? error.message : String(error),
      ) as unknown as CallToolResult;
    }
  });
  const transport = new StdioServerTransport();
  transport.onclose = () => {
    deps.onExit?.();
  };
  await server.connect(transport);
}
