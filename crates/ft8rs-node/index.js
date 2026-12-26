'use strict';

const target = `${process.platform}-${process.arch}`;
let binding;
try {
  binding = require.resolve(`./prebuilds/${target}/ft8rs.node`);
} catch (cause) {
  throw new Error(`@boybook/ft8rs-node has no prebuild for ${target}. From source, run npm run build.`, { cause });
}
const { NativePool } = require(binding);

function callsign(value, field) {
  if (typeof value !== 'string' || !/^(?=.*[a-z])(?=.*[0-9])[a-z0-9]+(?:\/[a-z0-9]+)*$/i.test(value.trim())
      || value.trim().length > 11) {
    throw new TypeError(`expected a callsign for ${field}`);
  }
  return value.trim().toUpperCase();
}

function decoderConfig({ profile = 'wsjtx-plus', decodeDepth = 3, streamId,
  dxCall, myCall, dxGrid, frequency = 0, jtdxThreads, agc, swl, hybridSic, hybridExperiment }) {
  if (!['wsjtx', 'wsjtx-plus', 'hybrid', 'jtdx', 'dx'].includes(profile)) throw new RangeError('unsupported profile');
  if (![1, 2, 3].includes(decodeDepth)) throw new RangeError('decodeDepth must be 1, 2 or 3');
  if (frequency !== 0 && (!Number.isFinite(frequency) || frequency < 200 || frequency > 4000)) {
    throw new RangeError('frequency must be 0 or 200..4000 Hz');
  }
  if (jtdxThreads !== undefined) {
    if (!['jtdx', 'hybrid', 'dx'].includes(profile)) throw new TypeError('jtdxThreads requires a JTDX path');
    if (!Number.isInteger(jtdxThreads) || jtdxThreads < 0 || jtdxThreads > 24) {
      throw new RangeError('jtdxThreads must be an integer from 0 to 24');
    }
  }
  for (const [key, value, allowed] of [
    ['swl', swl, profile === 'jtdx' || profile === 'hybrid'],
    ['agc', agc, profile === 'jtdx'],
    ['hybridSic', hybridSic, profile === 'hybrid'],
    ['hybridExperiment', hybridExperiment, profile === 'hybrid'],
  ]) {
    if (value === undefined) continue;
    if (!allowed) throw new TypeError(`${key} is not available for ${profile}`);
    if (typeof value !== 'boolean') throw new TypeError(`${key} must be boolean`);
  }
  if (dxCall !== undefined || profile === 'dx') dxCall = callsign(dxCall, 'dxCall');
  if (myCall !== undefined) myCall = callsign(myCall, 'myCall');
  if (profile === 'dx' && myCall === dxCall) throw new TypeError('dxCall must differ from myCall');
  if (dxGrid !== undefined) {
    if (typeof dxGrid !== 'string' || !/^[a-r]{2}\d{2}(?:[a-x]{2})?$/i.test(dxGrid.trim())) {
      throw new TypeError('expected a four- or six-character dxGrid');
    }
    dxGrid = dxGrid.trim().toUpperCase();
  }
  return { profile, decodeDepth, streamId, dxCall, myCall, dxGrid, frequency,
    jtdxThreads: jtdxThreads ?? 1, swl: swl ?? false, agc: agc ?? false,
    hybridSic: hybridSic ?? true, hybridExperiment: hybridExperiment ?? false };
}

class DecoderPool {
  #native;
  #lanes;

  constructor({ threads = 1 } = {}) {
    if (!Number.isInteger(threads) || threads < 1 || threads > 16) {
      throw new RangeError('threads must be an integer from 1 to 16');
    }
    this.#native = new NativePool(threads);
    this.#lanes = Array(threads).fill(null);
  }

