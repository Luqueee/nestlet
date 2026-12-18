/**
 * No host can be reached or started: `nestlet-host` is not on `PATH`, or the host reports that its
 * guest assets or `/dev/kvm` are missing. The message names `nestlet setup`.
 */
export class HostSetupError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'HostSetupError';
  }
}
