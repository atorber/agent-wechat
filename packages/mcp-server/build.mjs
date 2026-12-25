import { build } from 'esbuild';
import { chmod } from 'node:fs/promises';

await build({
  entryPoints: ['src/cli.ts'],
  outfile: 'dist/cli.js',
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node20',
  // Runtime dependencies stay external; the published package ships dist/cli.js
  // plus its declared dependencies (isolation.test.ts enforces the dep list).
  packages: 'external',
  sourcemap: false,
  legalComments: 'none',
});
await chmod('dist/cli.js', 0o755);
