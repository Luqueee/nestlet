/**
 * No host can be reached or started: `nestletd` is not on `PATH`, or the host reports that its
 * guest assets or `/dev/kvm` are missing. The message names `nestlet daemon install`.
 */
export class HostSetupError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'HostSetupError';
  }
}
