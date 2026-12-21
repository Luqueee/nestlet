import { expect, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { root } from '../lib/root';

const archive = 'nestlet-1.2.3-x86_64-linux-musl.tar.gz';

async function fixture(dir: string, fail = false) {
  const stage = join(dir, 'stage');
  const downloads = join(dir, 'downloads');
  const home = join(dir, 'home with spaces');
  const installed = join(dir, 'installed');
  const bin = join(dir, 'bin');
  const data = join(dir, "data with 'quotes' and spaces");
  const config = join(dir, 'config with spaces');
  const zdotdir = join(dir, 'zsh config with spaces');
  await Promise.all([join(stage, 'bin'), downloads, home, installed, bin, zdotdir].map((path) => mkdir(path, { recursive: true })));
  await writeFile(join(bin, 'sudo'), `#!/bin/sh\necho called > '${dir}/sudo-called'\nexit 1\n`, { mode: 0o755 });
  await writeFile(join(stage, 'bin', 'nestlet'), `#!/bin/sh
[ "$1" = completion ] || exit 1
${fail ? 'exit 1' : `case "$2" in
  bash) printf '%s\\n' 'complete -W nestlet-test nestlet' ;;
  zsh) printf '%s\\n' '_nestlet_test() { compadd nestlet-test; }' 'compdef _nestlet_test nestlet' ;;
  fish) printf '%s\\n' 'complete -c nestlet -f -a nestlet-test' ;;
  *) exit 1 ;;
esac`}
`, { mode: 0o755 });
  await writeFile(join(stage, 'bin', 'nestletd'), '#!/bin/sh\n', { mode: 0o755 });
  for (const name of ['nestlet', 'nestletd']) await writeFile(join(installed, name), `old ${name}`);
  await writeFile(join(home, '.bashrc'), '# existing bash\n');
  await writeFile(join(zdotdir, '.zshrc'), '# existing zsh\n');
  const packed = Bun.spawnSync(['tar', '-czf', join(downloads, archive), '-C', stage, 'bin/nestlet', 'bin/nestletd']);
  expect(packed.exitCode).toBe(0);
  const digest = createHash('sha256').update(await readFile(join(downloads, archive))).digest('hex');
  await writeFile(join(downloads, `${archive}.sha256`), `${digest}  ${archive}\n`);
  const env = { ...process.env, HOME: home, XDG_DATA_HOME: data, XDG_CONFIG_HOME: config, ZDOTDIR: zdotdir, PATH: `${installed}:${bin}:/usr/bin:/bin`, NESTLET_VERSION: '1.2.3', NESTLET_DOWNLOAD_BASE: `file://${downloads}`, NESTLET_INSTALL_DIR: installed };
  const run = () => Bun.spawnSync(['/bin/sh', `${root}/install/install.sh`], { env });
  return { downloads, home, installed, data, config, zdotdir, stage, env, run };
}

async function unchanged(f: { installed: string; home: string; zdotdir: string; data: string; config: string }, dir: string) {
  for (const name of ['nestlet', 'nestletd']) expect(await readFile(join(f.installed, name), 'utf8')).toBe(`old ${name}`);
  expect(await readFile(join(f.home, '.bashrc'), 'utf8')).toBe('# existing bash\n');
  expect(await readFile(join(f.zdotdir, '.zshrc'), 'utf8')).toBe('# existing zsh\n');
  expect(await Bun.file(join(f.data, 'nestlet', 'completion.bash')).exists()).toBe(false);
  expect(await Bun.file(join(f.config, 'fish', 'completions', 'nestlet.fish')).exists()).toBe(false);
  expect(await Bun.file(join(dir, 'sudo-called')).exists()).toBe(false);
}

test('installer refuses a bad checksum without changing binaries or configuration', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-installer-'));
  try {
    const f = await fixture(dir);
    await writeFile(join(f.downloads, `${archive}.sha256`), `${'0'.repeat(64)}  ${archive}\n`);
    const run = f.run();
    expect(run.exitCode).not.toBe(0);
    expect(run.stderr.toString()).toContain('does not match its SHA-256');
    await unchanged(f, dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('installer leaves binaries and configuration untouched if completion generation fails', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-installer-'));
  try {
    const f = await fixture(dir, true);
    const run = f.run();
    expect(run.exitCode).not.toBe(0);
    expect(run.stderr.toString()).toContain('cannot generate bash completion');
    await unchanged(f, dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('installer updates completions without duplicate rc entries and new shells activate them', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-installer-'));
  try {
    const f = await fixture(dir);
    const first = f.run();
    expect(first.exitCode).toBe(0);
    expect(first.stdout.toString()).toContain('nestlet daemon install');
    for (const shell of ['bash', 'zsh']) {
      const path = join(f.data, 'nestlet', `completion.${shell}`);
      if (await Bun.file(path).exists()) await writeFile(path, 'stale completion');
    }
    const fish = join(f.config, 'fish', 'completions', 'nestlet.fish');
    if (await Bun.file(fish).exists()) await writeFile(fish, 'stale completion');
    expect(f.run().exitCode).toBe(0);
    for (const name of ['nestlet', 'nestletd']) expect(await readFile(join(f.installed, name), 'utf8')).toBe(await readFile(join(f.stage, 'bin', name), 'utf8'));
    for (const [shell, rc] of [['bash', join(f.home, '.bashrc')], ['zsh', join(f.zdotdir, '.zshrc')]] as const) {
      if (Bun.spawnSync(['/bin/sh', '-c', `command -v ${shell}`], { env: f.env }).exitCode !== 0) continue;
      const contents = await readFile(rc, 'utf8');
      expect(contents).toContain(`# existing ${shell}\n`);
      expect(contents.match(/# nestlet completion/g)).toHaveLength(1);
      expect(await Bun.file(join(f.data, 'nestlet', `completion.${shell}`)).exists()).toBe(true);
      const command = shell === 'bash' ? 'complete -p nestlet' : 'print -r -- ${_comps[nestlet]}';
      const session = Bun.spawnSync([shell, '-ic', command], { env: f.env });
      expect(session.exitCode).toBe(0);
      expect(session.stdout.toString()).toContain(shell === 'bash' ? 'nestlet-test' : '_nestlet_test');
    }
    if (Bun.spawnSync(['/bin/sh', '-c', 'command -v fish'], { env: f.env }).exitCode === 0) {
      expect(await Bun.file(join(f.config, 'fish', 'completions', 'nestlet.fish')).exists()).toBe(true);
      const session = Bun.spawnSync(['fish', '-ic', "complete -C 'nestlet '"], { env: f.env });
      expect(session.exitCode).toBe(0);
      expect(session.stdout.toString()).toContain('nestlet-test');
    }
    expect(await Bun.file(join(dir, 'sudo-called')).exists()).toBe(false);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
