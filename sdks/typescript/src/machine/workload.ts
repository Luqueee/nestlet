import { randomUUID } from 'node:crypto';
import {
  MachinesService,
  WorkloadState,
  type WorkloadStatus as WireStatus,
} from '../generated/machines_pb';
import type { WorkloadOptions, WorkloadStatus } from '../model/workload';
import { mapped, replayed } from './errors';
import type { Transport } from './transport';

const states: Partial<Record<WorkloadState, WorkloadStatus['state']>> = {
  [WorkloadState.STARTING]: 'starting',
  [WorkloadState.RUNNING]: 'running',
  [WorkloadState.EXITED]: 'exited',
  [WorkloadState.FAILED]: 'failed',
};

function workloadStatus(value: WireStatus): WorkloadStatus {
  const state = states[value.state];
  if (!state) throw new Error('Invalid Nestlet workload');
  const outcome = value.exit?.outcome;
  return {
    state,
    ...(outcome?.case === 'code' ? { exit: { code: outcome.value } } : {}),
    ...(outcome?.case === 'signal' ? { exit: { signal: outcome.value } } : {}),
    ...(value.failure ? { failure: value.failure } : {}),
    ...(value.cleanupFailure ? { cleanupFailure: value.cleanupFailure } : {}),
    releaseOnExit: value.releaseOnExit,
  };
}

export function workloadCalls(transport: Transport, machineId: string) {
  const call = async () => (await transport.machines()).call;
  return {
    startWorkload(options: WorkloadOptions) {
      const request = {
        ...options,
        argv: options.argv ? [...options.argv] : [],
        env: options.env ? options.env.map((entry) => ({ ...entry })) : [],
        machineId,
        requestId: options.requestId || randomUUID(),
      };
      return replayed('startWorkload', async () => {
        const reply = await (
          await call()
        )(MachinesService.method.startMachineWorkload, request, transport.signal, 180_000);
        if (!reply.workload) throw new Error('Invalid Nestlet workload');
        return workloadStatus(reply.workload);
      });
    },
    workload() {
      return mapped('workload', async () => {
        const reply = await (
          await call()
        )(MachinesService.method.getMachine, { machineId }, transport.signal, 5_000);
        return reply.workload ? workloadStatus(reply.workload) : undefined;
      });
    },
    renewLease() {
      return mapped('renewLease', async () => {
        const reply = await (
          await call()
        )(MachinesService.method.renewMachineLease, { machineId }, transport.signal, 5_000);
        return reply.leaseRemainingMs;
      });
    },
  };
}
