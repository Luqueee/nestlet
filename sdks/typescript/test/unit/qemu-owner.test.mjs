import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { countOwnedQemus, ownerVariable } from '../support/qemu-owner.mjs';

// The counter reads /proc, which only Linux has.
const skip = process.platform !== 'linux' && 'counts processes through /proc';
const dir = mkdtempSync(join(tmpdir(), 'qowner-'));
// The kernel names a process after the path it executed, as QEMU after its binary. `sleep` run
// through this link is one process: a shell loop would fork children that carry the same name and
// tag until they exec, and be counted twice now and then.
const link = join(dir, 'qemu-system-test');
if (!skip) symlinkSync(execFileSync('sh', ['-c', 'command -v sleep']).toString().trim(), link);
/** @type {number[]} */
const started = [];

/** A stand-in QEMU that carries `tag`. @param {string} tag */
async function qemu(tag) {
  // argv[0] stays `sleep` for a multi-call coreutils; the process name comes from the link's path.
  const child = spawn(link, ['infinity'], {
    argv0: 'sleep',
    env: { ...process.env, [ownerVariable]: tag },
    stdio: 'ignore',
  });
  assert.ok(child.pid);
  started.push(child.pid);
  for (let waited = 0; countOwnedQemus([tag]) === 0 && waited < 3000; waited += 20) await sleep(20);
  return child;
}

test.after(() => {
  for (const pid of started) {
    try {
      process.kill(pid);
    } catch {
      // already gone
    }
  }
  rmSync(dir, { recursive: true, force: true });
});

await test(
  'a test counts the QEMU of its tag and not the ones of another tag running at once',
  { skip },
  async () => {
    const mine = `mine-${process.pid}`;
    const other = `other-${process.pid}`;
    await qemu(mine);
    await qemu(other);
    await qemu(other);
    assert.equal(countOwnedQemus([mine]), 1);
    assert.equal(countOwnedQemus([other]), 2);
    assert.equal(countOwnedQemus([mine, other]), 3);
    assert.equal(countOwnedQemus([`none-${process.pid}`]), 0);
  },
);

await test(
  'a QEMU that outlived the process that started it is still counted',
  { skip },
  async () => {
    const tag = `orphan-${process.pid}`;
    // The shell exits at once and leaves the QEMU without its parent, as a dead host does.
    const pid = Number(
      execFileSync('sh', ['-c', `"${link}" infinity >/dev/null 2>&1 & echo $!`], {
        env: { ...process.env, [ownerVariable]: tag },
      }).toString(),
    );
    started.push(pid);
    for (let waited = 0; countOwnedQemus([tag]) === 0 && waited < 3000; waited += 20)
      await sleep(20);
    assert.equal(countOwnedQemus([tag]), 1);
  },
);

await test(
  'a QEMU of this user whose environment cannot be read fails the count instead of passing as clean',
  { skip },
  () => {
    const root = mkdtempSync(join(tmpdir(), 'qproc-'));
    try {
      mkdirSync(join(root, '4242'));
      writeFileSync(join(root, '4242', 'comm'), 'qemu-system-x86\n');
      mkdirSync(join(root, '4242', 'environ')); // reading a directory fails with EISDIR
      assert.throws(
        () => countOwnedQemus(['any'], { procRoot: root }),
        /cannot read the environment of QEMU process 4242/,
      );
      // Processes that are not QEMU are never read.
      mkdirSync(join(root, '4243'));
      writeFileSync(join(root, '4243', 'comm'), 'node\n');
      rmSync(join(root, '4242'), { recursive: true });
      assert.equal(countOwnedQemus(['any'], { procRoot: root }), 0);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
);
