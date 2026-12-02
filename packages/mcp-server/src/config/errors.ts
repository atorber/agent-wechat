/** Raised for any invalid or missing configuration; never carries secrets. */
export class ConfigError extends Error {
  readonly field: string | undefined;

  constructor(message: string, field?: string | undefined) {
    super(message);
    this.name = 'ConfigError';
    this.field = field;
  }
}
