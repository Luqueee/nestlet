import { expect, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readdir, readFile, readlink, realpath, rm, stat, writeFile } from 'node:fs/promises';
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

type Mac = { system?: string; machine?: string; appleSilicon?: string };

/** A computer that says it is a Mac, with a release server that has the versions `publish` was given. */
async function onMac(run: (mac: {
  dir: string;
  versions: string;
  bin: string;
  requests: string[];
  downloads: string;
  publish: (version: string) => Promise<string>;
  install: (version: string, as?: Mac) => Promise<{ exitCode: number; stdout: string; stderr: string }>;
}) => Promise<void>) {
  // The installer resolves links, and a temporary directory can be behind one.
  const dir = await realpath(await mkdtemp(join(tmpdir(), 'nestlet-installer-mac-')));
  const [home, tools, downloads] = ['home with spaces', 'tools', 'downloads'].map((name) => join(dir, name));
  const [versions, bin] = [join(home, '.local/share/nestlet/versions'), join(home, '.local/bin')];
  await Promise.all([home, tools, downloads].map((path) => mkdir(path)));
  await writeFile(join(tools, 'uname'), '#!/bin/sh\ncase "$1" in -s) echo "$FAKE_SYSTEM" ;; -m) echo "$FAKE_MACHINE" ;; esac\n', { mode: 0o755 });
  await writeFile(join(tools, 'sysctl'), '#!/bin/sh\n[ "$*" = "-n hw.optional.arm64" ] && [ -n "$FAKE_ARM64" ] && echo "$FAKE_ARM64"\n', { mode: 0o755 });
  const requests: string[] = [];
  const server = Bun.serve({
    port: 0,
    async fetch(request) {
      const name = new URL(request.url).pathname.slice(1);
      requests.push(name);
      if (name.includes('broken')) return new Response('Bad Request', { status: 400 });
      const file = Bun.file(join(downloads, name));
      return (await file.exists()) ? new Response(file) : new Response('Not Found', { status: 404 });
    },
  });
  try {
    await run({
      dir, versions, bin, requests, downloads,
      async publish(version) {
        const stage = join(dir, `stage-${version}`);
        const guest = join(stage, 'share/nestlet/guest', version);
        await Promise.all([join(stage, 'bin'), guest].map((path) => mkdir(path, { recursive: true })));
        await writeFile(join(stage, 'bin/nestlet'), `#!/bin/sh\n[ "$1" = completion ] && echo '# completion' || echo 'nestlet ${version}'\n`, { mode: 0o755 });
        for (const name of ['nestletd', 'nestlet-net', 'nestlet-vz-helper', 'mke2fs'])
          await writeFile(join(stage, 'bin', name), `#!/bin/sh\necho '${name} ${version}'\n`, { mode: 0o755 });
        await writeFile(join(guest, 'kernel'), version);
        await writeFile(join(stage, 'README'), version);
        const name = `nestlet-${version}-aarch64-macos.tar.gz`;
        expect(Bun.spawnSync(['tar', '-czf', join(downloads, name), '-C', stage, 'README', 'bin', 'share']).exitCode).toBe(0);
        const digest = createHash('sha256').update(await readFile(join(downloads, name))).digest('hex');
        await writeFile(join(downloads, `${name}.sha256`), `${digest}  ${name}\n`);
        return name;
      },
      async install(version, { system = 'Darwin', machine = 'arm64', appleSilicon = '1' } = {}) {
        const { XDG_DATA_HOME: _data, XDG_CONFIG_HOME: _config, ZDOTDIR: _zsh, ...inherited } = process.env;
        const env = {
          ...inherited, HOME: home, PATH: `${tools}:/usr/bin:/bin`, NESTLET_VERSION: version, NESTLET_INSTALL_DIR: '',
          NESTLET_DOWNLOAD_BASE: server.url.href, FAKE_SYSTEM: system, FAKE_MACHINE: machine, FAKE_ARM64: appleSilicon,
        };
        // Not spawnSync, which would stop the server too.
        const child = Bun.spawn(['/bin/sh', `${root}/install/install.sh`], { env, stdout: 'pipe', stderr: 'pipe' });
        const [stdout, stderr, exitCode] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
        return { exitCode, stdout, stderr };
      },
    });
  } finally {
    await server.stop(true);
    await rm(dir, { recursive: true, force: true });
  }
}

const says = (program: string) => Bun.spawnSync([program, '--version']).stdout.toString().trim();

test('installer puts a macOS version in its own directory and links both commands', () =>
  onMac(async ({ versions, bin, publish, install }) => {
    await publish('1.0.0');
    const run = await install('1.0.0');
    expect(run.stderr).toContain('is not on PATH');
    expect(run.exitCode).toBe(0);
    expect(run.stdout).toEndWith('\nrun: nestlet daemon install\n');
    for (const name of ['nestlet', 'nestletd']) {
      expect(await readlink(join(bin, name))).toBe(join(versions, '1.0.0/bin', name));
      expect(says(join(bin, name))).toBe(`${name} 1.0.0`);
    }
    expect(await readFile(join(versions, '1.0.0/share/nestlet/guest/1.0.0/kernel'), 'utf8')).toBe('1.0.0');
    expect(await readdir(versions)).toEqual(['1.0.0']);
    expect((await stat(join(versions, '1.0.0'))).mode & 0o777).toBe(0o755);
  }));