  beginDecodeSession({ sessionId, slotUtcSeconds, stageTimeoutMs = 0, hashCalls = [], ...settings }) {
    if (!this.#native) throw new Error('pool closed');
    if (typeof sessionId !== 'string' || !sessionId.trim() || sessionId.length > 63) {
      throw new TypeError('expected a sessionId of 1..63 characters');
    }
    const { streamId } = settings;
    if (streamId !== undefined && (typeof streamId !== 'string' || !streamId.trim() || streamId.length > 128)) {
      throw new TypeError('expected a streamId of 1..128 characters');
    }
    if (!Number.isSafeInteger(slotUtcSeconds) || slotUtcSeconds < 0 || slotUtcSeconds > 253402300799 || slotUtcSeconds % 15 !== 0) {
      throw new RangeError('slotUtcSeconds must be aligned to a 15-second UTC slot');
    }
    const config = decoderConfig(settings);
    if (!Array.isArray(hashCalls) || hashCalls.length > 128) throw new TypeError('expected at most 128 hashCalls');
    hashCalls = Array.from(hashCalls, call => callsign(call, 'hashCalls'));
    if (!Number.isInteger(stageTimeoutMs) || stageTimeoutMs < 0 || stageTimeoutMs > 2147483647) {
      throw new RangeError('invalid stageTimeoutMs');
    }
    if (this.#lanes.includes(sessionId)) throw new Error('sessionId already active');
    const lane = this.#lanes.indexOf(null);
    if (lane < 0) throw new Error('decoder pool busy');
    this.#lanes[lane] = sessionId;
    return new Session(this.#native, lane, { config, slotUtcSeconds, stageTimeoutMs, hashCalls }, () => {
      this.#lanes[lane] = null;
    });
  }

  async decode(audio, options, onMessage) {
    const session = this.beginDecodeSession(options);
    try {
      return await session.decodeStage(audio, 50, onMessage);
    } finally {
      session.endDecodeSession();
    }
  }

  close() {
    if (this.#lanes.some(id => id !== null)) throw new Error('end active sessions before closing');
    this.#native?.close();
    this.#native = null;
  }
}

class Session {
  #native;
  #lane;
  #options;
  #release;
  #busy = false;
  #previous = 0;
  #job;
  #failure;

  constructor(native, lane, options, release) {
    this.#native = native;
    this.#lane = lane;
    this.#options = options;
    this.#release = release;
  }

  isStageDuplicate(stage) {
    return this.#previous !== 0 && stage === this.#previous;
  }

  cancel() {
    if (!this.#release) return;
    this.#abort(Object.assign(new Error('decode cancelled'), { code: 'FT8RS_CANCELLED' }));
    if (!this.#busy) this.endDecodeSession();
  }

  #abort(reason) {
    this.#failure ??= reason;
    this.#job?.cancel();
  }

  async decodeStage(audio, stage, onMessage) {
    if (!this.#release) throw new Error('session ended');
    if (this.#busy) throw new Error('decode already in progress');
    if (![41, 47, 50].includes(stage)) throw new RangeError('stage must be 41, 47 or 50');
    if (stage < this.#previous) throw new Error('stages must be monotonic');
    if (this.isStageDuplicate(stage)) {
      return { stage, newMessages: [], processingTimeMs: 0, skipped: true };
    }
    if (!(audio instanceof Float32Array) || !audio.length || audio.length > 180000) {
      throw new TypeError('expected 1..180000 Float32Array samples');
    }
    if (onMessage !== undefined && typeof onMessage !== 'function') throw new TypeError('expected onMessage function');
    const newMessages = [];
    this.#busy = true;
    let timer;
    try {
      const result = await new Promise((resolve, reject) => {
        // Wait for the native completion marker even if a user callback throws.
        // Releasing this lane earlier would race its next session.
        this.#job = this.#native.submit(this.#lane, stage, audio, this.#previous ? null : this.#options, (err, event) => {
          if (this.#failure) {
            if (err || !event.message) reject(this.#failure);
            return;
          }
          if (err) return reject(err);
          if (!event.message) {
            return resolve({ stage, newMessages, confidenceUpdates: event.confidenceUpdates, processingTimeMs: event.processingTimeMs, skipped: false });
          }
          newMessages.push(event.message);
          try {
            onMessage?.(event.message);
          } catch (error) {
            this.#abort(error || new Error('onMessage failed'));
          }
        });
        if (this.#options.stageTimeoutMs) {
          timer = setTimeout(() => this.#abort(Object.assign(new Error('decode timed out'),
            { code: 'FT8RS_TIMEOUT' })), this.#options.stageTimeoutMs);
        }
      });
      this.#previous = stage;
      return result;
    } catch (error) {
      this.#release();
      this.#release = null;
      throw error;
    } finally {
      clearTimeout(timer);
      this.#job = undefined;
      this.#busy = false;
    }
  }

  endDecodeSession() {
    if (this.#busy) throw new Error('decode already in progress');
    this.#release?.();
    this.#release = null;
  }
}

module.exports = { DecoderPool };
