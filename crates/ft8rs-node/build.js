'use strict';

const { execFileSync } = require('node:child_process');
const { copyFileSync, mkdirSync } = require('node:fs');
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
copyFileSync(lib, path.join(dir, 'ft8rs.node'));
