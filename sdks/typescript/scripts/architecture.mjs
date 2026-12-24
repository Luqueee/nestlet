import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { cycles, filesUnder, imports, localTarget } from './architecture-graph.mjs';

const packageRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** @param {unknown} value @returns {value is Record<string, unknown>} */
function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** @param {unknown} value @returns {value is string[]} */
function isStringArray(value) {
  return (
    Array.isArray(value) && value.every((/** @type {unknown} */ edge) => typeof edge === 'string')
  );
}

/** @param {string} file @param {unknown} edges @param {string[]} registered @returns {asserts edges is string[]} */
function checkPolicyEntry(file, edges, registered) {
  if (!file.startsWith('src/') || !file.endsWith('.ts') || !isStringArray(edges)) {
    throw new Error(`invalid policy entry: ${file}`);
  }
  if (new Set(edges).size !== edges.length) {
    throw new Error(`invalid policy entry: ${file}`);
  }
  for (const edge of edges) {
    if (edge.startsWith('src/') && !registered.includes(edge))
      throw new Error(`unknown policy target: ${file} -> ${edge}`);
    if (edge.startsWith('.') || edge.startsWith('/'))
      throw new Error(`invalid policy target: ${file} -> ${edge}`);
  }
}

/** @param {string} root @param {(message: string) => void} report */
function checkPolicy(root, report) {
  /** @type {unknown} */
  const raw = JSON.parse(readFileSync(path.join(root, 'architecture.json'), 'utf8'));
  if (!isRecord(raw)) throw new Error('policy must be an object');
  /** @type {Record<string, string[]>} */
  const policy = {};
  const files = filesUnder(root, 'src');
  const registered = Object.keys(raw).toSorted((a, b) => a.localeCompare(b, 'en'));
  for (const file of files)
    if (!registered.includes(file)) report(`inventory: unregistered source ${file}`);
  for (const file of registered) {
    if (!files.includes(file)) report(`inventory: missing source ${file}`);
    const edges = raw[file];
    checkPolicyEntry(file, edges, registered);
    policy[file] = edges;
  }
  return { files, policy };
}

/** @param {string} root @param {string[]} files @param {Record<string, string[]>} policy @param {(message: string) => void} report */
function checkGraph(root, files, policy, report) {
  /** @type {Map<string, string[]>} */
  const graph = new Map();
  for (const file of files) {
    if (!Object.hasOwn(policy, file)) continue;
    const edges = [];
    for (const specifier of imports(readFileSync(path.join(root, file), 'utf8'), file, report)) {
      const target = localTarget(file, specifier) ?? specifier;
      if (
        (specifier.startsWith('.') && !Object.hasOwn(policy, target)) ||
        !policy[file]?.includes(target)
      ) {
        report(`dependency: ${file} -> ${target} is not allowed`);
      }
      if (target.startsWith('src/')) edges.push(target);
    }
    graph.set(
      file,
      edges.toSorted((a, b) => a.localeCompare(b, 'en')),
    );
  }
  cycles(graph, report);
}

/** The only package entry points, by subpath, with their built files. */
const entries = new Map([
  ['.', 'index'],
  ['./machines', 'entry'],
  ['./grpc', 'grpc'],
]);

/** @param {string} root @param {(message: string) => void} report */
function checkExports(root, report) {
  /** @type {unknown} */
  const manifest = JSON.parse(readFileSync(path.join(root, 'package.json'), 'utf8'));
  const exports = isRecord(manifest) ? manifest.exports : undefined;
  const ok =
    isRecord(exports) &&
    Object.keys(exports).every((subpath) => entries.has(subpath)) &&
    isRecord(exports['.']) &&
    [...entries].every(([subpath, name]) => {
      const entry = exports?.[subpath];
      return (
        entry === undefined ||
        (isRecord(entry) &&
          entry.types === `./dist/${name}.d.ts` &&
          entry.import === `./dist/${name}.js` &&
          Object.keys(entry).every((key) => key === 'types' || key === 'import'))
      );
    });
  if (!ok) {
    report(
      'public-entry: package exports must expose only the registered entries with their declarations',
    );
  }
}

