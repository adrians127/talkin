//! One sample per successful poll. File I/O is explicit and off the session task.
use crate::Snapshot;
use anyhow::{ensure, Result};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

const LIMIT: usize = 900;

#[derive(Clone, Default)]
pub struct Trial {
    history: Arc<Mutex<History>>,
}

#[derive(Clone, Default)]
struct History {
    evicted: u64,
    samples: VecDeque<Arc<Sample>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    elapsed_ms: u128,
    requested_ptime_ms: u16,
    muted: bool,
    sharing: bool,
    receiving: bool,
    metrics: Value,
}

impl Trial {
    pub(crate) fn len(&self) -> u32 {
        self.history.lock().unwrap().samples.len() as u32
    }

    // Only the allowlisted report from talkin-rtc belongs here. Never serialize
    // the whole UI snapshot, which includes the remote address and error text.
    pub(crate) fn record(
        &self,
        elapsed: Duration,
        ptime: u16,
        state: &Snapshot,
        mut metrics: Value,
    ) {
        // WebRTC can retain counters from a screen share after it has ended.
        if let Some(fields) = metrics.as_object_mut() {
            if !state.sharing {
                fields.remove("videoOut");
            }
            if !state.receiving {
                fields.remove("videoIn");
            }
        }
        let sample = Arc::new(Sample {
            elapsed_ms: elapsed.as_millis(),
            requested_ptime_ms: ptime,
            muted: state.muted,
            sharing: state.sharing,
            receiving: state.receiving,
            metrics,
        });
        let mut history = self.history.lock().unwrap();
        if history.samples.len() == LIMIT {
            history.samples.pop_front();
            history.evicted += 1;
        }
        history.samples.push_back(sample);
    }

    pub fn json(&self) -> Result<Vec<u8>> {
        // Release the shared queue before serializing on the export worker.
        let History { samples, evicted } = self.history.lock().unwrap().clone();
        ensure!(!samples.is_empty(), "No call statistics available yet");
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Report<'a> {
            version: u8,
            evicted_samples: u64,
            platform: &'static str,
            architecture: &'static str,
            samples: Vec<&'a Sample>,
        }
        Ok(serde_json::to_vec_pretty(&Report {
            version: 1,
            evicted_samples: evicted,
            platform: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            samples: samples.iter().map(Arc::as_ref).collect(),
        })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_omits_identity_and_inactive_video() {
        let trial = Trial::default();
        assert!(trial.json().is_err());
        let state = Snapshot {
            presenter: Some("192.168.10.1".into()),
            error: Some("private error".into()),
            receiving: true,
            ..Default::default()
        };
        trial.record(
            Duration::from_millis(1500),
            20,
            &state,
            json!({
                "videoOut":{"fps":60}, "videoIn":{"implementation":"VideoToolbox"}, "rttMs":2
            }),
        );
        let bytes = trial.json().unwrap();
        let data: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(data["evictedSamples"], 0);
        let row = &data["samples"][0];
        assert_eq!(row["elapsedMs"], 1500);
        assert_eq!(row["requestedPtimeMs"], 20);
        assert_eq!(row["metrics"]["videoIn"]["implementation"], "VideoToolbox");
        assert!(row["metrics"].get("videoOut").is_none());
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("192.168.") && !text.contains("private error"));
    }

    #[test]
    fn retains_only_the_most_recent_samples() {
        let trial = Trial::default();
        let state = Snapshot::default();
        for i in 0..=LIMIT {
            trial.record(Duration::from_secs(i as u64), 10, &state, json!({}));
        }
        let data: Value = serde_json::from_slice(&trial.json().unwrap()).unwrap();
        assert_eq!(data["evictedSamples"], 1);
        assert_eq!(data["samples"].as_array().unwrap().len(), LIMIT);
        assert_eq!(data["samples"][0]["elapsedMs"], 1000);
    }
}
