export interface ImageCapabilities {
  /** The local OCI image catalog can be used. */
  readonly images: boolean;
  /** Identity of this host's image catalog; image handles carry it. */
  readonly hostId: string;
  /** Largest archive `loadImage` accepts; zero when images are unavailable. */
  readonly maxArchiveBytes: bigint;
}

/**
 * An OCI image in the host's verified local catalog. Host-scoped: only the host that issued it
 * accepts it. It is not a boot disk.
 */
export interface Image {
  readonly kind: 'image';
  /** The host that issued this handle. */
  readonly hostId: string;
  /** `sha256:` and 64 lowercase hex digits of the image manifest. */
  readonly digest: string;
  /** Normalized tags (`name:tag`) that point at the image. */
  readonly tags: readonly string[];
  /** Sum of the manifest's config and layer sizes. */
  readonly sizeBytes: bigint;
  /** Absent when the image config records no creation time. */
  readonly createdAt: Date | undefined;
  readonly os: string;
  readonly architecture: string;
}

export interface ImageLayer {
  readonly digest: string;
  readonly sizeBytes: bigint;
  readonly mediaType: string;
}

export interface ImageDetail {
  readonly image: Image;
  readonly layers: readonly ImageLayer[];
  /** The image config as parsed JSON. Data only; it is never executed. */
  readonly config: unknown;
}

export interface ImageOptions {
  /** Aborting cancels the transfer. */
  readonly signal?: AbortSignal;
}

export interface LoadImageOptions extends ImageOptions {
  /** Tag to apply once the image is verified; `name` means `name:latest`. */
  readonly tag?: string;
}

export interface PruneReport {
  readonly removedDigests: readonly string[];
  readonly reclaimedBytes: bigint;
}

export interface RemoveReport {
  /** The image as it was before the removal. */
  readonly image: Image;
  /** False when only a tag was removed. */
  readonly contentDeleted: boolean;
}

/** The image catalog operations of `MachineClient`. */
export interface ImageClient {
  /**
   * Streams the OCI layout tar at `path` into the host's catalog, where it is verified. Needs
   * `negotiate().images`; not retried after a lost connection.
   */
  loadImage(path: string, options?: LoadImageOptions): Promise<Image>;
  /**
   * Writes the image as an OCI layout tar to a new file at `path`, atomically. An existing path
   * is never overwritten and a failed save leaves no file.
   */
  saveImage(image: Image | string, path: string, options?: ImageOptions): Promise<void>;
  listImages(): Promise<readonly Image[]>;
  /** A string is a tag or a digest, resolved on the host. */
  inspectImage(image: Image | string): Promise<ImageDetail>;
  /** Points `tag` at the image; a moved tag leaves the old content in place. */
  tagImage(image: Image | string, tag: string): Promise<Image>;
  /** A tag removes only that tag; a digest deletes the content and all its tags unless in use. */
  removeImage(image: Image | string): Promise<RemoveReport>;
  /** Deletes untagged, unused images. */
  pruneImages(): Promise<PruneReport>;
}
