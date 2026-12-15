/** A `.dockerignore`/`.gitignore` subset: the last pattern that matches a path decides. */
export interface Ignore {
  /** `path` is relative to the context with `/` separators; `directory` tells what it is. */
  (path: string, directory: boolean): boolean;
}

interface Rule {
  readonly negated: boolean;
  readonly directoryOnly: boolean;
  readonly test: RegExp;
}

const special = /[.+^${}()|[\]\\]/g;

function glob(pattern: string): string {
  let out = '';
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern.charAt(i);
    if (c === '*' && pattern.charAt(i + 1) === '*') {
      // `**/` spans any number of directories, a trailing `**` everything below.
      const slash = pattern.charAt(i + 2) === '/';
      out += slash ? '(?:.*/)?' : '.*';
      i += slash ? 2 : 1;
    } else if (c === '*') out += '[^/]*';
    else if (c === '?') out += '[^/]';
    else out += c.replace(special, '\\$&');
  }
  return out;
}

function rule(line: string): Rule | undefined {
  let text = line.trim();
  if (text === '' || text.startsWith('#')) return undefined;
  const negated = text.startsWith('!');
  if (negated) text = text.slice(1);
  const directoryOnly = text.endsWith('/');
  if (directoryOnly) text = text.slice(0, -1);
  // A slash anywhere but the end anchors the pattern; otherwise it matches at any depth.
  const anchored = text.includes('/');
  text = text.replace(/^\//, '');
  if (text === '') return undefined;
  const prefix = anchored ? '^' : '^(?:.*/)?';
  return { negated, directoryOnly, test: new RegExp(`${prefix}${glob(text)}$`) };
}

/** shortcut: no `\` escapes and no `[...]` classes, add them when a caller needs them. */
export function ignorer(patterns: readonly string[]): Ignore {
  const rules = patterns.flatMap((line) => rule(line) ?? []);
  return (path, directory) => {
    let ignored = false;
    for (const { negated, directoryOnly, test } of rules)
      if ((!directoryOnly || directory) && test.test(path)) ignored = !negated;
    return ignored;
  };
}
