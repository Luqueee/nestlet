/** The embedded runtime cannot start or its required artifacts are unavailable. */
export class HostSetupError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'HostSetupError';
  }
}
