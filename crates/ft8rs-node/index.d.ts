export type DecodeStage = 41 | 47 | 50;

interface BaseOptions {
  sessionId: string;
  /** Opt into same-lane history. Change on retune or receiver change. */
  streamId?: string;
  /** Lookup-only hints for this slot (at most 128); do not enable AP. */
  hashCalls?: readonly string[];
  /** Unix seconds at a UTC slot boundary, not HHMMSS or milliseconds. */
  slotUtcSeconds: number;
  decodeDepth?: 1 | 2 | 3;
  /** Per-stage cooperative timeout in ms. Zero disables the limit. */
  stageTimeoutMs?: number;
  myCall?: string;
  dxCall?: string;
  dxGrid?: string;
  /** Receive audio frequency, 0 for no pin or 200..4000 Hz. */
  frequency?: number;
}

interface JtdxOptions {
  /** Logical frequency partitions, not worker threads. Default 1, 0 selects auto. */
  jtdxThreads?: number;
}

export type SessionOptions = BaseOptions & (
  | { profile?: 'wsjtx' | 'wsjtx-plus' }
  | (JtdxOptions & { profile: 'jtdx'; swl?: boolean; agc?: boolean })
  | (JtdxOptions & { profile: 'hybrid'; swl?: boolean; hybridSic?: boolean; hybridExperiment?: boolean })
  | (JtdxOptions & { profile: 'dx'; dxCall: string })
);

export type DecodeProfile = NonNullable<SessionOptions['profile']>;

export interface Message {
  fecMethod?: 'bp' | 'osd';
  apBitCount?: number;
  /** Unique within a session, including across stages. */
  messageId: number;
  payloadBits?: string;
  i3?: number;
  /** Only meaningful for type 0. */
  n3?: number;
  freeText?: boolean;
  special?: boolean;
  hashMessage?: boolean;
  apType?: number;
  hardErrors?: number;
  /** Measured OSD distance only. */
  dmin?: number;
  /** JTDX filter score, not a probability. */
  quality?: number;
  sync?: number;
  syncSource?: 'wsjtx' | 'jtdx' | 'experiment-fit' | 'polar-fit';
  itone?: number[];
  text: string;
  snr: number;
  deltaTime: number;
  deltaFrequency: number;
  provenance: 'regular' | 'unknown' | 'candidate-retry' | 'plus-compatibility'
    | 'sic' | 'ctx' | 'exp' | 'jtdx-deep' | 'ap-mask' | 'imported-memory'
    | 'a1' | 'a2' | 'a3' | 'a4' | 'a5' | 'a6' | 'a7' | 'a8';
}

export interface ConfidenceUpdate {
  messageId: number;
  confidence: 'confirmed-multi' | 'confirmed-regular' | 'confirmed-ap' | 'assisted' | 'speculative';
  sources: string[];
  importEligible: boolean;
  evidence: {
    fecMethod?: 'bp' | 'osd';
    apBitCount?: number;
    apType?: number;
    payloadBits?: string;
    hardErrors?: number;
    dmin?: number;
    quality?: number;
    source: string;
    provenance: string;
    text: string;
    snrDb: number;
    deltaFrequency: number;
    deltaTime: number;
  }[];
}

export interface StageResult {
  /** Final Hybrid evidence for this entire session, including earlier stages.
   * Missing entries have no available classification. Never replay newMessages. */
  confidenceUpdates?: ConfidenceUpdate[];
  stage: DecodeStage;
  newMessages: Message[];
  processingTimeMs: number;
  skipped: boolean;
}

export interface DecodeSession {
  isStageDuplicate(stage: DecodeStage): boolean;
  /** Terminal. Suppresses pending callbacks; await the active job before reusing a lane. */
  cancel(): void;
  /** Cumulative normalized 12 kHz mono PCM from slot start. */
  decodeStage(audio: Float32Array, stage: DecodeStage, onMessage?: (row: Message) => void): Promise<StageResult>;
  endDecodeSession(): void;
}

export class DecoderPool {
  constructor(options?: { threads?: number });
  beginDecodeSession(options: SessionOptions): DecodeSession;
  decode(audio: Float32Array, options: SessionOptions, onMessage?: (row: Message) => void): Promise<StageResult>;
  close(): void;
}
