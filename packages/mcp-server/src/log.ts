/**
 * stderr-only logger. The stdio transport owns stdout exclusively (MCP
 * framing), so every log line — including internal diagnostics — must go to
 * stderr, and any configured secret must never appear in it.
 */

export type LogLevel = 'debug' | 'info' | 'warn' | 'error';

const LEVEL_ORDER: Readonly<Record<LogLevel, number>> = {
  debug: 10,
  info: 20,
  warn: 30,
  error: 40,
};

export type Logger = (level: LogLevel, message: string) => void;

export interface LoggerOptions {
  /** Drop lines below this level; defaults to `info`. */
  readonly minLevel?: LogLevel | undefined;
  /** Literal strings removed from every message before it is written. */
  readonly secrets?: readonly string[] | undefined;
  /** Line sink; defaults to a trailing-newline write on stderr. */
  readonly write?: ((line: string) => void) | undefined;
}

export function createLogger(options: LoggerOptions = {}): Logger {
  const min = LEVEL_ORDER[options.minLevel ?? 'info'];
  const write =
    options.write ?? ((line: string) => void process.stderr.write(`${line}\n`));
  return (level, message) => {
    if (LEVEL_ORDER[level] < min) return;
    let text = message;
    for (const secret of options.secrets ?? []) {
      // Very short strings would redact prose by accident; real tokens are long.
      if (secret.length >= 8) text = text.split(secret).join('<redacted>');
    }
    write(`[agent-wechat-mcp] ${new Date().toISOString()} ${level.toUpperCase()} ${text}`);
  };
}
