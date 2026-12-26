# @boybook/ft8rs-node

FT8 receive-only Node-API bindings maintained in [boybook/ft8rs](https://github.com/boybook/ft8rs),
a fork of [tallcode/ft8rs](https://github.com/tallcode/ft8rs). This is not an
official upstream npm package. See the bundled LICENSE and NOTICE.

```sh
npm install @boybook/ft8rs-node
```

Node.js 22 or newer. One public package contains native binaries for macOS
(arm64 and x64), Linux (glibc, arm64 and x64) and Windows (x64). No install
script, compiler or external callsign database is needed. CI-published versions
are tagged `node-v<package version>` in the fork.

## Building from source

From `crates/ft8rs-node` in a checkout, use stable Rust and Node.js. No npm
dependencies are needed to build or test.

```sh
npm run build:fast  # or npm run build for release
UV_THREADPOOL_SIZE=1 npm test
```

The build script writes `prebuilds/<platform>-<arch>/ft8rs.node` for the host.
Use `require('./')` locally. See [index.d.ts](index.d.ts) and the
[release guide](https://github.com/boybook/ft8rs/blob/main/crates/ft8rs-node/PUBLISHING.md).

```js
const { DecoderPool } = require('@boybook/ft8rs-node');
const pool = new DecoderPool({ threads: 1 });

async function receive(slotUtcSeconds, getWindow, publish) {
  const session = pool.beginDecodeSession({
    sessionId: String(slotUtcSeconds), slotUtcSeconds,
    profile: 'wsjtx-plus', decodeDepth: 3,
  });
  try {
    for (const [stage, ms] of [[41, 11800], [47, 13500], [50, 14700]]) {
      const pcm = await getWindow(ms); // from slot start, not just the tail
      const result = await session.decodeStage(pcm, stage, publish);
      console.log(stage, result.newMessages.length, result.processingTimeMs);
    }
  } finally {
    session.endDecodeSession();
  }
}
// Call pool.close() at shutdown after all sessions have ended.
```

## Threading contract

| API | Execution and result |
| --- | --- |
| `new DecoderPool({threads})` | Synchronous. Start 1 (default) to 16 dedicated Rust threads once per pool. |
| `pool.beginDecodeSession(options)` | Synchronous. Reserve an idle lane for a slot; throws if full or the ID is in use. |
| `session.isStageDuplicate(stage)` | Synchronous. Compare with the last completed stage. |
| `session.decodeStage(pcm, stage, onMessage?)` | Promise. Run DSP on the reserved lane. Repeated stages resolve with `skipped: true`. |
| `pool.decode(pcm, options, onMessage?)` | Promise. One-shot N50 with prerequisites and automatic session release. |
| `session.endDecodeSession()` | Synchronous. Release a lane; throws during a running stage. |
| `session.cancel()` | Synchronous, idempotent and terminal. Suppress pending callbacks and request cooperative cancellation. |
| `pool.close()` | Synchronous. Disconnect idle lanes without joining; throws if a session remains reserved. |

The caller supplies **12 kHz mono Float32Array**, finite values in [-1,1],
at most 180000 samples. Submission snapshots up to 720000 bytes synchronously;
sample validation, decoder setup, FFT, subtraction and decoding run on the
binding's threads, not libuv workers. No unbounded job queue or automatic retry.
Await a stage before submitting another on that session. The host owns timing.

`onMessage` runs on the JS event loop; keep it short and synchronous. Rows and
completion share a FIFO. `newMessages` contains those same rows, not a second
batch to publish. `processingTimeMs` measures native work, not host latency.
Invalid requests reject. A native failure or synchronous callback exception
rejects and ends the session after native work drains. Already delivered rows
are not retracted. Ending a session is idempotent and does not interrupt DSP.

## Profiles

| `profile` | N41 / N47 | N50 and controls |
| --- | --- | --- |
| `wsjtx` | Early / subtract | Classic WSJT-X, AP disabled |
| `wsjtx-plus` (default) | Early / subtract | Plus search and retries, AP disabled |
| `hybrid` | Plus early / subtract | Plus + JTDX with and without AGC, `hybridSic` (default true), `hybridExperiment` (default false), `swl` |
| `jtdx` | Empty results | JTDX, `swl` and `agc` (both default false) |
| `dx` | Empty results | Only messages involving `dxCall` (required); optional `myCall`, `dxGrid`, `frequency`. Uses its own SWL and context recovery. |

```js
// Each example uses the same pool sequentially; pcm is the cumulative slot.
async function compare(pcm, slotUtcSeconds, publish) {
  const base = { slotUtcSeconds, sessionId: String(slotUtcSeconds) };
  await pool.decode(pcm, { ...base, profile: 'hybrid' }, publish);
  await pool.decode(pcm, { ...base, profile: 'jtdx', agc: true }, publish);
  await pool.decode(pcm, {
    ...base, profile: 'dx', dxCall: 'UA3QNA', myCall: 'F1MLZ', frequency: 1152,
  }, publish);
}
```

`slotUtcSeconds` is Unix seconds aligned to 15 seconds. Audio search is
200-4000 Hz; `frequency` is the receive audio frequency in Hz, 0 for no pin.
Pass plain callsigns without angle brackets and a four- or six-character grid.
`decodeDepth` 1/2/3 (default 3) controls the WSJT-X family. Depth 1 skips
early decoding. JTDX always uses the core's own high-sensitivity policy.
Skipped prerequisites run on the next cumulative buffer. N49 is rejected.

JTDX, Hybrid and DX embed the runtime `ALLCALL7.TXT` in the addon. The first
such session initializes it on a decoder thread. Rebuild to update the data.
`jtdxThreads` selects logical frequency partitions (1 default, 0 auto, max 24),
not OS threads. Pool `threads` bounds simultaneous sessions, not all CPU work:
Hybrid and DX also run native branches in parallel. Start with one lane.
Both use real-time orchestration; consume rows as they arrive rather than
waiting for all searches. There is no hard completion deadline.

`provenance` keeps `unknown` distinct from `regular`. `sic`, `ctx` and `exp`
denote cancellation, context recovery and experimental results. They are not
independent confirmations. The binding does not assign a confidence score.

Sessions start isolated. Supply `streamId` for same-lane history and change it
on retune. DSP and AP state require consecutive completed slots with identical
settings. Literal calls heard on that stream survive skipped TX slots for up to
five minutes (512 calls). A cancelled, incomplete or replayed slot cannot seed
the next receiver. A multi-lane pool does not promise affinity between slots;
use a single lane per receiver for continuity.

`hashCalls` accepts up to 128 plain local or target calls for this slot only.
Unlike `dxCall` these do not select a DX target or change AP or DSP configuration.
All profiles resolve the actual 10/12/22-bit fields from verified decoded tones.
Unknown and ambiguous hashes remain `<...>`. Resolving a hash does not teach
the receiver that the corresponding literal call was heard.

`stageTimeoutMs` (default 0, disabled) uses a JS timer and the same cancellation
path. The active Promise rejects with `FT8RS_CANCELLED` or `FT8RS_TIMEOUT` after
draining. Await it before reusing a lane. Checks occur between passes, candidates
and recovery steps, not inside every FFT. There is no hard kill or rollback of
already delivered rows. The npm build uses `node-release` / `node-fast` with
unwinding: a caught Rust panic rejects the job and discards its receiver. This
cannot isolate aborts, memory exhaustion, stack overflows or native crashes.

No FT4 or transmit.

### Per-observation metadata and Hybrid completion

A message ID is unique within one DecodeSession. Store emitted messages by
messageId, including N41 rows. At N50, apply each confidenceUpdates entry by
ID to the same session. This array is independent of newMessages and can
refer to earlier stages even if N50 emitted nothing. No callback is replayed.
A missing update means no classification is available. Cancelled sessions
have no final evidence. Discard the index before starting the next session.

```js
const observations = new Map();
for (const [stage, audio] of windows) {
  const result = await session.decodeStage(audio, stage, row => {
    observations.set(row.messageId, { row });
  });
  for (const update of result.confidenceUpdates ?? []) {
    const observation = observations.get(update.messageId);
    if (observation) observation.consensus = update;
  }
}
```

* quality is the optional JTDX filter score on that observation, not a
  probability. BP uses only the hard error term. Only OSD reports dmin.
  A different decoder's quality stays on its own evidence entry.
* confidence is the final Hybrid evidence tier. sources lists contributing
  families, including dependent evidence. Only the core determines the tier.
  importEligible describes internal decoder history, never permission to transmit.
* payloadBits is the candidate's 77 bits, including assisted candidates.
  Only i3 = 0 has an n3 subtype. Text can be split or hash-resolved afterwards.
  special and hashMessage are optional JTDX parser flags. apType is the
  positive native mask code when known. itone holds 79 candidate tones.
* Compare sync only within a syncSource. Template constants, missing
  measurements and all-zero tone buffers are omitted. Zero error counts
  and measured endpoint scores are valid.

The winning BP or OSD pass supplies `fecMethod` and `apBitCount` on a
message and on each available Hybrid evidence observation. Zero means the
actual winning mask had no set bits. Missing means no such pass was
recorded. Template matches can supply hard errors without FEC metadata.
Each observation retains its own `payloadBits`, `apType`, `hardErrors`,
`dmin` and `quality` when available. A family count alone cannot establish
independent agreement. Check the individual observations and payloads.
