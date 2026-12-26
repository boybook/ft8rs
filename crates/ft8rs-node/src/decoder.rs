use super::{ConfidenceUpdate, Config, Evidence, Message, Options};
use ft8rs::decode::hybrid::{DecodeConfidence, Provenance};
use ft8rs::{
    cancellation::Cancellation,
    decode::lib_jtdx::searchcalls::initialize_allcall7,
    stream::{
        hash_calls::HashCalls,
        profile::{ProfileSlotState, ProfileStreamDecodeSession},
        session::{
            StreamDecodeProvenance as Source, StreamDecodedWithProvenance, StreamSlotDecodeState,
        },
    },
    DecodeProfile, SlotTimestamp, StreamDecodeConfig,
};

impl Message {
    fn from_row(message_id: u32, row: &StreamDecodedWithProvenance) -> Self {
        let provenance = match row.provenance {
            Source::Regular => "regular",
            Source::WsjtxAp(kind) => kind.annotation(),
            Source::A7Memory => "a7",
            Source::A8List => "a8",
            Source::CandidateRetry => "candidate-retry",
            Source::PlusCompatibility => "plus-compatibility",
            Source::CooperativeRecovery => "sic",
            Source::ContextRecovery => "ctx",
            Source::Experiment => "exp",
            Source::JtdxDeep => "jtdx-deep",
            Source::ApMask => "ap-mask",
            Source::ImportedMemory => "imported-memory",
            Source::Unknown => "unknown",
        };
        let d = &row.decode;
        let m = d.metadata.as_ref();
        let bits = m
            .map(|m| &m.payload)
            .filter(|b| b.len() == 77 && b.iter().all(|v| *v <= 1));
        let field = |offset: usize| {
            bits.map(|b| {
                b[offset..offset + 3]
                    .iter()
                    .fold(0u32, |a, v| a * 2 + u32::from(*v))
            })
        };
        let i3 = field(74);
        let n3 = field(71).filter(|_| i3 == Some(0));
        let sync_source = m
            .and_then(|m| m.sync_source.clone())
            .filter(|source| d.sync.is_finite() && (source != "jtdx" || d.sync > 0.0));
        Self {
            message_id,
            fec_method: m.and_then(|m| m.fec_method()).map(String::from),
            ap_bit_count: m.and_then(|m| m.ap_bit_count),
            payload_bits: bits.map(|b| b.iter().map(|v| char::from(b'0' + v)).collect()),
            i3,
            n3,
            free_text: i3.map(|_| n3 == Some(0)),
            special: m.and_then(|m| m.special),
            hash_message: m.and_then(|m| m.hash_message),
            ap_type: m.and_then(|m| m.ap_type),
            hard_errors: m.and_then(|m| m.hard_errors),
            dmin: m
                .and_then(|m| m.dmin)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(f64::from),
            quality: m
                .and_then(|m| m.quality)
                .filter(|v| (0.0..=1.0).contains(v))
                .map(f64::from),
            sync: sync_source.as_ref().map(|_| d.sync),
            sync_source,
            itone: (d.itone.iter().any(|v| *v != 0) && d.itone.iter().all(|v| (0..8).contains(v)))
                .then(|| d.itone.to_vec()),
            text: row.decode.msg.clone(),
            snr: row.decode.snr,
            delta_time: row.decode.dt,
            delta_frequency: row.decode.freq,
            provenance: provenance.into(),
        }
    }
}

// The generic monitor wrapper does not stage the classic decoder.
enum Slot {
    Classic(StreamSlotDecodeState),
    Profile(ProfileSlotState),
}

pub(super) struct Receiver {
    calls: HashCalls,
    utc: i64,
    decoder: ProfileStreamDecodeSession,
    timestamp: SlotTimestamp,
    config: Config,
    slot: Option<Slot>,
    previous: u32,
    emitted: Vec<(String, f64, f64, [i32; 79])>,
    samples: usize,
    last_job: Cancellation,
}

