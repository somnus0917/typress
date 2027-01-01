#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';

const args = new Set(process.argv.slice(2));
const buildAdmin = args.size === 0 || args.has('--admin') || args.has('--all');
const buildCm6 = args.has('--cm6') || args.has('--all');

function runEsbuild(esbuildArgs) {
  const localProbe = spawnSync('which', ['esbuild'], { encoding: 'utf8' });
  const hasLocal = localProbe.status === 0 && localProbe.stdout.trim().length > 0;
  const cmd = hasLocal ? 'esbuild' : 'npx';
  const fullArgs = hasLocal ? esbuildArgs : ['--yes', 'esbuild', ...esbuildArgs];

  console.log(`> ${cmd} ${fullArgs.join(' ')}`);
  const res = spawnSync(cmd, fullArgs, { stdio: 'inherit' });
  if (res.status !== 0) {
    process.exit(res.status ?? 1);
  }
}

if (buildAdmin) {
  runEsbuild([
    'frontend/admin/main.js',
    '--bundle',
    '--format=esm',
    '--target=es2022',
    '--minify',
    '--outfile=static/admin/admin.js',
  ]);
}

if (buildCm6) {
  const nodeModulesPath = resolve('node_modules/@codemirror');
  if (!existsSync(nodeModulesPath)) {
    console.error(
      'Cannot rebuild cm6-typst.js: @codemirror/* packages are not installed in node_modules.'
    );
    process.exit(1);
  }
  runEsbuild([
    'scripts/cm6-typst-entry.mjs',
    '--bundle',
    '--format=esm',
    '--target=es2022',
    '--minify',
    '--outfile=static/admin/vendor/cm6-typst.js',
  ]);
}
