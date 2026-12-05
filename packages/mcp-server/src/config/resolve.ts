/**
 * Configuration resolution: command line > `AGENT_WECHAT_*` environment >
 * `client.toml` (the `wx` CLI conventions). Fails closed: no URL/token means
 * no startup. Plain HTTP is restricted to loopback hosts; HTTPS is allowed so
 * an authenticated tunnel works. Tokens never end up in URLs, error messages
 * or logs.
 */

import { readFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { ConfigError } from './errors.ts';
import { clientTomlPath, readClientToml, type ClientToml, type ClientTomlServerEntry } from './client-toml.ts';

export const DEFAULT_DAEMON_URL = 'http://127.0.0.1:6174';
export const DEFAULT_READBACK_TIMEOUT_MS = 20_000;
export const MAX_READBACK_TIMEOUT_MS = 120_000;

export interface ResolvedConfig {
  /** Validated daemon base URL (origin only; no path, no credentials). */
  readonly url: string;
  /** Bearer token for the daemon API. */
  readonly token: string;
  /** Selected account, when known; `undefined` lets tools list everything. */
  readonly account: string | undefined;
  /** Push allowlist (exact target ids). Empty = unrestricted (any target). */
  readonly allows: readonly string[];
  /** Send readback budget (M2). */
  readonly readbackTimeoutMs: number;
}

export interface ResolveOptions {
  readonly argv: readonly string[];
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly homedir?: string | undefined;
  readonly readFile?: ((path: string) => Promise<string>) | undefined;
}

interface ParsedArgs {
  help: boolean;
  version: boolean;
  url?: string | undefined;
  server?: string | undefined;
  tokenFile?: string | undefined;
  account?: string | undefined;
  allows: string[];
  readbackTimeoutMs?: number | undefined;
}

const USAGE = `agent-wechat-mcp — MCP stdio server for the agent-wechat daemon

Usage: agent-wechat-mcp [options]

Options:
  --url <url>              Daemon base URL (default ${DEFAULT_DAEMON_URL}; HTTP loopback only)
  --server <name>          Select a server entry from client.toml by name
  --token-file <path>      File with the daemon API token
  --account <id>           Default WeChat account id
  --allow <id>             Push allowlist entry; repeatable; optional — unset means any target (used by wechat_push)
  --readback-timeout <ms>  Send readback budget in milliseconds (default ${DEFAULT_READBACK_TIMEOUT_MS})
  --help                   Show this help
  --version                Show the version

Environment: AGENT_WECHAT_URL, AGENT_WECHAT_SERVER, AGENT_WECHAT_TOKEN,
AGENT_WECHAT_TOKEN_FILE, AGENT_WECHAT_ACCOUNT, AGENT_WECHAT_CONFIG,
AGENT_WECHAT_MCP_ALLOW, AGENT_WECHAT_MCP_READBACK_TIMEOUT_MS.
Configuration file: \\$XDG_CONFIG_HOME/agent-wechat/client.toml`;

/** Non-error control-flow signal for `--help` / `--version` output. */
export class HelpRequest extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'HelpRequest';
  }
}

/** Kept in sync with package.json (isolation.test.ts asserts equality). */
export const VERSION = '0.1.0';

export async function resolveConfig(options: ResolveOptions): Promise<ResolvedConfig> {
  const args = parseArgs(options.argv);
  if (args.help) throw new HelpRequest(USAGE);
  if (args.version) throw new HelpRequest(`agent-wechat-mcp ${VERSION}`);
  const readFileImpl = options.readFile ?? (async (path: string) => readFile(path, 'utf8'));
  const home = options.homedir ?? homedir();
  const tomlPath = clientTomlPath(options.env, home);
  const toml = await readClientToml(tomlPath, readFileImpl);
  const entry = selectEntry(toml, args.server, options.env, tomlPath);

  const url = firstDefined(args.url, options.env['AGENT_WECHAT_URL'], entry?.url) ?? DEFAULT_DAEMON_URL;
  const token = await resolveToken(args.tokenFile, options.env, entry, readFileImpl);
  const account = firstDefined(args.account, options.env['AGENT_WECHAT_ACCOUNT'], entry?.defaultAccountId);
  const allows = collectAllows(args.allows, options.env['AGENT_WECHAT_MCP_ALLOW']);
  const readbackTimeoutMs = args.readbackTimeoutMs
    ?? readIntEnv(options.env['AGENT_WECHAT_MCP_READBACK_TIMEOUT_MS'], 'AGENT_WECHAT_MCP_READBACK_TIMEOUT_MS')
    ?? DEFAULT_READBACK_TIMEOUT_MS;

  return {
    url: validateUrl(url),
    token: validateToken(token),
    account,
    allows,
    readbackTimeoutMs: validateTimeout(readbackTimeoutMs),
  };
}

function parseArgs(argv: readonly string[]): ParsedArgs {
  const args: ParsedArgs = { help: false, version: false, allows: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    const value = (): string => {
      const next = argv[i + 1];
      if (next === undefined) throw new ConfigError(`missing value for ${flag}`);
      i += 1;
      return next;
    };
    switch (flag) {
      case '--help':
      case '-h':
        args.help = true;
        break;
      case '--version':
        args.version = true;
        break;
      case '--url':
        args.url = value();
        break;
      case '--server':
        args.server = value();
        break;
      case '--token-file':
        args.tokenFile = value();
        break;
      case '--account':
        args.account = value();
        break;
      case '--allow':
        args.allows.push(value());
        break;
      case '--readback-timeout': {
        const raw = value();
        const parsed = Number.parseInt(raw, 10);
        if (!Number.isInteger(parsed) || parsed <= 0 || `${parsed}` !== raw) {
          throw new ConfigError(
            `--readback-timeout must be a positive integer (milliseconds), got ${raw}`,
            'readbackTimeoutMs',
          );
        }
        args.readbackTimeoutMs = parsed;
        break;
      }
      default:
        throw new ConfigError(`unknown option ${flag}; see --help`);
    }
  }
  return args;
}

