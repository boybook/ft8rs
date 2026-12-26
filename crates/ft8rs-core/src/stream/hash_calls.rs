//! Slot-local resolution backed by bounded, over-the-air callsign evidence.
use super::session::StreamDecodedMessage;
use crate::decode::{
    genft8::verified_payload,
    packjt77::{ihashcall, unpack77, unpack_with_lookup},
};
use std::collections::{HashMap, VecDeque};

const MAX_CALLS: usize = 512;
const TTL_SECONDS: i64 = 300;

#[derive(Default)]
pub struct HashCalls {
    heard: VecDeque<(i64, String)>,
    // None is an ambiguous hash, not a vacant entry. A 10-bit collision
    // must not prevent the same call being resolved at 12 or 22 bits.
    index: HashMap<(usize, usize), Option<String>>,
    utc: i64,
}

fn insert(index: &mut HashMap<(usize, usize), Option<String>>, call: &str) {
    for width in [10, 12, 22] {
        index
            .entry((width, ihashcall(call, width)))
            .and_modify(|old| {
                if old.as_deref() != Some(call) {
                    *old = None;
                }
            })
            .or_insert_with(|| Some(call.to_owned()));
    }
}

impl HashCalls {
    /// Caller owns stream identity. Hints expire at the next slot and never
    /// become received evidence, even when the hinted hash is decoded.
    pub fn begin_slot<'a>(&mut self, utc: i64, hints: impl Iterator<Item = &'a str>) {
        self.heard
            .retain(|(t, _)| (1..=TTL_SECONDS).contains(&(utc - t)));
        self.utc = utc;
        self.index.clear();
        for (_, call) in &self.heard {
            insert(&mut self.index, call);
        }
        for call in hints {
            insert(&mut self.index, call);
        }
    }

    pub fn resolve(&mut self, row: &StreamDecodedMessage) -> Option<String> {
        let bits = verified_payload(&row.itone)?;
        // Unpack without the decoder's book to distinguish literal calls from
        // prior lookups (some profiles remove brackets when displaying them).
        let raw = unpack77(&bits, None)?;
        let i3 = bits[74] * 4 + bits[75] * 2 + bits[76];
        let n3 = bits[71] * 4 + bits[72] * 2 + bits[73];
        let mut words = raw.split_ascii_whitespace();
        let first = words.next()?;
        let second = match (i3, n3) {
            (0, 1) => words.nth(1), // Hound1 RR73; Hound2 <Fox> report
            (1 | 2 | 4, _) if first == "CQ" && words.clone().count() >= 3 => words.nth(1),
            (1 | 2 | 4, _) => words.next(),
            (5, _) => None,
            _ => return None,
        };
        for call in [Some(first), second].into_iter().flatten() {
            if !(3..=11).contains(&call.len())
                || !call.bytes().any(|b| b.is_ascii_digit())
                || !call.bytes().any(|b| b.is_ascii_uppercase())
                || !call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
            {
                continue;
            }
            if let Some(i) = self.heard.iter().position(|(_, c)| c == call) {
                self.heard.remove(i);
            } else if self.heard.len() == MAX_CALLS {
                self.heard.pop_front();
            }
            self.heard.push_back((self.utc, call.to_owned()));
            insert(&mut self.index, call);
        }
        if !raw.contains("<...>") {
            return None;
        }
        unpack_with_lookup(&bits, &|width, value| {
            self.index.get(&(width, value)).cloned().flatten()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{genft8::get_ft8_tones_from_77bits, packjt77::pack77};

    fn row(msg: &str) -> StreamDecodedMessage {
        StreamDecodedMessage {
            metadata: None,
            msg: msg.to_owned(),
            itone: get_ft8_tones_from_77bits(&pack77(msg)),
            freq: 1000.0,
            dt: 0.1,
            snr: -12.0,
            sync: 10.0,
        }
    }

    #[test]
    fn heard_calls_survive_skipped_tx_but_expire_without_literal_evidence() {
        let mut calls = HashCalls::default();
        for (literal, report) in [
            ("N1AAA K2BBB -12", "N1AAA RR73; W3CCC <K2BBB> -12"),
            ("CQ K2BBB/13", "W3CCC <K2BBB/13> +03"),
            ("W3CCC <K2BBB/13> +03", "<W3CCC> K2BBB/13 RR73"),
        ] {
            calls.begin_slot(0, [].into_iter());
            calls.resolve(&row(literal));
            calls.begin_slot(30, [].into_iter());
            assert_eq!(calls.resolve(&row(report)).as_deref(), Some(report));
            calls.begin_slot(315, [].into_iter());
            assert!(calls.resolve(&row(report)).unwrap().contains("<...>"));
        }
    }

    #[test]
    fn hints_do_not_become_evidence_or_override_mismatched_payloads() {
        let mut calls = HashCalls::default();
        let report = row("W3CCC <K2BBB/13> +03");
        calls.begin_slot(0, ["K2BBB/13", "N1AAA"].into_iter());
        assert_eq!(calls.resolve(&report), Some(report.msg.clone()));
        calls.begin_slot(15, ["K2BBB/14"].into_iter());
        assert_eq!(calls.resolve(&report).unwrap(), "W3CCC <...> +03");
        let mut invalid = row("CQ K2BBB/13");
        invalid.itone[60] ^= 1;
        calls.resolve(&invalid);
        assert_eq!(calls.resolve(&report).unwrap(), "W3CCC <...> +03");
    }

    #[test]
    fn collisions_are_ambiguous_only_at_the_matching_width() {
        let mut calls = HashCalls::default();
        let other = (0..100000)
            .map(|n| format!("K{n}XYZ"))
            .find(|c| {
                ihashcall(c, 10) == ihashcall("K2BBB/13", 10)
                    && ihashcall(c, 12) != ihashcall("K2BBB/13", 12)
            })
            .unwrap();
        for hints in [[other.as_str(), "K2BBB/13"], ["K2BBB/13", other.as_str()]] {
            calls.begin_slot(0, hints.into_iter());
            let fox = row("N1AAA RR73; W3CCC <K2BBB/13> -12");
            assert_eq!(calls.resolve(&fox).unwrap(), "N1AAA RR73; W3CCC <...> -12");
            let report = row("W3CCC <K2BBB/13> +03");
            assert_eq!(calls.resolve(&report), Some(report.msg));
        }
    }
}
