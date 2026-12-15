import type { Image } from './image-model.js';

export interface BuildCapabilities {
  /** `buildImage` can be used. */
  readonly build: boolean;
  /** Networks a build may ask for, besides none. */
  readonly buildNetworks: readonly string[];
  /** Largest build context in bytes; zero when builds are unavailable. */
  readonly maxContextBytes: number;
}

export interface BuildOptions {
  /**
   * The build context directory. Default: the Dockerfile's directory for a Dockerfile build.
   * Required when a fluent plan has `copy` steps; a plan without them sends an empty context.
   */
  readonly context?: string;
  /**
   * `.dockerignore`-style patterns, applied after those of a `.dockerignore` file at the context
   * root, if there is one. Blank lines and `#` comments are skipped; `*`, `?`, `**`, a trailing
   * `/` (directories only), a leading `/` (anchored) and `!` (negation, last match wins).
   */
  readonly ignore?: readonly string[];
  /** A name from `negotiate().buildNetworks`. Absent: the build has no network. */
  readonly network?: string;
  /** `false` runs every step even when an identical one was built before. Default `true`. */
  readonly cache?: boolean;
  /** Positive integer milliseconds; absent selects the host default. */
  readonly timeoutMs?: number;
  /** Aborting cancels the build on the host. */
  readonly signal?: AbortSignal;
}

/** The image a build published, and how the build ran. */
export interface BuiltImage extends Image {
  /** The network mode applied: `none` or the approved network's name. */
  readonly network: string;
  /** Steps reused from the build cache. */
  readonly cachedSteps: number;
  readonly totalSteps: number;
}

export interface BuildRequest extends BuildOptions {
  /** Local tag to publish (`name:tag`). */
  readonly tag: string;
  /** The Dockerfile text. */
  readonly dockerfile: string;
}

/** An immutable build plan; nothing is read or sent until `build`. */
export interface ImagePlan {
  /** A string runs through the shell, an array is the exec form. */
  run(command: string | readonly string[]): ImagePlan;
  env(vars: Readonly<Record<string, string>>): ImagePlan;
  /** An absolute path. */
  workdir(path: string): ImagePlan;
  /** `source` is relative to the build context; `destination` is absolute or relative to `workdir`. */
  copy(source: string, destination: string): ImagePlan;
  build(tag: string, options?: BuildOptions): Promise<BuiltImage>;
}

export interface DockerfilePlan {
  build(tag: string, options?: BuildOptions): Promise<BuiltImage>;
}

export interface DockerfileOptions {
  /** Default build context; `build` options override it. Default: the Dockerfile's directory. */
  readonly context?: string;
}

/** The image build operation of `MachineClient`. */
export interface BuildClient {
  /**
   * Builds an image from a Dockerfile and a packed context inside an isolated build VM of the
   * host. Needs `negotiate().build`; bases come from the local catalog, never from a registry.
   * `MachineError.detail` carries the host's build diagnostics. Not retried.
   */
  buildImage(request: BuildRequest): Promise<BuiltImage>;
}
