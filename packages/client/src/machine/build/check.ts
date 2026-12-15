// Local pre-flight for the arguments of a fluent plan: a wrong value fails here, with the argument's
// name, before anything is sent. The host applies the same rules to the plan it receives.
import { InvalidReferenceError, MachineConfigError } from '../errors';
import { isImage } from '../../facade/machines_ops';

export type Step =
  | { readonly kind: 'run'; readonly command: string | readonly string[] }
  | { readonly kind: 'env'; readonly vars: Readonly<Record<string, string>> }
  | { readonly kind: 'workdir'; readonly path: string }
  | { readonly kind: 'copy'; readonly source: string; readonly destination: string };

// A newline would end the instruction and start another one.
const lineBreak = /[\0\n\r]/;

/** The `FROM` reference: an image handle's digest, or a tag or digest string as given. */
export function fromReference(base: unknown, hostId: string): string {
  if (isImage(base)) {
    if (base.hostId !== hostId) throw new MachineConfigError('base', 'was issued by another host');
    return base.digest;
  }
  if (typeof base !== 'string' || !base)
    throw new InvalidReferenceError('base', 'must be an Image or a non-empty string');
  if (/[\s\0]/.test(base)) throw new MachineConfigError('base', 'must not contain whitespace');
  return base;
}

function checkRun(command: unknown): void {
  const valid = Array.isArray(command)
    ? command.length > 0 && command.every((part) => typeof part === 'string') && command[0] !== ''
    : typeof command === 'string' && command.trim() !== '' && !lineBreak.test(command);
  if (!valid)
    throw new MachineConfigError(
      'run',
      'must be a non-empty command string without line breaks, or a non-empty array of strings',
    );
}

function checkEnv(vars: unknown): void {
  if (typeof vars !== 'object' || vars === null || Array.isArray(vars))
    throw new MachineConfigError('env', 'must be an object of strings');
  for (const [key, value] of Object.entries(vars)) {
    if (!key || /[=\s\0]/.test(key))
      throw new MachineConfigError('env', 'names must be non-empty without "=", whitespace or NUL');
    if (typeof value !== 'string' || lineBreak.test(value))
      throw new MachineConfigError(
        'env',
        `the value of ${key} must be a string without line breaks`,
      );
  }
}

function checkWorkdir(path: unknown): void {
  if (typeof path !== 'string' || !path.startsWith('/') || lineBreak.test(path))
    throw new MachineConfigError('workdir', 'must be an absolute path without line breaks');
}

function checkCopyPaths(source: unknown, destination: unknown): void {
  if (typeof source !== 'string' || !source || source.startsWith('/') || source.includes('\0'))
    throw new MachineConfigError('copy', 'source must be a non-empty path relative to the context');
  if (source.split('/').includes('..'))
    throw new MachineConfigError('copy', 'source must not contain ".." segments');
  if (typeof destination !== 'string' || !destination || destination.includes('\0'))
    throw new MachineConfigError('copy', 'destination must be a non-empty path');
}

/** Checks one step as the plan received it, before anything is read or sent. */
export function checkStep(step: Step): void {
  if (step.kind === 'run') checkRun(step.command);
  else if (step.kind === 'env') checkEnv(step.vars);
  else if (step.kind === 'workdir') checkWorkdir(step.path);
  else checkCopyPaths(step.source, step.destination);
}