impl Receiver {
    fn start(current: &mut Option<Self>, options: Options) -> Result<(), String> {
        let config = options.config;
        let profile = DecodeProfile::parse(&config.profile)?;
        if !(1..=3).contains(&config.decode_depth) {
            return Err("invalid depth".into());
        }
        if profile == DecodeProfile::Dx && config.dx_call.as_deref().is_none_or(str::is_empty) {
            return Err("dx requires dxCall".into());
        }
        if matches!(
            profile,
            DecodeProfile::Jtdx | DecodeProfile::Hybrid | DecodeProfile::Dx
        ) && !initialize_allcall7(include_str!("../../ft8rs-core/ALLCALL7.TXT"))
        {
            return Err("JTDX callsign database unavailable".into());
        }
        let timestamp = SlotTimestamp::from_unix_seconds_utc(options.slot_utc_seconds);
        let mut calls = HashCalls::default();
        let hints = options
            .hash_calls
            .iter()
            .chain(config.my_call.iter())
            .chain(config.dx_call.iter())
            .map(String::as_str);
        // Only completed, forward-moving slots of the same stream may share
        // literal calls. Residuals and AP still require an adjacent slot.
        if let Some(old) = current {
            if config.stream_id.is_some()
                && !old.last_job.is_cancelled()
                && old.config.stream_id == config.stream_id
                && old.previous == 50
                && old.utc < options.slot_utc_seconds
            {
                if old.config == config && old.timestamp.add_seconds(15) == timestamp {
                    old.calls.begin_slot(options.slot_utc_seconds, hints);
                    old.utc = options.slot_utc_seconds;
                    old.timestamp = timestamp;
                    old.previous = 0;
                    old.emitted.clear();
                    old.samples = 0;
                    return Ok(());
                }
                calls = std::mem::take(&mut old.calls);
            }
        }
        calls.begin_slot(options.slot_utc_seconds, hints);
        let decoder = ProfileStreamDecodeSession::new(StreamDecodeConfig {
            profile,
            ndepth: config.decode_depth as usize,
            nfb: 4000.0,
            napwid: 75.0,
            lft8apon: profile == DecodeProfile::Dx,
            cooperative_realtime: matches!(profile, DecodeProfile::Hybrid | DecodeProfile::Dx),
            mycall: config.my_call.clone(),
            hiscall: config.dx_call.clone(),
            hisgrid: config.dx_grid.clone(),
            nfqso: config.frequency,
            jtdx_threads: config.jtdx_threads as usize,
            swl: config.swl,
            nagcc: config.agc,
            hybrid_sic: config.hybrid_sic,
            hybrid_experiment: config.hybrid_experiment,
            ..Default::default()
        });
        *current = Some(Self {
            calls,
            utc: options.slot_utc_seconds,
            decoder,
            timestamp,
            config,
            slot: None,
            previous: 0,
            emitted: Vec::new(),
            samples: 0,
            last_job: Cancellation::default(),
        });
        Ok(())
    }

    // Use original (pre-hash-resolution) identities across all stages. Match
    // an actual observation, never just nearby text or a best-SNR substitute.
    pub(super) fn updates(&self) -> Option<Vec<ConfidenceUpdate>> {
        let ProfileStreamDecodeSession::Hybrid(session) = &self.decoder else {
            return None;
        };
        let rows = session.last_evidence_store().rows();
        Some(
            self.emitted
                .iter()
                .enumerate()
                .filter_map(|(id, (text, freq, dt, tones))| {
                    let mut matches = rows.iter().filter(|row| {
                        row.evidence.iter().any(|e| {
                            &e.message == text
                                && e.freq_hz == *freq
                                && e.dt_sec == *dt
                                && e.tones == *tones
                        })
                    });
                    let row = matches.next()?;
                    if matches.next().is_some() {
                        return None;
                    }
                    Some(ConfidenceUpdate {
                        message_id: id as u32,
                        confidence: match row.confidence {
                            DecodeConfidence::ConfirmedMulti => "confirmed-multi",
                            DecodeConfidence::ConfirmedRegular => "confirmed-regular",
                            DecodeConfidence::ConfirmedAp => "confirmed-ap",
                            DecodeConfidence::Assisted => "assisted",
                            DecodeConfidence::Speculative => "speculative",
                        }
                        .into(),
                        sources: row.sources.iter().map(|s| s.as_str().into()).collect(),
                        import_eligible: row.import_eligible,
                        evidence: row
                            .evidence
                            .iter()
                            .map(|e| {
                                let m = e.metadata.as_ref();
                                Evidence {
                                    payload_bits: m
                                        .map(|m| &m.payload)
                                        .filter(|b| b.len() == 77 && b.iter().all(|v| *v <= 1))
                                        .map(|b| b.iter().map(|v| char::from(b'0' + v)).collect()),
                                    hard_errors: m.and_then(|m| m.hard_errors),
                                    dmin: m
                                        .and_then(|m| m.dmin)
                                        .filter(|v| v.is_finite() && *v >= 0.0)
                                        .map(f64::from),
                                    fec_method: m.and_then(|m| m.fec_method()).map(String::from),
                                    ap_bit_count: m.and_then(|m| m.ap_bit_count),
                                    ap_type: m.and_then(|m| m.ap_type),
                                    quality: m
                                        .and_then(|m| m.quality)
                                        .filter(|v| (0.0..=1.0).contains(v))
                                        .map(f64::from),
                                    source: e.source.as_str().into(),
                                    provenance: match e.provenance {
                                        Provenance::Regular => "regular",
                                        Provenance::Unknown => "unknown",
                                        Provenance::CrossCancellation => "sic",
                                        Provenance::ApMask => "ap-mask",
                                        Provenance::A7Memory => "a7",
                                        Provenance::A8List => "a8",
                                        Provenance::JtdxDeep => "jtdx-deep",
                                        Provenance::ImportedMemory => "imported-memory",
                                        Provenance::Experiment => "exp",
                                    }
                                    .into(),
                                    text: e.message.clone(),
                                    snr_db: e.snr_db,
                                    delta_frequency: e.freq_hz,
                                    delta_time: e.dt_sec,
                                }
                            })
                            .collect(),
                    })
                })
                .collect(),
        )
    }

