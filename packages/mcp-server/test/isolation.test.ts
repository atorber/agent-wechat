/**
 * Decoupling guardrails: no monorepo/host dependencies, imports stay inside
 * the package, no host-specific environment probing, and the hardcoded CLI
 * version matches package.json.
 */

import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';

const PACKAGE_ROOT = fileURLToPath(new URL('..', import.meta.url));

async function listSourceFiles(): Promise<string[]> {
  const files: string[] = [];
  for (const dir of ['src', 'test']) {
    const entries = await readdir(`${PACKAGE_ROOT}${dir}`, { recursive: true });
    for (const entry of entries) {
      if (entry.endsWith('.ts')) files.push(`${dir}/${entry}`);
    }
  }
  return files;
}

test('dependencies contain no monorepo or host packages', async () => {
  const pkg = JSON.parse(await readFile(`${PACKAGE_ROOT}package.json`, 'utf8')) as {
    dependencies?: Record<string, string>;
    devDependencies?: Record<string, string>;
  };
  for (const group of [pkg.dependencies ?? {}, pkg.devDependencies ?? {}]) {
    for (const name of Object.keys(group)) {
      assert.ok(!name.startsWith('@agent-wechat/'), `forbidden dependency: ${name}`);
      assert.ok(!name.startsWith('@deepseek-ai/'), `forbidden dependency: ${name}`);
    }
  }
});

test('imports stay inside the package and use declared or builtin modules', async () => {
  const pkg = JSON.parse(await readFile(`${PACKAGE_ROOT}package.json`, 'utf8')) as {
    dependencies?: Record<string, string>;
    devDependencies?: Record<string, string>;
  };
  // Declared names are used verbatim ('@scope/name' or 'name'); only the
  // import specifier gets reduced to its package root for comparison.
  const allowedPackages = new Set(
    Object.keys({ ...(pkg.dependencies ?? {}), ...(pkg.devDependencies ?? {}) }),
  );
  const packageRoot = (spec: string): string =>
    spec.startsWith('@')
      ? spec.split('/').slice(0, 2).join('/') ?? spec
      : spec.split('/')[0] ?? spec;
  for (const file of await listSourceFiles()) {
    const text = await readFile(`${PACKAGE_ROOT}${file}`, 'utf8');
    const specifiers = [...text.matchAll(/(?:\bfrom\s*|\bimport\s*\(\s*|\bimport\s+)['"]([^'"]+)['"]/g)].map(
      (match) => match[1] ?? '',
    );
    for (const spec of specifiers) {
      if (spec.startsWith('node:')) continue;
      if (spec.startsWith('.')) {
        const resolved = new URL(spec, pathToFileURL(`${PACKAGE_ROOT}${file}`));
        assert.ok(
          resolved.pathname.startsWith(pathToFileURL(PACKAGE_ROOT).pathname),
          `${file} imports outside the package: ${spec}`,
        );
        continue;
      }
      const root = packageRoot(spec);
      assert.ok(allowedPackages.has(root), `${file} imports undeclared package: ${spec}`);
    }
  }
});

test('source never probes host-specific environments', async () => {
  for (const file of await listSourceFiles()) {
    if (file.startsWith('test/isolation.test.ts')) continue;
    const text = await readFile(`${PACKAGE_ROOT}${file}`, 'utf8');
    assert.ok(!/DSH_[A-Z_]/.test(text), `${file} references DSH_* environment`);
    assert.ok(!/CLAUDE[A-Z_]*_/.test(text), `${file} references CLAUDE_* environment`);
  }
});

test('cli VERSION matches package.json', async () => {
  const pkg = JSON.parse(await readFile(`${PACKAGE_ROOT}package.json`, 'utf8')) as { version: string };
  const resolveSource = await readFile(`${PACKAGE_ROOT}src/config/resolve.ts`, 'utf8');
  const match = /export const VERSION = '([^']+)'/.exec(resolveSource);
  assert.ok(match !== null, 'VERSION constant missing in src/config/resolve.ts');
  assert.equal(match[1], pkg.version);
  const cli = await readFile(`${PACKAGE_ROOT}src/cli.ts`, 'utf8');
  assert.ok(cli.includes("from './config/resolve.ts'"), 'cli must take VERSION from config/resolve.ts');
});
