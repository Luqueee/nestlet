import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { dirname } from 'node:path';
import type { BuildOptions, DockerfileOptions, DockerfilePlan, ImagePlan } from '../../model/build';
import type { MachineClient } from '../../model/client';
import { checkCopy, contextDirectory, ignoreRules } from './context';
import { checkStep, dockerfileOf, fromReference, type Step } from './render';
import { MachineConfigError } from '../errors';
import { isImage } from '../../facade/machines_ops';

const maxDockerfileBytes = 1 << 20;

const invalid = () =>
  new MachineConfigError('path', 'must be an existing regular file of at most 1 MiB, not a link');

/** The Dockerfile's text; the file must be regular and not a link, as for `files.upload`. */
async function readDockerfile(path: unknown): Promise<string> {
  if (typeof path !== 'string' || !path || path.includes('\0')) throw invalid();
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

/** The context and `copy` checks of a fluent plan; a plan without `copy` has no context. */
async function planContext(steps: readonly Step[], options: BuildOptions): Promise<BuildOptions> {
  const sources = steps.flatMap((step) => (step.kind === 'copy' ? [step.source] : []));
  const { context, ...rest } = options;
  if (sources.length === 0) return rest;
  if (context === undefined)
    throw new MachineConfigError('context', 'is required when the plan has copy steps');
  const directory = await contextDirectory(context);
  const ignore = await ignoreRules(directory, options.ignore);
  for (const source of sources) await checkCopy(directory, ignore, source);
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
      for (const step of steps) checkStep(step);
      const hostId = isImage(base) ? (await machines.negotiate()).hostId : '';
      const dockerfile = dockerfileOf(fromReference(base, hostId), steps);
      return machines.buildImage({ ...(await planContext(steps, options)), tag, dockerfile });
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