test('installer knows Apple Silicon under Rosetta, and refuses other systems before any download', () =>
  onMac(async ({ dir, versions, requests, publish, install }) => {
    await publish('1.0.0');
    const refused: [Mac, string][] = [
      [{ machine: 'x86_64', appleSilicon: '' }, 'Apple Silicon is required (found an Intel Mac, x86_64)'],
      [{ machine: 'x86_64', appleSilicon: '0' }, 'Apple Silicon is required'],
      [{ system: 'Linux', machine: 'aarch64' }, 'only x86-64 is supported (found aarch64)'],
      [{ system: 'FreeBSD', machine: 'amd64' }, 'found FreeBSD amd64'],
    ];
    for (const [as, message] of refused) {
      const run = await install('1.0.0', as);
      expect(run.exitCode).not.toBe(0);
      expect(run.stderr).toContain(message);
    }
    expect(requests).toEqual([]);
    expect(await readdir(join(dir, 'home with spaces'))).toEqual([]);
    expect((await install('1.0.0', { machine: 'x86_64' })).exitCode).toBe(0);
    expect(await readdir(versions)).toEqual(['1.0.0']);
  }));

test('installer installs nothing on macOS from a wrong digest or a release without a macOS build', () =>
  onMac(async ({ dir, versions, bin, downloads, publish, install }) => {
    const name = await publish('1.0.0');
    await writeFile(join(downloads, `${name}.sha256`), `${'0'.repeat(64)}  ${name}\n`);
    const wrong = await install('1.0.0');
    expect(wrong.exitCode).not.toBe(0);
    expect(wrong.stderr).toContain('does not match its SHA-256');
    const old = await install('0.7.2');
    expect(old.exitCode).not.toBe(0);
    expect(old.stderr).toContain('release 0.7.2 has no macOS build');
    expect(await readdir(join(dir, 'home with spaces'))).toEqual([]);

    // The same failures over an installed version leave it in place.
    await publish('1.1.0');
    expect((await install('1.1.0')).exitCode).toBe(0);
    expect((await install('1.0.0')).exitCode).not.toBe(0);
    expect(await readdir(versions)).toEqual(['1.1.0']);
    expect(says(join(bin, 'nestletd'))).toBe('nestletd 1.1.0');
  }));

test('installer does not take a failing server for a release without a macOS build', () =>
  onMac(async ({ install }) => {
    const run = await install('broken');
    expect(run.exitCode).not.toBe(0);
    expect(run.stderr).toContain('cannot download');
    expect(run.stderr).not.toContain('no macOS build');
  }));

test('installer keeps the previous macOS version and deletes only older ones', () =>
  onMac(async ({ dir, versions, bin, publish, install }) => {
    for (const version of ['1.0.0', '1.1.0', '1.2.0']) await publish(version);
    expect((await install('1.0.0')).exitCode).toBe(0);
    await mkdir(join(versions, 'notes'));
    expect((await install('1.1.0')).exitCode).toBe(0);
    expect((await readdir(versions)).sort()).toEqual(['1.0.0', '1.1.0', 'notes']);

    // Again the same version: the damaged file comes back, and the previous version stays.
    await writeFile(join(versions, '1.1.0/bin/mke2fs'), 'damaged');
    await writeFile(join(versions, '1.1.0/left-over'), '');
    expect((await install('1.1.0')).exitCode).toBe(0);
    expect(says(join(versions, '1.1.0/bin/mke2fs'))).toBe('mke2fs 1.1.0');
    expect((await readdir(join(versions, '1.1.0'))).sort()).toEqual(['README', 'bin', 'share']);
    expect((await readdir(versions)).sort()).toEqual(['1.0.0', '1.1.0', 'notes']);

    // It stops between moving the old copy away and the new one in: the old copy comes back.
    const mv = join(dir, 'tools/mv');
    await writeFile(mv, `#!/bin/sh\ncase "$1" in *.new.*.old) ;; *.new.*) exit 1 ;; esac\nexec /bin/mv "$@"\n`, { mode: 0o755 });
    expect((await install('1.1.0')).exitCode).not.toBe(0);
    await rm(mv);
    expect(says(join(bin, 'nestlet'))).toBe('nestlet 1.1.0');
    expect((await readdir(versions)).sort()).toEqual(['1.0.0', '1.1.0', 'notes']);

    expect((await install('1.2.0')).exitCode).toBe(0);
    expect((await readdir(versions)).sort()).toEqual(['1.1.0', '1.2.0', 'notes']);
    expect(says(join(bin, 'nestlet'))).toBe('nestlet 1.2.0');
  }));
