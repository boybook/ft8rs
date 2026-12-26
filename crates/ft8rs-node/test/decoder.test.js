'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { DecoderPool } = require('..');

const fixture = path.resolve(__dirname, '../../ft8rs-core/tests/ft8/210703_133430');
const wav = fs.readFileSync(`${fixture}.wav`);
const offset = wav.indexOf('data') + 8;
const pcm = Float32Array.from({ length: 180000 }, (_, i) => wav.readInt16LE(offset + 2 * i) / 32768);
const reference = fs.readFileSync(`${fixture}.csv`, 'utf8').trim().split(/\r?\n/).slice(1)
  .map(row => row.split(','));
const expected = reference.map(row => row[4]).sort();
const expectedJtdx = reference.filter(row => row[5].split('|').includes('J')).map(row => row[4]).sort();
const options = { sessionId: 'a', slotUtcSeconds: Date.UTC(2021, 6, 3, 13, 34, 30) / 1000 };
const lengths = { 41: 141600, 47: 162000, 50: 176400 };

for (const profile of ['wsjtx', 'wsjtx-plus', 'jtdx', 'hybrid', 'dx']) {
  test(`${profile} cancellation suppresses further callbacks and drains before reuse`, async () => {
    const pool = new DecoderPool();
    const s = pool.beginDecodeSession({ ...options, profile, ...(profile === 'dx' && { dxCall: 'F5RXL' }) });
    let rows = 0;
    await assert.rejects(s.decodeStage(pcm, 50, () => {
      rows++;
      s.cancel();
      s.cancel();
      assert.throws(() => pool.close(), /active/);
    }), { code: 'FT8RS_CANCELLED' });
    assert.equal(rows, 1);
    await assert.rejects(s.decodeStage(pcm, 50), /ended/);
    assert.deepEqual((await pool.decode(new Float32Array(180000), options)).newMessages, []);
    pool.close();
  });
}

test('timeout and cancellation affect only the reserved lane', async () => {
  const pool = new DecoderPool({ threads: 2 });
  const idle = pool.beginDecodeSession(options);
  idle.cancel();
  await assert.rejects(idle.decodeStage(pcm, 41), /ended/);
  const slow = pool.decode(pcm, { ...options, profile: 'hybrid', stageTimeoutMs: 10 });
  const other = pool.decode(pcm, { ...options, sessionId: 'b' });
  await assert.rejects(slow, { code: 'FT8RS_TIMEOUT' });
  assert.deepEqual((await other).newMessages.map(row => row.text).sort(), expected);
  pool.close();
});

test('pool and session management is synchronous; DSP methods always return promises', async () => {
  assert.throws(() => new DecoderPool({ threads: 1.5 }), /threads/);
  const pool = new DecoderPool();
  assert.throws(() => pool.beginDecodeSession({ ...options, decodeDepth: 4 }), /decodeDepth/);
  assert.throws(() => pool.beginDecodeSession({ ...options, profile: 'ft4' }), /profile/);
  assert.throws(() => pool.beginDecodeSession({ ...options, streamId: '' }), /streamId/);
  assert.throws(() => pool.beginDecodeSession({ ...options, slotUtcSeconds: 123 }), /UTC/);
  const s = pool.beginDecodeSession(options);
  assert.equal(s.isStageDuplicate(41), false);
  assert.throws(() => pool.beginDecodeSession(options), /already active/);
  assert.throws(() => pool.close(), /active/);
  await assert.rejects(s.decodeStage(pcm, 49), /stage/);
  await assert.rejects(s.decodeStage(new Int16Array(12), 41), /Float32Array/);
  const job = s.decodeStage(new Float32Array(141600), 41);
  assert.ok(job instanceof Promise);
  assert.throws(() => s.endDecodeSession(), /in progress/);
  await assert.rejects(s.decodeStage(pcm, 47), /in progress/);
  await job;
  assert.equal(s.isStageDuplicate(41), true);
  const duplicate = s.decodeStage(pcm, 41);
  assert.ok(duplicate instanceof Promise);
  assert.equal((await duplicate).skipped, true);
  await s.decodeStage(new Float32Array(162000), 47);
  await assert.rejects(s.decodeStage(pcm, 41), /monotonic/);
  assert.equal(s.endDecodeSession(), undefined);
  await assert.rejects(s.decodeStage(pcm, 50), /ended/);
  assert.equal(pool.close(), undefined);
  pool.close();
  await assert.rejects(pool.decode(pcm, options), /closed/);
});

