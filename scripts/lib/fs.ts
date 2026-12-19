// File helpers on Bun's own APIs (Bun.file, Bun.Glob, the Bun shell); `test` stands in for lstat/access.
import { $ } from 'bun';

export const stat = (path: string) =>
  Bun.file(path)
    .stat()
    .catch(() => undefined); // follows symlinks
export const isDir = async (path: string) => (await stat(path))?.isDirectory() ?? false;
export const test = async (flag: string, path: string) =>
  (await $`test ${flag} ${path}`.nothrow().quiet()).exitCode === 0;
// A regular file that is not a symlink.
export const isRegular = async (path: string) =>
  (await test('-f', path)) && !(await test('-L', path));
export const ls = (dir: string) =>
  [...new Bun.Glob('*').scanSync({ cwd: dir, dot: true, onlyFiles: false })].sort();
export const mkdirp = async (dir: string) => void (await $`mkdir -p ${dir}`.quiet());
export const rmrf = async (path: string) => void (await $`rm -rf ${path}`.nothrow().quiet());
export const chmod = async (mode: string, path: string) =>
  void (await $`chmod ${mode} ${path}`.quiet());
export const realpath = async (path: string) => (await $`realpath ${path}`.text()).trim();
export const dirname = (path: string) => path.slice(0, path.lastIndexOf('/')) || '/';
export const basename = (path: string) => path.slice(path.lastIndexOf('/') + 1);

export async function mkdtemp(): Promise<string> {
  const dir = `${Bun.env.TMPDIR || '/tmp'}/tmp.${crypto.randomUUID().slice(0, 10)}`;
  await mkdirp(dir);
  await chmod('700', dir);
  return dir;
}

export async function append(path: string, text: string): Promise<void> {
  await Bun.write(
    path,
    (await Bun.file(path)
      .text()
      .catch(() => '')) + text,
  );
}
