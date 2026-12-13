'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { DecoderPool } = require('..');

// Fixed wsjtx-lib 2.2.1 vectors. Continuous-phase FSK at 12 kHz avoids a
// second native dependency and exercises the actual decoder, not display text.
function audio(tones) {
  assert.equal(tones.length, 79);
  const pcm = new Float32Array(180000);
  let phase = 0;
  let index = 6000;
  for (const tone of tones) {
    const step = 2 * Math.PI * (1000 + Number(tone) * 6.25) / 12000;
    for (let i = 0; i < 1920; i++) {
      pcm[index++] = 0.3 * Math.sin(phase);
      phase += step;
    }
  }
  return pcm;
}

const literal = audio('3140652035570121005703474017461421363140652722004133322523676172525622323140652');
const fox = audio('3140652035570121015031015164533303543140652445175712372716307703356261223140652');
const report = audio('3140652020053020001651462517466536323140652500030317312176272250051212613140652');
const final = audio('3140652344700000315251114461331111623140652566106306644061234711264047613140652');

function receiver(t, profile) {
  const pool = new DecoderPool();
  t.after(() => pool.close());
  return async (pcm, time, extra = {}, stage = 50) => {
    const session = pool.beginDecodeSession({ sessionId: `rx-${time}`, slotUtcSeconds: 1800000000 + time,
      streamId: 'first', profile, ...extra });
    try {
      const rows = [];
      const result = await session.decodeStage(pcm, stage, m => rows.push(m.text));
      assert.deepEqual(result.newMessages.map(m => m.text), rows);
      return rows;
    } finally { session.endDecodeSession(); }
  };
}

for (const profile of ['wsjtx', 'wsjtx-plus', 'jtdx', 'hybrid']) {
  test(`${profile}: only completed same-stream slots seed Fox hashes across TX`, async t => {
    const rx = receiver(t, profile);
    assert.deepEqual(await rx(literal, 0), ['N1AAA K2BBB -12']);
    assert.deepEqual(await rx(fox, 30), ['N1AAA RR73; W3CCC <K2BBB> -12']);
    assert.deepEqual(await rx(fox, 60, { streamId: 'retuned' }), ['N1AAA RR73; W3CCC <...> -12']);
  });
}

test('partial stages and replayed slots cannot seed a new receiver', async t => {
  const rx = receiver(t, 'wsjtx-plus');
  await rx(literal, 0, {}, 41);
  assert.deepEqual(await rx(fox, 30), ['N1AAA RR73; W3CCC <...> -12']);
  await rx(literal, 60);
  assert.deepEqual(await rx(fox, 60), ['N1AAA RR73; W3CCC <...> -12']);
});

test('operator hints resolve real hash22 and hash12 fields without AP or a previous slot', async t => {
  const rx = receiver(t, 'hybrid');
  const hints = { hashCalls: ['N1AAA', 'w3ccc', 'k2bbb/13'] };
  assert.deepEqual(await rx(report, 0, hints), ['W3CCC <K2BBB/13> +03']);
  assert.deepEqual(await rx(final, 30, { ...hints, streamId: 'other' }), ['<W3CCC> K2BBB/13 RR73']);
  assert.deepEqual(await rx(final, 45, { streamId: 'other' }), ['<...> K2BBB/13 RR73']);
});

test('DX keeps its target while resolving the hashed recipient', async t => {
  const rx = receiver(t, 'dx');
  assert.deepEqual(await rx(final, 0, { dxCall: 'K2BBB/13', hashCalls: ['W3CCC'] }), ['<W3CCC> K2BBB/13 RR73']);
});
