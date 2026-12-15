import type { FileWriteResult } from '../facade/files';
import type { FileReadOptions, FileWriteOptions } from '../facade/machines';
import type { HostCapabilities } from '../facade/capabilities';
import type { MachineFiles } from '../facade/machines_api';

/** What the host reports about file transfer: `MachineFiles` can be used up to `maxFileBytes`. */
export type FileCapabilities = Pick<HostCapabilities, 'files' | 'maxFileBytes'>;

export type { FileReadOptions, FileWriteOptions, FileWriteResult, MachineFiles };
