'use strict';

const { execFileSync } = require('node:child_process');
const { copyFileSync, mkdirSync, renameSync } = require('node:fs');
const path = require('node:path');

const output = execFileSync('cargo', [
  'build', '--locked', '--profile', `node-${process.argv[2] ?? 'release'}`,
  '-p', 'ft8rs-node', '--message-format=json-render-diagnostics',
], { cwd: __dirname, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
const lib = output.trim().split('\n').map(line => JSON.parse(line))
  .find(item => item.reason === 'compiler-artifact' && item.target.name === 'ft8rs_node')
  ?.filenames.find(name => /\.(dylib|so|dll)$/.test(name));
if (!lib) throw new Error('Cargo did not produce the ft8rs-node shared library');
const dir = path.join(__dirname, 'prebuilds', `${process.platform}-${process.arch}`);
mkdirSync(dir, { recursive: true });
// Replace the inode so macOS never reuses a cached signature from a prior build.
const staged = path.join(dir, `ft8rs-${process.pid}.node`);
copyFileSync(lib, staged);
renameSync(staged, path.join(dir, 'ft8rs.node'));