    pub(super) fn decode(
        current: &mut Option<Self>,
        start: Option<Options>,
        stage: u32,
        audio: &[f32],
        token: &Cancellation,
        mut emit: impl FnMut(Message) -> Result<(), String>,
    ) -> Result<(), String> {
        if audio.iter().any(|x| !x.is_finite() || x.abs() > 1.0) {
            return Err("expected finite, normalized Float32 PCM".into());
        }
        if let Some(options) = start {
            Self::start(current, options)?;
        }
        let this = current.as_mut().ok_or("session not started")?;
        this.last_job = token.clone();
        if !matches!(stage, 41 | 47 | 50) || stage <= this.previous || audio.len() < this.samples {
            return Err("invalid stage or decreasing PCM window".into());
        }
        let t = &this.timestamp;
        let calls = &mut this.calls;
        let mut emit = |row: &StreamDecodedWithProvenance| {
            let id = this.emitted.len() as u32;
            this.emitted.push((
                row.decode.msg.clone(),
                row.decode.freq,
                row.decode.dt,
                row.decode.itone,
            ));
            if let Some(text) = calls.resolve(&row.decode) {
                let mut resolved = row.clone();
                resolved.decode.msg = text;
                emit(Message::from_row(id, &resolved))
            } else {
                emit(Message::from_row(id, row))
            }
        };
        // A short schedule still needs the N41 initialization and the N47
        // residual: N50 copies its entire cleaned prefix from that buffer.
        if this.previous == 0 {
            this.slot = Some(
                if let ProfileStreamDecodeSession::Wsjtx(d) = &mut this.decoder {
                    let mut state = d.start_slot_decode();
                    d.decode_slot_nzhsym41_tagged(Some(t), &mut state, audio, &mut emit)?;
                    Slot::Classic(state)
                } else {
                    let mut state = this.decoder.start_slot();
                    this.decoder
                        .decode_slot_nzhsym41_streaming_with_provenance(
                            t, &mut state, audio, &mut emit,
                        )?;
                    Slot::Profile(state)
                },
            );
        }
        if token.is_cancelled() {
            return Err("decode cancelled".into());
        }
        if this.previous < 47 && stage >= 47 {
            match (&mut this.decoder, this.slot.as_mut()) {
                (ProfileStreamDecodeSession::Wsjtx(d), Some(Slot::Classic(s))) => {
                    d.subtract_slot_nzhsym47(s, audio)
                }
                (d, Some(Slot::Profile(s))) => d.subtract_slot_nzhsym47(s, audio),
                _ => return Err("missing early state".into()),
            }
        }
        if token.is_cancelled() {
            return Err("decode cancelled".into());
        }
        if stage == 50 {
            match (&mut this.decoder, this.slot.take()) {
                (ProfileStreamDecodeSession::Wsjtx(d), Some(Slot::Classic(s))) => {
                    d.decode_slot_nzhsym50_tagged(s, audio, emit)?
                }
                (d, Some(Slot::Profile(s))) => {
                    d.finish_slot_nzhsym50(t, s, audio, Default::default(), emit)?
                }
                _ => return Err("missing residual".into()),
            };
        }
        this.previous = stage;
        this.samples = audio.len();
        Ok(())
    }
}
