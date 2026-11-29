#!/usr/bin/env node
/**
 * agent-wechat-mcp entrypoint: parse flags, resolve configuration (fail
 * closed), then serve MCP over stdio until stdin closes.
 */

import { DaemonClient } from './daemon/client.ts';
import { resolveConfig, VERSION, HelpRequest } from './config/resolve.ts';
import { createLogger } from './log.ts';
import { runWechatMcpServer } from './server.ts';

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  try {
    const config = await resolveConfig({ argv, env: process.env });
    const log = createLogger({ secrets: [config.token] });
    const client = new DaemonClient({ url: config.url, token: config.token });
    log(
      'info',
      `serving stdio MCP v${VERSION} against ${config.url} `
        + `(account: ${config.account ?? 'any'}, push allowlist: ${config.allows.length > 0 ? config.allows.join(', ') : 'none — any target allowed'})`,
    );
    await runWechatMcpServer({
      version: VERSION,
      client,
      account: config.account,
      allows: config.allows,
      readbackTimeoutMs: config.readbackTimeoutMs,
      onExit: () => process.exit(0),
    });
  } catch (error) {
    if (error instanceof HelpRequest) {
      process.stdout.write(`${error.message}\n`);
      process.exit(0);
    }
    const message = error instanceof Error ? error.message : String(error);
    // Startup failures must stay off stdout (framing); stderr only.
    process.stderr.write(`[agent-wechat-mcp] startup failed: ${message}\n`);
    process.exit(2);
  }
}

await main();
