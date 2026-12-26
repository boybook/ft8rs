use crate::decode::cooperative::{ledger::SignalRef, normalize_message};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecoderId(pub &'static str);

impl DecoderId {
    pub const WSJTX: Self = Self("wsjtx");
    pub const JTDX: Self = Self("jtdx");
    pub const JTDX_AGC: Self = Self("jtdx-agc");

    pub const fn as_str(self) -> &'static str {
        self.0
    }

    fn family(self) -> Self {
        if self == Self::JTDX_AGC {
            Self::JTDX
        } else {
            self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Provenance {
    Unknown,
    CrossCancellation,
    Regular,
    ApMask,
    A7Memory,
    A8List,
    JtdxDeep,
    ImportedMemory,
    Experiment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DecodeConfidence {
    ConfirmedMulti,
    ConfirmedRegular,
    ConfirmedAp,
    Assisted,
    Speculative,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodeEvidence {
    pub tones: [i32; 79],
    pub metadata: Option<crate::stream::session::DecodeMetadata>,
    pub source: DecoderId,
    pub provenance: Provenance,
    pub message: String,
    pub snr_db: i32,
    pub freq_hz: f64,
    pub dt_sec: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SharedDecode {
    pub message: String,
    pub normalized_message: String,
    pub freq_hz: f64,
    pub dt_sec: f64,
    pub snr_db: i32,
    /// Decoder families; individual variants remain in `evidence.source`.
    pub sources: Vec<DecoderId>,
    pub confidence: DecodeConfidence,
    pub evidence: Vec<DecodeEvidence>,
    pub import_eligible: bool,
}

pub type SharedDecodeCandidate = DecodeEvidence;

impl DecodeEvidence {
    fn signal(&self) -> SignalRef<'_> {
        SignalRef {
            text: &self.message,
            tones: &self.tones,
            freq: self.freq_hz,
            dt: self.dt_sec,
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct SharedEvidenceStore {
    rows: Vec<SharedDecode>,
}

impl SharedEvidenceStore {
    pub fn new() -> Self {
        Self { rows: Vec::new() }
    }

    pub fn admit(&mut self, candidate: SharedDecodeCandidate) {
        if candidate.message.trim().is_empty()
            || !candidate.freq_hz.is_finite()
            || candidate.freq_hz < 0.0
            || !candidate.dt_sec.is_finite()
            || candidate.dt_sec.abs() > 3.5
        {
            return;
        }
        let normalized_message = normalize_message(&candidate.message);
        if let Some(existing) = self
            .rows
            .iter_mut()
            .find(|row| row.evidence[0].signal().matches(&candidate.signal(), 5.0))
        {
            if !existing.sources.contains(&candidate.source.family()) {
                existing.sources.push(candidate.source.family());
                existing.sources.sort();
            }
            existing.evidence.push(candidate);
            existing.confidence = confidence_for(&existing.evidence);
            existing.import_eligible =
                import_eligible(existing.confidence) && message_eligible(&existing.message);
            return;
        }

        let evidence_vec = vec![candidate];
        let confidence = confidence_for(&evidence_vec);
        let eligible = import_eligible(confidence) && message_eligible(&evidence_vec[0].message);
        self.rows.push(SharedDecode {
            message: evidence_vec[0].message.clone(),
            normalized_message,
            freq_hz: evidence_vec[0].freq_hz,
            dt_sec: evidence_vec[0].dt_sec,
            snr_db: evidence_vec[0].snr_db,
            sources: vec![evidence_vec[0].source.family()],
            confidence,
            import_eligible: eligible,
            evidence: evidence_vec,
        });
    }

    pub fn rows(&self) -> &[SharedDecode] {
        &self.rows
    }
}

fn confidence_for(evidence: &[DecodeEvidence]) -> DecodeConfidence {
    // ImportedMemory is derivative (the row only decoded because of a hint), so
    // it never contributes to the quorum or the tier. Rate on the remaining
    // independent evidence; if nothing independent remains, the row is Assisted.
    let independent: Vec<&DecodeEvidence> = evidence
        .iter()
        .filter(|e| {
            !matches!(
                e.provenance,
                Provenance::Unknown
                    | Provenance::ImportedMemory
                    | Provenance::CrossCancellation
                    | Provenance::Experiment
            )
        })
        .collect();
    if independent.is_empty() {
        return DecodeConfidence::Assisted;
    }

    let mut sources: Vec<DecoderId> = independent.iter().map(|e| e.source.family()).collect();
    sources.sort();
    sources.dedup();

    let has_regular_or_ap_mask = independent
        .iter()
        .any(|e| matches!(e.provenance, Provenance::Regular | Provenance::ApMask));
    if sources.len() >= 2 && has_regular_or_ap_mask {
        return DecodeConfidence::ConfirmedMulti;
    }

    if independent
        .iter()
        .any(|e| e.provenance == Provenance::Regular)
    {
        DecodeConfidence::ConfirmedRegular
    } else if independent
        .iter()
        .any(|e| e.provenance == Provenance::ApMask)
    {
        DecodeConfidence::ConfirmedAp
    } else {
        DecodeConfidence::Assisted
    }
}

fn import_eligible(confidence: DecodeConfidence) -> bool {
    // The tier already excludes pure-ImportedMemory rows (they classify as
    // Assisted), so eligibility keys off the tier alone.
    matches!(
        confidence,
        DecodeConfidence::ConfirmedMulti | DecodeConfidence::ConfirmedRegular
    )
}

fn message_eligible(message: &str) -> bool {
    let parsed = crate::decode::cooperative::ParsedMessage::parse(message);
    parsed.sender.is_some() && !parsed.unresolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_derived_results_do_not_create_independent_quorum() {
        let mut store = SharedEvidenceStore::new();
        store.admit(candidate(
            DecoderId::WSJTX,
            Provenance::Unknown,
            "K1JT BG5ATV RR73",
        ));
        store.admit(candidate(
            DecoderId("sic-jtdx"),
            Provenance::CrossCancellation,
            "K1JT BG5ATV RR73",
        ));
        assert_eq!(store.rows()[0].confidence, DecodeConfidence::Assisted);
        assert!(!store.rows()[0].import_eligible);
        store.admit(candidate(
            DecoderId("hybrid-experiment"),
            Provenance::Experiment,
            "K1JT BG5ATV RR73",
        ));
        assert_eq!(store.rows()[0].confidence, DecodeConfidence::Assisted);
        assert!(!store.rows()[0].import_eligible);
        store.admit(candidate(
            DecoderId::JTDX,
            Provenance::Regular,
            "K1JT BG5ATV RR73",
        ));
        assert_eq!(
            store.rows()[0].confidence,
            DecodeConfidence::ConfirmedRegular
        );
    }
    #[test]
    fn duplicate_regular_observation_does_not_downgrade_or_fake_quorum() {
        let mut store = SharedEvidenceStore::new();
        for _ in 0..2 {
            store.admit(candidate(
                DecoderId::JTDX,
                Provenance::Regular,
                "K1JT BG5ATV RR73",
            ));
        }
        assert_eq!(
            store.rows()[0].confidence,
            DecodeConfidence::ConfirmedRegular
        );
    }

    #[test]
    fn evidence_matches_hash_expansion_but_separates_distinct_on_air_hashes() {
        let mut store = SharedEvidenceStore::new();
        let mut row = candidate(DecoderId::WSJTX, Provenance::Regular, "JA1AAA <...> -10");
        for start in [0, 36, 72] {
            row.tones[start..start + 7].copy_from_slice(&[3, 1, 4, 0, 6, 5, 2]);
        }
        store.admit(row.clone());
        let mut resolved = row.clone();
        resolved.message = "JA1AAA <K1ABC> -10".into();
        resolved.source = DecoderId::JTDX;
        store.admit(resolved);
        assert_eq!(store.rows()[0].confidence, DecodeConfidence::ConfirmedMulti);
        row.tones[10] = 3;
        store.admit(row);
        assert_eq!(store.rows().len(), 2);
    }

    fn candidate(source: DecoderId, provenance: Provenance, msg: &str) -> SharedDecodeCandidate {
        SharedDecodeCandidate {
            tones: [0; 79],
            metadata: None,
            source,
            provenance,
            message: msg.to_string(),
            freq_hz: 1205.0,
            dt_sec: 0.6,
            snr_db: -10,
        }
    }

    #[test]
    fn evidence_store_promotes_independent_regular_agreement() {
        let mut store = SharedEvidenceStore::new();
        store.admit(candidate(
            DecoderId::WSJTX,
            Provenance::Regular,
            "EA5/DH0YAH <RK4FF> RR73",
        ));
        store.admit(candidate(
            DecoderId::JTDX,
            Provenance::Regular,
            "EA5/DH0YAH RK4FF RR73",
        ));

        assert_eq!(store.rows().len(), 1);
        assert_eq!(store.rows()[0].confidence, DecodeConfidence::ConfirmedMulti);
        assert!(store.rows()[0].import_eligible);
    }

    #[test]
    fn evidence_store_caps_all_assisted_agreement() {
        let mut store = SharedEvidenceStore::new();
        store.admit(candidate(
            DecoderId::WSJTX,
            Provenance::A7Memory,
            "K1ABC W9XYZ RR73",
        ));
        store.admit(candidate(
            DecoderId::JTDX,
            Provenance::JtdxDeep,
            "K1ABC W9XYZ RR73",
        ));

        assert_eq!(store.rows()[0].confidence, DecodeConfidence::Assisted);
        assert!(!store.rows()[0].import_eligible);
    }

    #[test]
    fn evidence_store_keeps_pure_imported_memory_terminal() {
        // A row whose only evidence is an imported decode never becomes a seed.
        let mut store = SharedEvidenceStore::new();
        store.admit(candidate(
            DecoderId::WSJTX,
            Provenance::ImportedMemory,
            "K1ABC W9XYZ RR73",
        ));

        assert_eq!(store.rows()[0].confidence, DecodeConfidence::Assisted);
        assert!(!store.rows()[0].import_eligible);
    }

    #[test]
    fn evidence_store_rates_on_independent_evidence_ignoring_imported() {
        // ImportedMemory does not contribute to quorum, but a parallel
        // independent Regular decode still stands on its own.
        let mut store = SharedEvidenceStore::new();
        store.admit(candidate(
            DecoderId::WSJTX,
            Provenance::ImportedMemory,
            "K1ABC W9XYZ RR73",
        ));
        store.admit(candidate(
            DecoderId::JTDX,
            Provenance::Regular,
            "K1ABC W9XYZ RR73",
        ));

        assert_eq!(
            store.rows()[0].confidence,
            DecodeConfidence::ConfirmedRegular
        );
        assert!(store.rows()[0].import_eligible);
    }
}
