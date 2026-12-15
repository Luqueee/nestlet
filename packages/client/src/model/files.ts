import type { FileWriteResult } from '../facade/files';
import type { HostCapabilities } from '../facade/capabilities';

/** What the host reports about file transfer: `MachineFiles` can be used up to `maxFileBytes`. */
export type FileCapabilities = Pick<HostCapabilities, 'files' | 'maxFileBytes'>;

export type { FileWriteResult };

export interface FileReadOptions {
  /** A positive integer up to `negotiate().maxFileBytes`; absent selects the host default. */
  readonly maxBytes?: number;
}

export interface FileWriteOptions {
  /** Permission bits, 0..0o7777; absent or 0 means 0o644. */
  readonly mode?: number;
}

/**
 * Bounded transfer of regular files, by absolute path, in the machine's guest root (`/` of a
 * system-disk machine, the image root filesystem of an image machine). Needs `negotiate().files`;
 * the machine must be running. Paths through a link or outside the root are refused
 * (`path-escape`); a missing file is `file-not-found`; a file over the bound is `file-too-large`.
 */
export interface MachineFiles {
  /** Reads the whole file into memory. */
  read(path: string, options?: FileReadOptions): Promise<Uint8Array>;
  /**
   * Creates the file or atomically replaces it; the parent directory must exist. A string is
   * UTF-8. A link at the final component is refused.
   */
  write(
    path: string,
    data: Uint8Array | string,
    options?: FileWriteOptions,
  ): Promise<FileWriteResult>;
  /**
   * Streams the local regular file `localPath` (never a link, directory or pipe) to `remotePath`
   * like `write`. A file that changes size while it is sent aborts the upload and leaves nothing.
   * The only operation that reads a caller-selected local path.
   */
  upload(
    localPath: string,
    remotePath: string,
    options?: FileWriteOptions,
  ): Promise<FileWriteResult>;
}
