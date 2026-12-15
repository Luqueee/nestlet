import { defineConfig } from 'tsdown';

// One output file per source file: the tests and the architecture check address internal
// modules in dist, and the entries stay `dist/index` and `dist/entry`.
export default defineConfig({
  entry: ['src/**/*.ts'],
  unbundle: true,
  format: 'esm',
  platform: 'node',
  target: 'node24',
  outDir: 'dist',
  clean: true,
  dts: true,
  outExtensions: () => ({ js: '.js', dts: '.d.ts' }),
  tsconfig: 'tsconfig.build.json',
});
