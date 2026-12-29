// qboot, the firmware of a direct Linux boot: its pinned source, for guest:build and the archives that carry qboot.rom.
import { mkdirp } from '../lib/fs';
import { sha256File } from '../lib/hash';
import type { Steps } from '../lib/run';
import { fail } from '../lib/tools';

// The commit that QEMU ships.
const commit = '8ca302e86d685fa05b16e2b208888243da319941';
export const qboot = {
  commit,
  url: `https://github.com/bonzini/qboot/archive/${commit}.tar.gz`,
  sha256: '4366905a722f49e24b0194d1bb0089ffeddb338023262ba50f2fab4f7f419681',
  name: `qboot-${commit}.tar.gz`,
};

/** The path of the source tarball in the download cache of guest:build, downloaded when missing. */
export async function qbootTarball(steps: Steps): Promise<string> {
  const cache = Bun.env.NESTLET_GUEST_CACHE ?? `${Bun.env.HOME}/.cache/nestlet-guest`;
  const tarball = `${cache}/${qboot.name}`;
  await mkdirp(cache);
  if (!(await Bun.file(tarball).exists()) || (await sha256File(tarball)) !== qboot.sha256) {
    await steps.run('qboot source', ['curl', '-fsSL', '--retry', '3', '-o', tarball, qboot.url]);
    if ((await sha256File(tarball)) !== qboot.sha256) fail(`${qboot.url} does not match its pinned SHA-256`);
  }
  return tarball;
}

/** The tarball and the licence of qboot.rom: GPL-2.0, and the MIT notices of two headers that it is compiled with. */
export async function qbootSource(steps: Steps, work: string): Promise<{ tarball: string; licences: [string, string][] }> {
  const tarball = await qbootTarball(steps);
  const dir = `qboot-${qboot.commit}`;
  const headers = ['include/multiboot.h', 'include/start_info.h'];
  await steps.run('qboot licence', ['tar', '-xzf', tarball, '-C', work, ...['LICENSE', ...headers].map((f) => `${dir}/${f}`)]);
  const licences: [string, string][] = [['qboot LICENSE', await Bun.file(`${work}/${dir}/LICENSE`).text()]];
  for (const header of headers) {
    const text = await Bun.file(`${work}/${dir}/${header}`).text();
    licences.push([`qboot ${header}`, `${text.slice(0, text.indexOf('*/') + 2)}\n`]);
  }
  return { tarball, licences };
}
