//! Each lane owns its decoder. Only a bounded PCM snapshot crosses from JS;
//! neither Node's event loop nor its shared libuv pool runs the DSP.
mod decoder;

use decoder::Receiver;
use ft8rs::cancellation::Cancellation;
use napi::{
    bindgen_prelude::Float32Array,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    Error, Result, Status,
};
use napi_derive::napi;
use std::{sync::mpsc, thread, time::Instant};

#[napi(object)]
pub struct Options {
    pub slot_utc_seconds: i64,
    pub hash_calls: Vec<String>,
    pub config: Config,
}

#[napi(object)]
#[derive(PartialEq)]
pub struct Config {
    pub profile: String,
    pub decode_depth: u32,
    pub stream_id: Option<String>,
    pub dx_call: Option<String>,
    pub my_call: Option<String>,
    pub dx_grid: Option<String>,
    pub frequency: f64,
    pub jtdx_threads: u32,
    pub swl: bool,
    pub agc: bool,
    pub hybrid_sic: bool,
    pub hybrid_experiment: bool,
}

#[napi(object)]
pub struct Message {
    pub fec_method: Option<String>,
    pub ap_bit_count: Option<u32>,
    pub message_id: u32,
    pub payload_bits: Option<String>,
    pub i3: Option<u32>,
    pub n3: Option<u32>,
    pub free_text: Option<bool>,
    pub special: Option<bool>,
    pub hash_message: Option<bool>,
    pub ap_type: Option<i32>,
    pub hard_errors: Option<u32>,
    pub dmin: Option<f64>,
    pub quality: Option<f64>,
    pub sync: Option<f64>,
    pub sync_source: Option<String>,
    pub itone: Option<Vec<i32>>,
    pub text: String,
    pub snr: f64,
    pub delta_time: f64,
    pub delta_frequency: f64,
    pub provenance: String,
}

#[napi(object)]
pub struct Evidence {
    pub payload_bits: Option<String>,
    pub hard_errors: Option<u32>,
    pub dmin: Option<f64>,
    pub ap_type: Option<i32>,
    pub fec_method: Option<String>,
    pub ap_bit_count: Option<u32>,
    pub quality: Option<f64>,
    pub source: String,
    pub provenance: String,
    pub text: String,
    pub snr_db: i32,
    pub delta_frequency: f64,
    pub delta_time: f64,
}

#[napi(object)]
pub struct ConfidenceUpdate {
    pub message_id: u32,
    pub confidence: String,
    pub sources: Vec<String>,
    pub evidence: Vec<Evidence>,
    pub import_eligible: bool,
}

// Rows and the completion marker share one FIFO, including for empty stages.
#[napi(object)]
pub struct Event {
    pub confidence_updates: Option<Vec<ConfidenceUpdate>>,
    pub message: Option<Message>,
    pub processing_time_ms: Option<f64>,
}

struct Job {
    token: Cancellation,
    start: Option<Options>,
    stage: u32,
    audio: Vec<f32>,
    notify: ThreadsafeFunction<Event, ()>,
}

#[napi]
pub struct TaskHandle(Cancellation);

#[napi]
impl TaskHandle {
    #[napi]
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

fn guarded<T>(
    state: &mut Option<T>,
    token: &Cancellation,
    work: impl FnOnce(&mut Option<T>) -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        token.run(|| {
            if !token.is_cancelled() {
                work(state)?;
            }
            if token.is_cancelled() {
                Err("decode cancelled".into())
            } else {
                Ok(())
            }
        })
    }))
    .unwrap_or_else(|_| Err("ft8rs decode panicked; receiver discarded".into()));
    if result.is_err() {
        *state = None;
    }
    result
}

impl Job {
    fn run(self, receiver: &mut Option<Receiver>) {
        let start = Instant::now();
        let notify = self.notify;
        let mut updates = None;
        let result = guarded(receiver, &self.token, |receiver| {
            Receiver::decode(
                receiver,
                self.start,
                self.stage,
                &self.audio,
                &self.token,
                |row| {
                    if self.token.is_cancelled() {
                        return Err("decode cancelled".into());
                    }
                    let event = Event {
                        message: Some(row),
                        confidence_updates: None,
                        processing_time_ms: None,
                    };
                    match notify.call(Ok(event), ThreadsafeFunctionCallMode::NonBlocking) {
                        Status::Ok => Ok(()),
                        _ => Err("Node callback unavailable".into()),
                    }
                },
            )?;
            if self.stage == 50 {
                updates = receiver.as_ref().and_then(Receiver::updates);
            }
            Ok(())
        });
        let done = result.map(|()| Event {
            message: None,
            confidence_updates: updates,
            processing_time_ms: Some(start.elapsed().as_secs_f64() * 1000.0),
        });
        notify.call(
            done.map_err(Error::from_reason),
            ThreadsafeFunctionCallMode::NonBlocking,
        );
    }
}

#[napi]
pub struct NativePool {
    lanes: Vec<mpsc::SyncSender<Job>>,
}

#[napi]
impl NativePool {
    #[napi(constructor)]
    pub fn new(threads: u32) -> Result<Self> {
        if !(1..=16).contains(&threads) {
            return Err(Error::from_reason("threads must be 1..16"));
        }
        let mut lanes = Vec::new();
        for id in 0..threads {
            let (tx, rx) = mpsc::sync_channel::<Job>(1);
            thread::Builder::new()
                .name(format!("ft8rs-node-{id}"))
                .stack_size(8 * 1024 * 1024)
                .spawn(move || {
                    let mut receiver = None;
                    for job in rx {
                        job.run(&mut receiver);
                    }
                })
                .map_err(|err| Error::from_reason(err.to_string()))?;
            lanes.push(tx);
        }
        Ok(Self { lanes })
    }

    #[napi]
    pub fn submit(
        &self,
        lane: u32,
        stage: u32,
        audio: Float32Array,
        start: Option<Options>,
        notify: ThreadsafeFunction<Event, ()>,
    ) -> Result<TaskHandle> {
        let tx = self
            .lanes
            .get(lane as usize)
            .ok_or_else(|| Error::from_reason("invalid lane"))?;
        if audio.is_empty() || audio.len() > 180_000 {
            return Err(Error::from_reason("expected 1..180000 PCM samples"));
        }
        let token = Cancellation::default();
        tx.try_send(Job {
            token: token.clone(),
            start,
            stage,
            audio: audio.to_vec(),
            notify,
        })
        .map_err(|err| Error::from_reason(err.to_string()))?;
        Ok(TaskHandle(token))
    }

    #[napi]
    pub fn close(&mut self) {
        // Disconnect idle workers; never join from the JS thread.
        self.lanes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_drops_state_and_lane_accepts_next_job() {
        let mut state = Some(1);
        let token = Cancellation::default();
        let result = guarded(&mut state, &token, |_| panic!("injected decode failure"));
        assert!(result.unwrap_err().contains("panicked"));
        assert!(state.is_none());
        guarded(&mut state, &token, |s| {
            *s = Some(2);
            Ok(())
        })
        .unwrap();
        assert_eq!(state, Some(2));
    }
}
