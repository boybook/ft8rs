'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const pkg = require('../package.json');
const root = path.resolve(__dirname, '..');
const targets = ['linux-x64', 'linux-arm64', 'darwin-x64', 'darwin-arm64', 'win32-x64'];

assert.equal(pkg.name, '@boybook/ft8rs-node');
assert.equal(pkg.repository.url, 'git+https://github.com/boybook/ft8rs.git');
assert.equal(pkg.publishConfig.access, 'public');
assert.match(pkg.version, /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/, 'expected a stable version');
if (process.env.GITHUB_REF_TYPE === 'tag') {
  assert.equal(process.env.GITHUB_REF_NAME, `node-v${pkg.version}`, 'tag and npm version differ');
}

if (process.argv.includes('--pack')) {
  for (const target of targets) {
    const file = path.join(root, 'prebuilds', target, 'ft8rs.node');
    const stat = fs.lstatSync(file, { throwIfNoEntry: false });
    assert.ok(stat?.isFile() && stat.size > 0, `missing or empty prebuild: ${target}`);
  }
  assert.deepEqual(fs.readdirSync(path.join(root, 'prebuilds')).sort(), targets.sort());
  for (const file of ['LICENSE', 'NOTICE']) {
    fs.copyFileSync(path.join(root, '../..', file), path.join(root, file));
  }
}

if (process.argv[2] === '--installed') {
  const installed = path.resolve(process.argv[3], 'node_modules', pkg.name);
  const manifest = require(path.join(installed, 'package.json'));
  assert.equal(manifest.name, pkg.name);
  assert.equal(manifest.version, pkg.version);
  for (const file of ['index.js', 'index.d.ts', 'LICENSE', 'NOTICE',
    ...targets.map(target => `prebuilds/${target}/ft8rs.node`)]) {
    assert.ok(fs.readFileSync(path.join(installed, file)).equals(fs.readFileSync(path.join(root, file))), file);
  }
  const { DecoderPool } = require(installed);
  const pool = new DecoderPool();
  pool.decode(new Float32Array(180000), { sessionId: 'smoke', slotUtcSeconds: 0 })
    .then(result => assert.deepEqual(result.newMessages, []))
    .finally(() => pool.close());
}
