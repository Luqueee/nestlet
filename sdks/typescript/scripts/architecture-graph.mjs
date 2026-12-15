import { readdirSync } from 'node:fs';
import path from 'node:path';
import ts from 'typescript';

/** @param {string} root @param {string} directory @returns {string[]} */
export function filesUnder(root, directory) {
  /** @type {string[]} */
  const files = [];
  for (const entry of readdirSync(path.join(root, directory), { withFileTypes: true })) {
    const name = path.posix.join(directory, entry.name);
    if (entry.isSymbolicLink()) throw new Error(`symlink is not allowed in source: ${name}`);
    if (entry.isDirectory()) files.push(...filesUnder(root, name));
    else files.push(name);
  }
  return files.toSorted((a, b) => a.localeCompare(b, 'en'));
}

/** @param {ts.Expression} expression */
function isRequire(expression) {
  if (ts.isIdentifier(expression)) return expression.text === 'require';
  return (
    ts.isPropertyAccessExpression(expression) &&
    ts.isIdentifier(expression.expression) &&
    expression.expression.text === 'require'
  );
}

/** @param {ts.CallExpression} node */
function isImportCall(node) {
  return node.expression.kind === ts.SyntaxKind.ImportKeyword || isRequire(node.expression);
}

/** @param {string} text @param {string} filename @param {(message: string) => void} report */
export function imports(text, filename, report) {
  const source = ts.createSourceFile(filename, text, ts.ScriptTarget.Latest, true);
  const parsed = ts.transpileModule(text, {
    compilerOptions: {},
    reportDiagnostics: true,
    fileName: filename.replace(/\.d\.ts$/, '.ts'),
  });
  for (const diagnostic of parsed.diagnostics ?? [])
    report(`parse: ${filename}: ${ts.flattenDiagnosticMessageText(diagnostic.messageText, ' ')}`);
  /** @type {string[]} */
  const result = [];
  /** @param {ts.Node | undefined} node */
  function add(node) {
    if (node && ts.isStringLiteralLike(node)) result.push(node.text);
    else report(`import: ${filename}: nonliteral module specifier`);
  }
  /** @param {ts.Node} node */
  function visit(node) {
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      if (node.moduleSpecifier) add(node.moduleSpecifier);
    } else if (
      ts.isImportEqualsDeclaration(node) &&
      ts.isExternalModuleReference(node.moduleReference)
    ) {
      add(node.moduleReference.expression);
    } else if (ts.isImportTypeNode(node)) {
      add(ts.isLiteralTypeNode(node.argument) ? node.argument.literal : undefined);
    } else if (ts.isCallExpression(node)) {
      if (isImportCall(node)) add(node.arguments[0]);
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
  return result;
}

/** @param {string} from @param {string} specifier */
export function localTarget(from, specifier) {
  if (!specifier.startsWith('.')) return null;
  const target = path.posix.normalize(path.posix.join(path.posix.dirname(from), specifier));
  // Sources import each other without an extension; the `.js` spelling stays accepted.
  return `${target.replace(/\.(?:mjs|cjs|js)$/, '')}.ts`;
}

/** @param {Map<string, string[]>} graph @param {(message: string) => void} report */
export function cycles(graph, report) {
  /** @type {Set<string>} */
  const active = new Set();
  /** @type {Set<string>} */
  const done = new Set();
  /** @param {string} file @param {string[]} chain */
  function visit(file, chain) {
    if (active.has(file)) {
      report(`cycle: ${[...chain.slice(chain.indexOf(file)), file].join(' -> ')}`);
      return;
    }
    if (done.has(file)) return;
    active.add(file);
    for (const target of graph.get(file) ?? [])
      if (graph.has(target)) visit(target, [...chain, file]);
    active.delete(file);
    done.add(file);
  }
  for (const file of graph.keys()) visit(file, []);
}