function selectEntry(
  toml: ClientToml | undefined,
  serverArg: string | undefined,
  env: Readonly<Record<string, string | undefined>>,
  tomlPath: string,
): ClientTomlServerEntry | undefined {
  const wanted = serverArg ?? env['AGENT_WECHAT_SERVER'] ?? toml?.activeServer;
  const servers = toml?.servers;
  if (wanted !== undefined) {
    const entry = servers?.[wanted];
    if (entry === undefined) {
      const known = servers === undefined ? [] : Object.keys(servers);
      throw new ConfigError(
        `client.toml has no server named "${wanted}" (available: ${
          known.length > 0 ? known.join(', ') : '(none)'
        }) in ${tomlPath}`,
        'server',
      );
    }
    return entry;
  }
  if (servers !== undefined) {
    const names = Object.keys(servers);
    if (names.length === 1) return servers[names[0] as string];
    if (names.length > 1) {
      throw new ConfigError(
        `client.toml has ${names.length} servers (${names.join(', ')}); pick one with --server or AGENT_WECHAT_SERVER`,
        'server',
      );
    }
  }
  return toml?.legacy;
}

/**
 * Token precedence matches the documented CLI > env > client.toml order:
 * `--token-file` → `AGENT_WECHAT_TOKEN` → `AGENT_WECHAT_TOKEN_FILE` →
 * `tokenFile` in client.toml. A CLI file path must not be overridden by an
 * ambient `AGENT_WECHAT_TOKEN` in the MCP host environment.
 */
async function resolveToken(
  tokenFileArg: string | undefined,
  env: Readonly<Record<string, string | undefined>>,
  entry: ClientTomlServerEntry | undefined,
  readFileImpl: (path: string) => Promise<string>,
): Promise<string> {
  if (tokenFileArg !== undefined) return readTokenFile(tokenFileArg, readFileImpl);
  const direct = env['AGENT_WECHAT_TOKEN'];
  if (typeof direct === 'string' && direct.trim().length > 0) return direct;
  const file = firstDefined(env['AGENT_WECHAT_TOKEN_FILE'], entry?.tokenFile);
  if (file === undefined) {
    throw new ConfigError(
      'no API token: set --token-file, AGENT_WECHAT_TOKEN_FILE, AGENT_WECHAT_TOKEN, or tokenFile in client.toml',
      'token',
    );
  }
  return readTokenFile(file, readFileImpl);
}

async function readTokenFile(
  file: string,
  readFileImpl: (path: string) => Promise<string>,
): Promise<string> {
  let bytes: string;
  try {
    bytes = await readFileImpl(file);
  } catch (error) {
    throw new ConfigError(
      `cannot read token file ${file}: ${error instanceof Error ? error.message : String(error)}`,
      'token',
    );
  }
  const token = bytes.replace(/[\r\n]+$/g, '').trim();
  if (token.length === 0) throw new ConfigError(`token file ${file} is empty`, 'token');
  return token;
}

function collectAllows(cliAllows: readonly string[], envAllows: string | undefined): string[] {
  const items = [...cliAllows];
  if (typeof envAllows === 'string') {
    for (const item of envAllows.split(',')) {
      const trimmed = item.trim();
      if (trimmed.length > 0) items.push(trimmed);
    }
  }
  return [...new Set(items)];
}

function readIntEnv(raw: string | undefined, name: string): number | undefined {
  if (raw === undefined || raw.trim().length === 0) return undefined;
  const parsed = Number.parseInt(raw, 10);
  if (!Number.isInteger(parsed) || parsed <= 0) {
    throw new ConfigError(`${name} must be a positive integer, got ${raw}`, name);
  }
  return parsed;
}

function validateUrl(raw: string): string {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new ConfigError(`daemon URL is not a valid URL: ${raw}`, 'url');
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new ConfigError(`daemon URL must use http or https, got ${url.protocol}`, 'url');
  }
  if (url.username.length > 0 || url.password.length > 0) {
    throw new ConfigError('daemon URL must not contain credentials', 'url');
  }
  if (url.pathname !== '/' && url.pathname !== '') {
    throw new ConfigError('daemon URL must be an origin (no path prefix)', 'url');
  }
  if (url.protocol === 'http:') {
    const host = url.hostname.toLowerCase();
    const loopback = host === '127.0.0.1' || host === 'localhost' || host === '::1' || host === '[::1]';
    if (!loopback) {
      throw new ConfigError(
        `plain HTTP is restricted to loopback hosts, got ${url.hostname} (use https via an authenticated tunnel)`,
        'url',
      );
    }
  }
  return url.origin;
}

function validateToken(token: string): string {
  if (token.length === 0) throw new ConfigError('API token is empty', 'token');
  if (/[\u0000-\u001f\u007f]/.test(token)) {
    throw new ConfigError('API token contains control characters', 'token');
  }
  return token;
}

function validateTimeout(ms: number): number {
  if (!Number.isInteger(ms) || ms <= 0 || ms > MAX_READBACK_TIMEOUT_MS) {
    throw new ConfigError(
      `readback timeout must be a positive integer <= ${MAX_READBACK_TIMEOUT_MS}, got ${ms}`,
      'readbackTimeoutMs',
    );
  }
  return ms;
}

function firstDefined<T>(...values: readonly (T | undefined)[]): T | undefined {
  for (const value of values) {
    if (value !== undefined && (typeof value !== 'string' || value.trim().length > 0)) return value;
  }
  return undefined;
}