test('profile configuration rejects invalid options without reserving a lane', () => {
  const pool = new DecoderPool();
  for (const [settings, pattern] of [
    [{ profile: 'dx' }, /dxCall/],
    [{ profile: 'dx', dxCall: '  ' }, /dxCall/],
    [{ profile: 'dx', dxCall: '<...>' }, /dxCall/],
    [{ hashCalls: ['<...>'] }, /hashCalls/],
    [{ hashCalls: Array(129).fill('K1ABC') }, /hashCalls/],
    [{ profile: 'dx', dxCall: 'F5RXL', myCall: 'f5rxl' }, /myCall/],
    [{ profile: 'dx', dxCall: 'F5RXL', dxGrid: 'ZZ11' }, /dxGrid/],
    [{ profile: 'dx', dxCall: 'F5RXL', frequency: NaN }, /frequency/],
    [{ profile: 'hybrid', jtdxThreads: 25 }, /jtdxThreads/],
    [{ profile: 'hybrid', agc: true }, /agc/],
    [{ profile: 'jtdx', hybridExperiment: true }, /hybridExperiment/],
    [{ profile: 'hybrid', hybridSic: 1 }, /hybridSic/],
    [{ profile: 'wsjtx', swl: true }, /swl/],
  ]) assert.throws(() => pool.beginDecodeSession({ ...options, ...settings }), pattern);
  pool.close();
});

test('consecutive completed slots may opt into same-stream history', async () => {
  const pool = new DecoderPool();
  const audio = new Float32Array(180000);
  for (let i = 0; i < 3; i++) {
    const result = await pool.decode(audio, {
      ...options, streamId: i === 2 ? 'other' : 'receiver', slotUtcSeconds: options.slotUtcSeconds + 15 * i,
    });
    assert.deepEqual(result.newMessages, []);
  }
  pool.close();
});

async function staged(profile, decodeDepth, stages, settings = {}, target = expected) {
  const pool = new DecoderPool();
  const s = pool.beginDecodeSession({ ...options, profile, decodeDepth, ...settings });
  const messages = [];
  try {
    for (const stage of stages) {
      const rows = [];
      const result = await s.decodeStage(pcm.subarray(0, lengths[stage]), stage, row => rows.push(row));
      assert.deepEqual(rows, result.newMessages);
      assert.equal(result.stage, stage);
      assert.equal(result.skipped, false);
      assert.ok(result.processingTimeMs >= 0);
      if (stage === 41) assert.equal(rows.length > 0, decodeDepth > 1 && !['jtdx', 'dx'].includes(profile));
      if (stage === 47) assert.equal(rows.length, 0);
      for (const row of rows) {
        assert.ok(row.provenance && [row.deltaTime, row.deltaFrequency, row.snr].every(Number.isFinite));
        messages.push(row.text);
      }
    }
    assert.equal(new Set(messages).size, messages.length);
    assert.ok(messages.length > 0);
    if (decodeDepth === 3) assert.deepEqual(messages.sort(), target);
  } finally {
    s.endDecodeSession();
    pool.close();
  }
}

test('Hybrid streams Plus early, merges the three N50 paths without duplicates', () =>
  staged('hybrid', 3, [41, 47, 50]));
test('Hybrid final-only with experimental branch retains the reference rows', () =>
  staged('hybrid', 3, [50], { hybridExperiment: true, hybridSic: false }));
test('JTDX only publishes at N50 and matches its own reference set', () =>
  staged('jtdx', 3, [41, 47, 50], { jtdxThreads: 1 }, expectedJtdx));
test('DX normalizes target and grid, ignores unrelated stations, and only publishes at N50', () =>
  staged('dx', 3, [41, 47, 50], { dxCall: ' f5rxl ', dxGrid: 'in94', frequency: 1197 }, ['CQ F5RXL IN94']));

test('DX recovers the weak UA3QNA exchange over three consecutive slots', async () => {
  const pool = new DecoderPool();
  const data = fs.readFileSync(path.join(path.dirname(fixture), 'dx_synth_ua3qna.wav'));
  const first = data.indexOf('data') + 8;
  const utc = Date.UTC(2023, 1, 8, 14, 6, 30) / 1000;
  try {
    for (let i = 0; i < 3; i++) {
      const window = Float32Array.from({ length: 180000 }, (_, j) =>
        data.readInt16LE(first + 2 * (i * 180000 + j)) / 32768);
      const result = await pool.decode(window, {
        profile: 'dx', myCall: 'F1MLZ', dxCall: 'UA3QNA', streamId: 'rx',
        sessionId: `slot-${i}`, slotUtcSeconds: utc + 15 * i,
      });
      for (const row of result.newMessages) assert.match(row.text, /\bUA3QNA\b/);
      if (i === 2) assert.ok(result.newMessages.some(row => row.text === 'F1MLZ UA3QNA -04'));
    }
  } finally {
    pool.close();
  }
});

