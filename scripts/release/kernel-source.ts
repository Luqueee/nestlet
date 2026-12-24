// The source of the guest's kernel, for the archives that carry the kernel with the host.
import { kernel, kernelVersion } from '../guest/kernel';
import { mkdirp } from '../lib/fs';
import { sha256File } from '../lib/hash';
import type { Steps } from '../lib/run';
import { fail } from '../lib/tools';

export const linux = { version: kernelVersion, ...kernel, name: kernel.url.slice(kernel.url.lastIndexOf('/') + 1) };

/** The path of the tarball that guest:build uses, from the same cache, and the licences in it. */
export async function kernelSource(steps: Steps, work: string): Promise<{ tarball: string; licences: [string, string][] }> {
  const cache = Bun.env.NESTLET_GUEST_CACHE ?? `${Bun.env.HOME}/.cache/nestlet-guest`;
  const tarball = `${cache}/${linux.name}`;
  await mkdirp(cache);
  if (!(await Bun.file(tarball).exists()) || (await sha256File(tarball)) !== linux.sha256) {
    await steps.run('kernel source', ['curl', '-fsSL', '--retry', '3', '-o', tarball, linux.url]);
    if ((await sha256File(tarball)) !== linux.sha256) fail(`${linux.url} does not match its pinned SHA-256`);
  }
  const files = ['COPYING', 'LICENSES/preferred/GPL-2.0', 'LICENSES/exceptions/Linux-syscall-note'];
  const dir = `linux-${linux.version}`;
  await steps.run('kernel licence', ['tar', '-xJf', tarball, '-C', work, ...files.map((f) => `${dir}/${f}`)]);
  const licences: [string, string][] = [];
  for (const file of files) licences.push([`Linux ${file}`, await Bun.file(`${work}/${dir}/${file}`).text()]);
  return { tarball, licences };
}
