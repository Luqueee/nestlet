// Seal a macOS bundle: write manifest.json with the SHA-256 of its three files.
//
//   bun run macos:seal <bundle-directory> [--guest-build BUILD] [--agent-sha256 HEX]
//
// Run it after the guest has been shut down. The directory must hold exactly disk.img,
// auxiliary.bin and hardware-model.bin and no manifest yet. --guest-build and
// --agent-sha256 are recorded for information only; the runtime verifies the three digests.
// Check the result with: cargo run -p nestlet-vmm --example verify-bundle -- <directory>
import { $ } from 'bun';
import { chmod, isDir, isRegular, ls } from '../lib/fs';
import { sha256File } from '../lib/hash';

class Failure extends Error {
  constructor(
    message: string,
    readonly code = 1,
  ) {
    super(message);
  }
}

export async function seal(dir: string, guestBuild = '', agentSha = ''): Promise<void> {
  if (!/^[A-Za-z0-9._-]*$/.test(guestBuild))
    throw new Failure('--guest-build may contain letters, digits, . _ - only', 64);
  if (!/^[0-9a-f]*$/.test(agentSha)) throw new Failure('--agent-sha256 must be lowercase hex', 64);
  if (agentSha && agentSha.length !== 64)
    throw new Failure('--agent-sha256 must be 64 hex digits', 64);
  if (!(await isDir(dir))) throw new Failure(`not a directory: ${dir}`);
  if (await Bun.file(`${dir}/manifest.json`).exists())
    throw new Failure(`${dir}/manifest.json already exists`);
  const names = ['disk.img', 'auxiliary.bin', 'hardware-model.bin'];
  for (const name of names) {
    if (!(await isRegular(`${dir}/${name}`)))
      throw new Failure(`missing regular file: ${dir}/${name}`);
  }
  const count = ls(dir).length;
  if (count !== 3)
    throw new Failure(
      `${dir} must hold exactly disk.img, auxiliary.bin and hardware-model.bin (found ${count} entries)`,
    );
  const size = Bun.file(`${dir}/disk.img`).size;
  if (size % 512) throw new Failure(`disk.img size ${size} is not a multiple of 512 bytes`);

  const [disk, aux, hardware] = await Promise.all(names.map((n) => sha256File(`${dir}/${n}`)));
  const manifest = {
    version: 1,
    files: { 'disk.img': disk, 'auxiliary.bin': aux, 'hardware-model.bin': hardware },
    ...(guestBuild && { guest_build: guestBuild }),
    ...(agentSha && { agent_sha256: agentSha }),
  };
  const tmp = `${dir}/.manifest.${crypto.randomUUID().slice(0, 6)}`;
  await Bun.write(tmp, JSON.stringify(manifest) + '\n');
  await chmod('644', tmp);
  await $`mv ${tmp} ${dir}/manifest.json`.quiet();
  console.log(`sealed ${dir} (manifest SHA-256 ${await sha256File(`${dir}/manifest.json`)})`);
}

if (import.meta.main) {
  const usage = (): never => {
    console.error(
      'usage: bun run macos:seal <bundle-directory> [--guest-build BUILD] [--agent-sha256 HEX]',
    );
    process.exit(64);
  };
  const [dir, ...rest] = Bun.argv.slice(2);
  if (!dir) usage();
  let guestBuild = '';
  let agentSha = '';
  for (let i = 0; i < rest.length; i += 2) {
    if (rest[i + 1] === undefined) usage();
    if (rest[i] === '--guest-build') guestBuild = rest[i + 1];
    else if (rest[i] === '--agent-sha256') agentSha = rest[i + 1];
    else usage();
  }
  try {
    await seal(dir, guestBuild, agentSha);
  } catch (error) {
    if (!(error instanceof Failure)) throw error;
    console.error(error.message);
    process.exit(error.code);
  }
}
