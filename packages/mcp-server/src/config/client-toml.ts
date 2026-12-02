/**
 * Read-only parser for the `wx` client config (`~/.config/agent-wechat/client.toml`).
 * The server never writes this file. Legacy single-endpoint layouts (top-level
 * url/tokenFile/defaultAccountId without a `[servers.*]` table) stay readable.
 */

import { parse as parseToml } from 'smol-toml';
import { ConfigError } from './errors.ts';

export interface ClientTomlServerEntry {
  readonly url?: string | undefined;
  readonly tokenFile?: string | undefined;
  readonly defaultAccountId?: string | undefined;
}

export interface ClientToml {
  readonly activeServer?: string | undefined;
  readonly servers?: Readonly<Record<string, ClientTomlServerEntry>> | undefined;
  /** Top-level fields from a legacy single-endpoint file. */
  readonly legacy?: ClientTomlServerEntry | undefined;
}

/** `$AGENT_WECHAT_CONFIG` > `$XDG_CONFIG_HOME/agent-wechat/client.toml` > `~/.config/…`. */
export function clientTomlPath(
  env: Readonly<Record<string, string | undefined>>,
  homedir: string,
): string {
  const explicit = env['AGENT_WECHAT_CONFIG'];
  if (typeof explicit === 'string' && explicit.trim().length > 0) {
    return explicit.trim();
  }
  const xdg = env['XDG_CONFIG_HOME'];
  const base =
    typeof xdg === 'string' && xdg.trim().length > 0 ? xdg.trim() : `${homedir}/.config`;
  return `${base}/agent-wechat/client.toml`;
}

export async function readClientToml(
  path: string,
  readFile: (path: string) => Promise<string>,
): Promise<ClientToml | undefined> {
  let text: string;
  try {
    text = await readFile(path);
  } catch {
    return undefined; // The file is optional; resolution falls through to env/defaults.
  }
  let doc: unknown;
  try {
    doc = parseToml(text);
  } catch (error) {
    throw new ConfigError(
      `cannot parse ${path}: ${error instanceof Error ? error.message : String(error)}`,
      'client.toml',
    );
  }
  if (doc === null || typeof doc !== 'object') return undefined;
  const record = doc as Record<string, unknown>;
  const servers: Record<string, ClientTomlServerEntry> = {};
  const rawServers = record['servers'];
  if (rawServers !== null && typeof rawServers === 'object') {
    for (const [name, value] of Object.entries(rawServers as Record<string, unknown>)) {
      if (value === null || typeof value !== 'object') continue;
      servers[name] = pickEntry(value as Record<string, unknown>);
    }
  }
  const legacy = pickEntry(record);
  const hasLegacy =
    legacy.url !== undefined ||
    legacy.tokenFile !== undefined ||
    legacy.defaultAccountId !== undefined;
  return {
    activeServer: str(record['activeServer']),
    servers: Object.keys(servers).length > 0 ? servers : undefined,
    legacy: hasLegacy ? legacy : undefined,
  };
}

function pickEntry(entry: Record<string, unknown>): ClientTomlServerEntry {
  return {
    url: str(entry['url']),
    tokenFile: str(entry['tokenFile']),
    defaultAccountId: str(entry['defaultAccountId']),
  };
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value.trim().length > 0 ? value.trim() : undefined;
}
