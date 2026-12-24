import { constants } from 'node:fs';
import { lstat, open } from 'node:fs/promises';
import { dirname } from 'node:path';
import type { BuildOptions, DockerfileOptions, DockerfilePlan, ImagePlan } from '../../model/build';
import type { MachineClient } from '../../model/client';
import { fromReference, type Step } from './check';
import { canPlan, submitPlan, type Plan } from './index';
import { MachineConfigError } from '../errors';
import { isImage } from '../references';

const maxDockerfileBytes = 1 << 20;

const invalid = () =>
  new MachineConfigError('path', 'must be an existing regular file of at most 1 MiB, not a link');

/** The Dockerfile's text; the file must be regular and not a link, as for `files.upload`. */
async function readDockerfile(path: unknown): Promise<string> {
  if (typeof path !== 'string' || !path || path.includes('\0')) throw invalid();
  // Windows has no O_NOFOLLOW, so a link has to be looked for before the open.
  if (process.platform === 'win32' && (await lstat(path).catch(() => undefined))?.isSymbolicLink())
    throw invalid();
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  const handle = await open(path, flags).catch(() => {
    throw invalid();
  });
  try {
    const info = await handle.stat();
    if (!info.isFile() || info.size > maxDockerfileBytes) throw invalid();
    return await handle.readFile('utf8');
  } finally {
    await handle.close();
  }
}

/** The plan the host renders and runs: the base, then the steps in the order declared. */
function wirePlan(base: string, steps: readonly Step[]): Plan {
  return {
    base,
    steps: steps.map((step) => {
      if (step.kind === 'run')
        return {
          step: {
            case: 'run',
            value: {
              form:
                typeof step.command === 'string'
                  ? { case: 'shell', value: step.command }
                  : { case: 'exec', value: { argv: [...step.command] } },
            },
          },
        };
      if (step.kind === 'env')
        return {
          step: {
            case: 'env',
            value: { vars: Object.entries(step.vars).map(([name, value]) => ({ name, value })) },
          },
        };
      if (step.kind === 'workdir') return { step: { case: 'workdir', value: step.path } };
      return {
        step: { case: 'copy', value: { source: step.source, destination: step.destination } },
      };
    }),
  };
}

/** A plan without `copy` has no context; one with it needs the directory the sources are in. */
function planOptions(steps: readonly Step[], options: BuildOptions): BuildOptions {
  const { context, ...rest } = options;
  if (!steps.some((step) => step.kind === 'copy')) return rest;
  if (context === undefined)
    throw new MachineConfigError('context', 'is required when the plan has copy steps');
  return options;
}

/**
 * `Image.from`: nothing is read, validated or sent until `build`. `client` is resolved then, so
 * a missing `NESTLET_SOCKET` also surfaces there.
 */
export function imagePlan(
  client: () => MachineClient,
  base: unknown,
  steps: readonly Step[] = [],
): ImagePlan {
  const next = (step: Step) => imagePlan(client, base, [...steps, step]);
  const plan: ImagePlan = {
    run: (command) =>
      next({ kind: 'run', command: Array.isArray(command) ? command.slice() : command }),
    env: (vars) =>
      next({ kind: 'env', vars: typeof vars === 'object' && vars !== null ? { ...vars } : vars }),
    workdir: (path) => next({ kind: 'workdir', path }),
    copy: (source, destination) => next({ kind: 'copy', source, destination }),
    async build(tag, options = {}) {
      const machines = client();
      const hostId = isImage(base) ? (await machines.negotiate()).hostId : '';
      if (!canPlan(machines)) throw new TypeError('the client cannot build plans');
      const sent = wirePlan(fromReference(base, hostId), steps);
      return machines[submitPlan](tag, sent, planOptions(steps, options));
    },
  };
  return Object.freeze(plan);
}

/** `Image.dockerfile`: the Dockerfile is read at `build`, once, before anything is sent. */
export function dockerfilePlan(
  client: () => MachineClient,
  path: string,
  defaults: DockerfileOptions = {},
): DockerfilePlan {
  const plan: DockerfilePlan = {
    async build(tag, options = {}) {
      const machines = client();
      const dockerfile = await readDockerfile(path);
      const context = options.context ?? defaults.context ?? dirname(path);
      return machines.buildImage({ ...options, tag, dockerfile, context });
    },
  };
  return Object.freeze(plan);
}
