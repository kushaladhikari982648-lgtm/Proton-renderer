#!/usr/bin/env node
// Dependency-free bundler for the Proton web renderer.
//
// The renderer is plain ES modules with no npm dependencies, so a full bundler
// is overkill: this walks the import graph, rewrites `import`/`export` into a
// tiny module registry and inlines everything (plus the CSS) into one HTML file
// that runs from file:// by double-clicking.
//
//   node tools/bundle.mjs                     # -> dist/proton-renderer.html
//   node tools/bundle.mjs --build nightly-42  # embeds a build id shown in the HUD

import { mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve, posix } from 'node:path';
import { fileURLToPath } from 'node:url';

export const WEB_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ENTRY = 'src/app/main.js';

// Factory functions (not shared literals) so recursion cannot clobber lastIndex.
const importPattern = () => /\bimport\s+([^;]*?)\s+from\s*['"]([^'"]+)['"]\s*;?/g;
const dynamicPattern = () => /\bimport\s*\(\s*['"]([^'"]+)['"]\s*\)/g;

/** Split a declarator list on top-level commas (ignores commas in values). */
function splitTopLevel(source) {
  const parts = [];
  let depth = 0;
  let quote = null;
  let start = 0;
  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    if (quote) {
      if (ch === '\\') i++;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') { quote = ch; continue; }
    if (ch === '(' || ch === '[' || ch === '{') depth++;
    else if (ch === ')' || ch === ']' || ch === '}') depth--;
    else if (ch === ',' && depth === 0) {
      parts.push(source.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(source.slice(start));
  return parts;
}

/** Find the `;` that terminates a declaration, skipping strings and brackets. */
function findStatementEnd(source, from) {
  let depth = 0;
  let quote = null;
  for (let i = from; i < source.length; i++) {
    const ch = source[i];
    if (quote) {
      if (ch === '\\') i++;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') { quote = ch; continue; }
    if (ch === '(' || ch === '[' || ch === '{') depth++;
    else if (ch === ')' || ch === ']' || ch === '}') depth--;
    else if (ch === ';' && depth === 0) return i;
  }
  return source.length;
}

function moduleId(root, absPath) {
  return relative(root, absPath).split('\\').join('/');
}

function resolveSpecifier(root, importerAbs, specifier) {
  if (!specifier.startsWith('.')) {
    throw new Error(`${moduleId(root, importerAbs)}: non-relative import "${specifier}" cannot be bundled`);
  }
  const abs = resolve(dirname(importerAbs), specifier);
  if (!statSync(abs, { throwIfNoEntry: false })) {
    throw new Error(`${moduleId(root, importerAbs)}: cannot resolve "${specifier}"`);
  }
  return moduleId(root, abs);
}

function namedListToObject(list) {
  // `{ a, b as c }` -> `{ a, b: c }`
  return list
    .split(',')
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((entry) => {
      const parts = entry.split(/\s+as\s+/);
      return parts.length === 2 ? `${parts[0].trim()}: ${parts[1].trim()}` : entry;
    })
    .join(', ');
}

/** Rewrite one module into a factory body plus its exported names. */
export function transformModule(source, importerId, root, absPath) {
  const exports = new Set();
  let code = source;

  // Named imports.
  const localImports = importPattern();
  void localImports;
  code = code.replace(importPattern(), (match, clause, specifier) => {
    const id = resolveSpecifier(root, absPath, specifier);
    const trimmed = clause.trim();
    if (trimmed.startsWith('*')) {
      const name = trimmed.replace(/^\*\s*as\s*/, '').trim();
      return `const ${name} = __require(${JSON.stringify(id)});`;
    }
    if (trimmed.startsWith('{')) {
      const inner = trimmed.replace(/^\{/, '').replace(/\}$/, '');
      if (!inner.trim()) return `__require(${JSON.stringify(id)});`;
      return `const { ${namedListToObject(inner)} } = __require(${JSON.stringify(id)});`;
    }
    throw new Error(`${importerId}: default imports are not supported (${match.trim()})`);
  });

  // Dynamic imports -> synchronous registry lookups wrapped in a promise.
  code = code.replace(dynamicPattern(), (match, specifier) => {
    const id = resolveSpecifier(root, absPath, specifier);
    return `Promise.resolve(__require(${JSON.stringify(id)}))`;
  });

  // export function / async function / class
  code = code.replace(/\bexport\s+(async\s+)?(function\*?|class)\s+([A-Za-z_$][\w$]*)/g,
    (match, isAsync, kind, name) => {
      exports.add(name);
      return `${isAsync ?? ''}${kind} ${name}`;
    });

  // export const / let / var (one or more declarators)
  code = code.replace(/\bexport\s+(const|let|var)\s+/g, (match, kind, offset) => {
    const start = offset + match.length;
    const end = findStatementEnd(code, start);
    const declaration = code.slice(start, end);
    for (const part of splitTopLevel(declaration)) {
      const name = part.trim().match(/^([A-Za-z_$][\w$]*)/);
      if (name) exports.add(name[1]);
    }
    return `${kind} `;
  });

  // export { a, b as c };
  code = code.replace(/\bexport\s*\{([^}]*)\}\s*;?/g, (match, inner) => {
    for (const entry of inner.split(',')) {
      const trimmed = entry.trim();
      if (!trimmed) continue;
      const parts = trimmed.split(/\s+as\s+/);
      exports.add(parts[parts.length - 1].trim());
    }
    return '';
  });

  if (/^\s*(import|export)\b/m.test(code)) {
    throw new Error(`${importerId}: leftover module syntax after transform`);
  }
  return { code, exports: [...exports] };
}

/** Walk the import graph and produce one self-contained script. */
export function bundleProject({ root = WEB_ROOT, entry = ENTRY } = {}) {
  const modules = [];
  const seen = new Set();

  const visit = (id) => {
    if (seen.has(id)) return;
    seen.add(id);
    const absPath = join(root, id);
    const source = readFileSync(absPath, 'utf8');
    // Depth-first: dependencies are emitted before the modules that use them.
    for (const match of source.matchAll(importPattern())) {
      visit(resolveSpecifier(root, absPath, match[2]));
    }
    for (const match of source.matchAll(dynamicPattern())) {
      visit(resolveSpecifier(root, absPath, match[1]));
    }
    const { code, exports } = transformModule(source, id, root, absPath);
    modules.push({ id, code, exports });
  };
  visit(entry);

  const body = modules
    .map((mod) => `__define(${JSON.stringify(mod.id)}, function (__require) {\n${mod.code}\nreturn { ${mod.exports.join(', ')} };\n});`)
    .join('\n\n');

  const runtime = `"use strict";
var __registry = Object.create(null);
var __cache = Object.create(null);
function __define(id, factory) { __registry[id] = factory; }
function __require(id) {
  if (id in __cache) return __cache[id];
  var factory = __registry[id];
  if (!factory) throw new Error('proton bundle: missing module ' + id);
  var exports = factory(__require);
  __cache[id] = exports;
  return exports;
}`;

  const code = `(function () {\n${runtime}\n\n${body}\n\n__require(${JSON.stringify(entry)});\n})();`;

  return { code, modules: modules.map((m) => m.id), entry };
}

/** Inline the bundle and stylesheet into a single HTML document. */
export function bundleHtml({ root = WEB_ROOT, buildId = 'dev' } = {}) {
  const { code, modules } = bundleProject({ root });
  const html = readFileSync(join(root, 'index.html'), 'utf8');
  const css = readFileSync(join(root, 'styles.css'), 'utf8');

  const withCss = html.replace(
    /<link\s+rel="stylesheet"[^>]*>/,
    `<style>\n${css}\n</style>`,
  );
  if (withCss === html) throw new Error('index.html: stylesheet link not found');

  const scriptTag = /<script\s+type="module"\s+src="[^"]+"><\/script>/;
  if (!scriptTag.test(withCss)) throw new Error('index.html: module script tag not found');

  const boot = `<script>globalThis.PROTON_BUILD = ${JSON.stringify(buildId)};\n${code}</script>`;
  const output = withCss.replace(scriptTag, () => boot);
  return { html: output, modules, bytes: output.length };
}

function parseArgs(argv) {
  const args = { out: null, build: null };
  for (let i = 2; i < argv.length; i++) {
    if (argv[i] === '--out') { args.out = resolve(argv[++i]); }
    else if (argv[i] === '--build') { args.build = argv[++i]; }
  }
  return args;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = parseArgs(process.argv);
  const buildId = args.build ?? process.env.PROTON_BUILD ?? 'dev';
  const { html, modules, bytes } = bundleHtml({ buildId });
  const out = args.out ?? join(WEB_ROOT, 'dist', 'proton-renderer.html');
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, html);
  console.log(`bundled ${modules.length} modules into ${out}`);
  console.log(`  build:  ${buildId}`);
  console.log(`  size:   ${(bytes / 1024).toFixed(1)} KiB`);
  void posix;
}