for (const profile of ['wsjtx', 'wsjtx-plus']) {
  for (const depth of [1, 2, 3]) {
    test(`${profile} balanced depth ${depth}`, () => staged(profile, depth, [41, 47, 50]));
  }
  test(`${profile} lightweight initializes N47`, () => staged(profile, 3, [41, 50]));
  test(`${profile} final-only initializes N41 and N47`, () => staged(profile, 3, [50]));
}

test('concurrent lanes leave the event loop and libuv pool free, snapshot PCM, and drain callbacks', async () => {
  const pool = new DecoderPool({ threads: 2 });
  const copy = pcm.slice();
  const delivered = [];
  let ticks = 0;
  const timer = setInterval(() => ticks++, 10);
  const first = pool.decode(copy, options, row => delivered.push(row.text));
  const second = pool.decode(new Float32Array(180000), { ...options, sessionId: 'b' });
  assert.ok(first instanceof Promise);
  copy.fill(0);
  await assert.rejects(pool.decode(pcm, { ...options, sessionId: 'c' }), /busy/);
  let done = false;
  const completed = first.then(result => { done = true; return result; });
  try {
    const [, silent] = await Promise.all([fs.promises.readFile(__filename), second]);
    assert.deepEqual(silent.newMessages, []);
    assert.equal(done, false);
    const result = await completed;
    assert.ok(ticks > 0);
    assert.deepEqual(delivered, result.newMessages.map(row => row.text));
    assert.deepEqual(delivered.sort(), expected);
  } finally {
    clearInterval(timer);
    await Promise.allSettled([first, second]);
    pool.close();
  }
});

test('rejected jobs and throwing callbacks release the lane after draining', async () => {
  const pool = new DecoderPool();
  await assert.rejects(pool.decode(Float32Array.of(NaN), options), /finite/);
  const s = pool.beginDecodeSession(options);
  await s.decodeStage(new Float32Array(141600), 41);
  await assert.rejects(s.decodeStage(new Float32Array(200), 47), /decreasing/);
  let calls = 0;
  await assert.rejects(pool.decode(pcm, { ...options, decodeDepth: 1 }, () => {
    calls++;
    throw new Error('sink failed');
  }), /sink failed/);
  assert.equal(calls, 1);
  assert.deepEqual((await pool.decode(new Float32Array(180000), options)).newMessages, []);
  pool.close();
});

test('Hybrid returns final session-scoped evidence without replay or synthetic measurements', async t => {
  const pool = new DecoderPool();
  t.after(() => pool.close());
  for (const seconds of [0, 15]) {
    const session = pool.beginDecodeSession({
      ...options, sessionId: String(seconds), slotUtcSeconds: options.slotUtcSeconds + seconds,
      profile: 'hybrid', streamId: 'same-band',
    });
    try {
      const early = await session.decodeStage(pcm.subarray(0, lengths[41]), 41);
      assert.ok(early.newMessages.length > 0);
      assert.equal(early.confidenceUpdates, undefined);
      const final = await session.decodeStage(pcm.subarray(0, lengths[50]), 50);
      const rows = [...early.newMessages, ...final.newMessages];
      assert.deepEqual(rows.map(m => m.messageId), rows.map((_, i) => i));
      const updates = final.confidenceUpdates;
      assert.ok(updates.some(u => u.messageId < early.newMessages.length));
      assert.equal(new Set(updates.map(u => u.messageId)).size, updates.length);
      assert.ok(updates.some(u => u.evidence.some(e => Number.isFinite(e.quality))));
      assert.ok(updates.some(u => u.evidence.some(e => e.fecMethod && e.apBitCount === 0)));
      for (const update of updates) {
        for (const e of update.evidence.filter(item => item.fecMethod)) {
          assert.match(e.payloadBits, /^[01]{77}$/);
          assert.equal(e.fecMethod, e.dmin === undefined ? 'bp' : 'osd');
          assert.ok(Number.isInteger(e.hardErrors) && Number.isInteger(e.apBitCount));
        }
        const row = rows[update.messageId];
        assert.ok(update.evidence.some(e => e.deltaFrequency === row.deltaFrequency && e.deltaTime === row.deltaTime));
        assert.equal(typeof update.confidence, 'string');
      }
      for (const row of rows) {
        assert.equal(row.confidence, undefined);
        if (row.syncSource === 'wsjtx') assert.equal(row.quality, undefined);
        if (row.itone) assert.ok(row.itone.length === 79 && row.itone.some(Boolean));
        if (row.payloadBits) {
          assert.match(row.payloadBits, /^[01]{77}$/);
          assert.equal(row.i3, parseInt(row.payloadBits.slice(74), 2));
          assert.equal(row.n3, row.i3 === 0 ? parseInt(row.payloadBits.slice(71, 74), 2) : undefined);
        }
      }
    } finally {
      session.endDecodeSession();
    }
  }
});
