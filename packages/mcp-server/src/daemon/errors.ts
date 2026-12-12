/** Structured failure of one daemon call; never embeds the token. */
export type DaemonErrorCode =
  | 'daemon_unreachable'
  | 'unauthorized'
  | 'forbidden'
  | 'api_error'
  | 'unexpected_response';

export class DaemonError extends Error {
  readonly code: DaemonErrorCode;
  readonly status: number | undefined;

  constructor(code: DaemonErrorCode, message: string, status?: number | undefined) {
    super(message);
    this.name = 'DaemonError';
    this.code = code;
    this.status = status;
  }
}
