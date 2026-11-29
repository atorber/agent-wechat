/**
 * Guardrail: every route DAEMON_ROUTES declares must exist verbatim in the
 * repository's daemon API contract. A daemon API change breaks this test first.
 */

import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

import { DAEMON_ROUTES } from '../src/daemon/client.ts';

const OPENAPI_PATH = fileURLToPath(new URL('../../../interfaces/http/openapi.json', import.meta.url));

test('daemon client routes match interfaces/http/openapi.json', async () => {
  const contract = JSON.parse(await readFile(OPENAPI_PATH, 'utf8')) as {
    paths: Record<string, Record<string, unknown>>;
  };
  assert.ok(Object.keys(contract.paths).length > 50, 'openapi.json looks empty');
  for (const route of DAEMON_ROUTES) {
    const operations = contract.paths[route.path];
    assert.ok(operations !== undefined, `route missing from contract: ${route.path}`);
    assert.ok(
      operations[route.method.toLowerCase()] !== undefined,
      `${route.method} ${route.path} missing from contract`,
    );
  }
});
