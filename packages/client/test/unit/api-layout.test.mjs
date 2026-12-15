import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { ceiling, oversized } from '../../scripts/check-api-layout.mjs';

await test('the API layout check names a file over the ceiling and passes at the ceiling', () => {
  const dir = mkdtempSync(join(tmpdir(), 'api-layout-'));
  try {
    writeFileSync(join(dir, 'fits.proto'), 'message M {}\n\n'.repeat(ceiling));
    writeFileSync(join(dir, 'big.proto'), 'message M {}\n'.repeat(ceiling + 1));
    const found = oversized(dir);
    assert.equal(found.length, 1);
    assert.match(found[0], /big\.proto: 251 non-blank lines/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
