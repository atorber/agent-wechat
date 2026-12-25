/** `wechat_push` — one-way notifications via the daemon send API, optionally restricted by an allowlist. */

import type { DaemonClient, SendIntent } from "../daemon/client.ts";
import { lookupSend, runSendFlow, type SendFlowResult } from "../delivery.ts";
import type { McpToolResult } from "./status.ts";

export interface PushToolDeps {
  readonly client: DaemonClient;
  /** Account used for pushes; push is disabled without one. */
  readonly account: string | undefined;
  readonly allows: readonly string[];
  readonly readbackTimeoutMs: number;
}

export const pushToolDefinition = {
  name: "wechat_push",
  description:
    "Send a one-way notification to a WeChat target through the agent-wechat daemon, " +
    'or look up the outcome of a previous send. Actions: "send" (target + text required; ' +
    'idempotent, at-most-once), "status" (look up one send by key or id), ' +
    '"list" (show the push configuration). When the server allowlist (--allow / ' +
    "AGENT_WECHAT_MCP_ALLOW) is configured, only listed targets may receive sends; " +
    "without an allowlist any target is allowed.",
  inputSchema: {
    type: "object" as const,
    properties: {
      action: {
        type: "string" as const,
        enum: ["send", "status", "list"],
        description:
          "send = deliver text to a target (restricted to the allowlist when one is configured); status = look up one send; list = show push configuration.",
      },
      target: { type: "string" as const, description: "Chat id to push to (e.g. a wxid or @chatroom id). Required for action=send." },
      text: { type: "string" as const, description: "Message text (non-empty, <= 65536 UTF-8 bytes). Required for action=send." },
      key: {
        type: "string" as const,
        description: "Idempotency key of a previous send (action=status), or a custom key for action=send (default: generated mcp:<uuid>).",
      },
      id: { type: "string" as const, description: "Send id to look up (action=status, alternative to key)." },
    },
    required: ["action"],
    additionalProperties: false as const,
  },
};

interface PushArgs {
  action?: unknown;
  target?: unknown;
  text?: unknown;
  key?: unknown;
  id?: unknown;
}

function asString(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

export async function runPushTool(deps: PushToolDeps, args: PushArgs): Promise<McpToolResult> {
  const action = args.action;
  if (action !== "send" && action !== "status" && action !== "list") {
    return pushError("invalid_arguments", 'action must be one of "send", "status", "list"');
  }
  if (action === "list") {
    return jsonResult({
      action: "list",
      account: deps.account ?? null,
      allows: deps.allows,
      restricted: deps.allows.length > 0,
      readbackTimeoutMs: deps.readbackTimeoutMs,
    });
  }
  if (deps.account === undefined) {
    return pushError("no_account", "push requires a configured account: set --account or AGENT_WECHAT_ACCOUNT");
  }

  if (action === "status") {
    const key = asString(args.key);
    const id = asString(args.id);
    const intent = await lookupSend(deps.client, deps.account, { key, id });
    return jsonResult({ action: "status", ...describeIntent(intent) });
  }

  // action === 'send'
  const target = asString(args.target);
  const text = asString(args.text);
  if (target === undefined) return pushError("invalid_arguments", "target is required for action=send");
  if (text === undefined) return pushError("invalid_arguments", "text is required for action=send");
  const key = asString(args.key);
  const result: SendFlowResult = await runSendFlow(
    { client: deps.client, account: deps.account, allows: deps.allows, readbackTimeoutMs: deps.readbackTimeoutMs },
    { target, text, key },
  );
  return jsonResult({ action: "send", target, ...result });
}

function describeIntent(intent: SendIntent): Record<string, unknown> {
  return {
    key: null, // the by-key lookup response does not echo the key
    sendId: intent.id,
    state: intent.state,
    serverId: intent.serverId,
    errorCode: intent.errorCode,
    destination: intent.destination,
    createdAt: intent.createdAt,
  };
}

function jsonResult(value: Record<string, unknown>): McpToolResult {
  return { content: [{ type: "text", text: JSON.stringify(value, null, 2) }] };
}

function pushError(code: string, message: string): McpToolResult {
  return {
    content: [{ type: "text", text: JSON.stringify({ error: { code, message } }, null, 2) }],
    isError: true,
  };
}
