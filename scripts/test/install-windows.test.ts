// install.ps1 in the PowerShell of Windows, with a release served here whose programs only note what they
// are asked. It changes the PATH of the user and puts it back. Elsewhere there is nothing to run.
import { afterAll, beforeAll, describe, expect, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const system = `${process.env.SystemRoot}\\System32`;
const script = join(import.meta.dir, '../../install/install.ps1');

async function powershell(command: string, env: Record<string, string> = {}) {
  const child = Bun.spawn([`${system}\\WindowsPowerShell\\v1.0\\powershell.exe`, '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', command], {
    env: { ...process.env, ...env }, stdin: 'ignore', stdout: 'pipe', stderr: 'pipe',
  });
  const [out, err, status] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  return { status, out, err: err.replace(/\r?\n/g, '') };
}

// nestlet.exe and nestletd.exe in one: the host ends when \`daemon stop\` asks for it.
const program = (version: string) => `using System; using System.IO; using System.Threading;
class P { static int Main(string[] a) {
  string dir = Environment.GetEnvironmentVariable("LOCALAPPDATA"), stop = dir + "\\\\stop", up = dir + "\\\\up";
  if (AppDomain.CurrentDomain.FriendlyName == "nestletd.exe") { File.WriteAllText(up, ""); while (!File.Exists(stop)) Thread.Sleep(20); return 0; }
  string asked = string.Join(" ", a);
  if (asked == "wait") { File.WriteAllText(up, ""); Thread.Sleep(-1); }
  if (asked == "--version") { Console.WriteLine("nestlet ${version}"); return 0; }
  File.AppendAllText(dir + "\\\\calls", "${version} " + asked + "\\n");
  if (File.Exists(dir + "\\\\stuck")) return 1;
  Console.Error.WriteLine("machines will stop"); File.WriteAllText(stop, ""); return 0; } }`;

describe.skipIf(process.platform !== 'win32')('install.ps1', () => {
  // With its short path (NESTLE~1), which Windows also gives to a user with a long name.
  const dir = process.platform === 'win32'
    ? Bun.spawnSync([`${system}\\cmd.exe`, '/c', 'for %I in (.) do @echo %~sI'], { cwd: mkdtempSync(join(tmpdir(), 'nestlet-install-')) }).stdout.toString().trim()
    : '';
  const files = join(dir, 'release');
  let server: Bun.Server<undefined>;
  let userPath = '';
  const running: Bun.Subprocess[] = [];
  const readPath = async () =>
    (await powershell("$k = Get-Item HKCU:\\Environment; $k.GetValue('Path', '', 'DoNotExpandEnvironmentNames'); if ($k.GetValueNames() -contains 'Path') { $k.GetValueKind('Path') }")).out.trim().split(/\r?\n/);
  const writePath = (value: string) => powershell("Set-ItemProperty HKCU:\\Environment Path $env:VALUE -Type ExpandString", { VALUE: value });

  async function release(version: string) {
    const stage = join(dir, `stage-${version}`);
    mkdirSync(join(stage, 'bin'), { recursive: true });
    const made = await powershell("Add-Type -TypeDefinition $env:CODE -OutputAssembly $env:OUT\\nestlet.exe -OutputType ConsoleApplication; Copy-Item $env:OUT\\nestlet.exe $env:OUT\\nestletd.exe", { CODE: program(version), OUT: join(stage, 'bin') });
    expect(made.err).toBe('');
    const zip = `nestlet-${version}-x86_64-windows.zip`;
    expect(Bun.spawnSync([`${system}\\tar.exe`, '-a', '-cf', join(files, zip), '-C', stage, 'bin']).exitCode).toBe(0);
    writeFileSync(join(files, `${zip}.sha256`), `${createHash('sha256').update(readFileSync(join(files, zip))).digest('hex')}  ${zip}\n`);
  }

  /** A user's directory, and the installer run for it as \`irm | iex\` does. */
  function computer(name: string) {
    const local = join(dir, name);
    mkdirSync(local);
    const calls = () => (existsSync(join(local, 'calls')) ? readFileSync(join(local, 'calls'), 'utf8') : '');
    const install = (version: string, before = '') =>
      powershell(`${before}; irm '${server.url}install.ps1' | iex`, { LOCALAPPDATA: local, NESTLET_VERSION: version, NESTLET_DOWNLOAD_BASE: `${server.url}`.replace(/\/$/, '') });
    const current = () => Bun.spawnSync([join(local, 'nestlet/bin/nestlet.exe'), '--version'], { env: { ...process.env, LOCALAPPDATA: local } }).stdout.toString().trim();
    const versions = () => readdirSync(join(local, 'nestlet/versions')).sort();
    /** A program of a release that stays until the host is stopped or it is killed, once it has said that it runs. */
    async function start(command: string[], cwd?: string) {
      rmSync(join(local, 'up'), { force: true });
      const child = Bun.spawn(command, { cwd, env: { ...process.env, LOCALAPPDATA: local } });
      running.push(child);
      // Another process writes it: there is only the file to watch.
      while (!existsSync(join(local, 'up'))) await Bun.sleep(20);
      return child;
    }
    return { local, install, calls, current, versions, start };
  }

  beforeAll(async () => {
    mkdirSync(files);
    for (const version of ['1.0.0', '1.1.0', '1.2.0', '6.6.6']) await release(version);
    writeFileSync(join(files, 'nestlet-6.6.6-x86_64-windows.zip.sha256'), `${'0'.repeat(64)}  x\n`);
    server = Bun.serve({
      port: 0, hostname: '127.0.0.1',
      async fetch(request) {
        const name = new URL(request.url).pathname.slice(1);
        // As bytes, install.ps1 too: GitHub serves every file of a release that way.
        const file = Bun.file(name === 'install.ps1' ? script : join(files, name));
        return (await file.exists()) ? new Response(file) : new Response('no', { status: 404 });
      },
    });
    [userPath] = await readPath();
  }, 120_000);
  afterAll(async () => {
    server?.stop(true);
    await writePath(userPath);
    for (const child of running) {
      child.kill();
      await child.exited;
    }
    rmSync(dir, { recursive: true, force: true });
  }, 60_000);

  test('a new terminal has nestlet, and the other entries of PATH stay as they were', async () => {
    const pc = computer('fresh');
    await writePath('%USERPROFILE%\\tools');
    // Installed again, it asks the program that is there to stop its host.
    for (const said of ['', 'machines will stop']) {
      const done = await pc.install('1.0.0');
      expect(done.err).toBe(said);
      expect(done.status).toBe(0);
      expect(done.out.trim()).toEndWith('run: nestlet daemon install');
    }
    expect(await readPath()).toEqual([`%USERPROFILE%\\tools;${pc.local}\\nestlet\\bin`, 'ExpandString']);
    expect(pc.current()).toBe('nestlet 1.0.0');
    expect(pc.versions()).toEqual(['1.0.0']);
  }, 60_000);

  test('a refused download leaves the installed version, and its host, untouched', async () => {
    const pc = computer('refused');
    expect((await pc.install('1.0.0')).status).toBe(0);
    for (const [version, before, message] of [
      ['6.6.6', '', 'does not match its SHA-256'],
      ['9.9.9', '', 'release 9.9.9 has no Windows build'],
      ['..\\1.1.0', '', 'is not a Nestlet version'],
      ['1.1.0', "function Get-ItemPropertyValue { 'ARM64' }", 'this is Windows on ARM64'],
    ]) {
      const done = await pc.install(version, before);
      expect(done.status).not.toBe(0);
      expect(done.err).toContain(message);
      expect(pc.current()).toBe('nestlet 1.0.0');
      expect(pc.versions()).toEqual(['1.0.0']);
    }
    expect(pc.calls()).toBe('');
  }, 90_000);

  test('a newer version stops the running host first, and only the one before it stays', async () => {
    const pc = computer('update');
    expect((await pc.install('1.0.0')).status).toBe(0);
    const host = await pc.start([join(pc.local, 'nestlet/versions/1.0.0/bin/nestletd.exe')]);

    writeFileSync(join(pc.local, 'stuck'), '');
    const stuck = await pc.install('1.1.0');
    expect(stuck.status).not.toBe(0);
    expect(stuck.err).toContain('did not stop');
    expect(pc.current()).toBe('nestlet 1.0.0');
    rmSync(join(pc.local, 'stuck'));

    const done = await pc.install('1.1.0');
    expect(done.err).toContain('machines will stop');
    expect(done.status).toBe(0);
    expect(await host.exited).toBe(0);
    expect(pc.calls()).toBe('1.0.0 daemon stop\n1.0.0 daemon stop\n');
    expect(pc.current()).toBe('nestlet 1.1.0');
    expect((await pc.install('1.2.0')).status).toBe(0);
    expect(pc.versions()).toEqual(['1.1.0', '1.2.0']);
  }, 90_000);

  test('new files held open leave the installed version, unless they are let go while the installer waits', async () => {
    const pc = computer('scanned');
    expect((await pc.install('1.0.0')).status).toBe(0);
    // As an antivirus does with what was just unpacked. No directory above an open file can be renamed.
    const scan = "function Expand-Archive { Microsoft.PowerShell.Archive\\Expand-Archive @args; $global:held = [IO.File]::Open($args[1] + '\\bin\\nestlet.exe', 'Open', 'Read', 'ReadWrite, Delete') }";

    const refused = await pc.install('1.0.0', scan);
    expect(refused.status).not.toBe(0);
    expect(refused.err).toContain('nothing was installed');
    expect(pc.current()).toBe('nestlet 1.0.0');
    expect(pc.versions()).toEqual(['1.0.0']);

    const done = await pc.install('1.0.0', `${scan}; function Start-Sleep { $held.Dispose() }`);
    expect(done.err).toBe('machines will stop');
    expect(done.status).toBe(0);
    expect(pc.current()).toBe('nestlet 1.0.0');
    expect(pc.versions()).toEqual(['1.0.0']);
  }, 90_000);

  test('a running program does not stop a reinstall, a terminal in its directory does', async () => {
    const pc = computer('busy');
    expect((await pc.install('1.0.0')).status).toBe(0);
    const bin = join(pc.local, 'nestlet/versions/1.0.0/bin');
    const program = await pc.start([join(bin, 'nestlet.exe'), 'wait']);
    expect((await pc.install('1.0.0')).status).toBe(0);
    expect(pc.current()).toBe('nestlet 1.0.0');

    const terminal = await pc.start([join(dir, 'stage-1.0.0/bin/nestlet.exe'), 'wait'], bin);
    const refused = await pc.install('1.0.0');
    expect(refused.status).not.toBe(0);
    expect(refused.err).toContain('is in use');
    expect(pc.current()).toBe('nestlet 1.0.0');
    expect((await pc.install('1.1.0')).status).toBe(0);
    expect(pc.current()).toBe('nestlet 1.1.0');

    // What could not be removed while it was used goes with a later install.
    for (const child of [program, terminal]) {
      child.kill();
      await child.exited;
    }
    expect((await pc.install('1.2.0')).status).toBe(0);
    expect(pc.versions()).toEqual(['1.1.0', '1.2.0']);
  }, 90_000);
});