/** @param {string} root @param {string[]} files */
function declarations(root, files) {
  const configPath = path.join(root, 'tsconfig.build.json');
  const config = ts.readConfigFile(configPath, (name) => ts.sys.readFile(name));
  if (config.error) throw new Error(ts.flattenDiagnosticMessageText(config.error.messageText, ' '));
  const parsed = ts.parseJsonConfigFileContent(config.config, ts.sys, root);
  if (parsed.errors[0])
    throw new Error(ts.flattenDiagnosticMessageText(parsed.errors[0].messageText, ' '));
  const options = {
    ...parsed.options,
    declaration: true,
    emitDeclarationOnly: true,
    noEmit: false,
  };
  const program = ts.createProgram(
    files.map((file) => path.join(root, file)),
    options,
  );
  /** @type {Map<string, string>} */
  const output = new Map();
  const emitted = program.emit(undefined, (name, text) => output.set(path.resolve(name), text));
  const errors = [...ts.getPreEmitDiagnostics(program), ...emitted.diagnostics].filter(
    (item) => item.category === ts.DiagnosticCategory.Error,
  );
  if (errors.length || emitted.emitSkipped)
    throw new Error(
      `declaration analysis failed: ${errors.map((item) => ts.flattenDiagnosticMessageText(item.messageText, ' ')).join('; ')}`,
    );
  return { output, outDir: path.resolve(options.outDir ?? root) };
}

/** @param {string} specifier */
const grpcDependency = (specifier) =>
  specifier === '@connectrpc/connect' || specifier.startsWith('@bufbuild/protobuf');

/** @param {string} root @param {string[]} files @param {(message: string) => void} report */
function checkPublicTypes(root, files, report) {
  const { output, outDir } = declarations(root, files);
  /** @type {Set<string>} */
  const visited = new Set();
  /** @param {string} file @param {boolean} grpc */
  function visit(file, grpc) {
    const key = `${grpc}:${file}`;
    if (visited.has(key)) return;
    visited.add(key);
    const text = output.get(file);
    if (text === undefined) throw new Error(`missing public declaration: ${file}`);
    for (const specifier of imports(text, path.relative(root, file), report)) {
      if (specifier.startsWith('.')) {
        const target = path.resolve(
          path.dirname(file),
          `${specifier.replace(/\.(?:mjs|cjs|js)$/, '')}.d.ts`,
        );
        if (!grpc && path.relative(outDir, target).startsWith(`generated${path.sep}`))
          report(`public-type: generated wire type reachable from ${path.relative(root, file)}`);
        visit(target, grpc);
      } else if (!specifier.startsWith('node:') && !(grpc && grpcDependency(specifier))) {
        report(`public-type: ${specifier} reachable from ${path.relative(root, file)}`);
      }
    }
  }
  for (const name of entries.values()) {
    const declaration = path.join(outDir, `${name}.d.ts`);
    if (output.has(declaration)) visit(declaration, name === 'grpc');
  }
}

/** @param {string} [root] @returns {string[]} */
export function validate(root = packageRoot) {
  /** @type {string[]} */
  const findings = [];
  /** @param {string} message */
  const report = (message) => findings.push(message);
  try {
    const { files, policy } = checkPolicy(root, report);
    checkGraph(root, files, policy, report);
    checkExports(root, report);
    checkPublicTypes(root, files, report);
  } catch (error) {
    report(`analysis: ${error instanceof Error ? error.message : String(error)}`);
  }
  return [...new Set(findings)].toSorted((a, b) => a.localeCompare(b, 'en'));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const findings = validate();
  if (findings.length) {
    for (const finding of findings) console.error(finding);
    process.exitCode = 1;
  } else console.log('Client architecture check passed');
}
