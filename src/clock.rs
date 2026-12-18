use std::sync::atomic::{AtomicI64, Ordering};

use anyhow::{anyhow, Result};
use chrono::Utc;
use reqwest::Client;
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::time::{sleep, Duration, Instant};

use crate::BYBIT_MAINNET_URL;

const MAX_SAMPLES: usize = 200;
/// Samples further off than this are network noise, not clock drift.
const MAX_SAMPLE_ABS_MS: i64 = 500;

/// Offset between the local clock and the exchange clock.
///
/// `adjust_ms` = local time - exchange time. It starts from the median of a
/// few /v5/market/time calls and is then refined with the exchange timestamp
/// that comes back with every order.
pub struct ServerClock {
    adjust_ms: AtomicI64,
    samples: Mutex<Vec<i64>>,
}

impl ServerClock {
    pub fn new(initial_adjust_ms: i64) -> Self {
        Self {
            adjust_ms: AtomicI64::new(initial_adjust_ms),
            samples: Mutex::new(Vec::new()),
        }
    }

    pub fn adjust_ms(&self) -> i64 {
        self.adjust_ms.load(Ordering::SeqCst)
    }

    pub fn server_to_local(&self, server_ts: i64) -> i64 {
        server_ts + self.adjust_ms()
    }

    pub fn local_to_server(&self, local_ts: i64) -> i64 {
        local_ts - self.adjust_ms()
    }

    /// Current exchange time in ms.
    pub fn server_now(&self) -> i64 {
        self.local_to_server(Utc::now().timestamp_millis())
    }

    /// Turns an exchange timestamp into a local `Instant` for `precise_sleep_until`.
    /// Timestamps in the past map to now.
    pub fn instant_at(&self, server_ts: i64) -> Instant {
        let now_local = Utc::now().timestamp_millis();
        let now_instant = Instant::now();
        let target_local = self.server_to_local(server_ts);
        if target_local > now_local {
            now_instant + Duration::from_millis((target_local - now_local) as u64)
        } else {
            now_instant
        }
    }

    /// First estimate: median skew of 12 /v5/market/time calls, 100 ms apart.
    pub async fn calibrate(&self, client: &Client) -> Result<i64> {
        const NUM_SAMPLES: usize = 12;
        let mut skews = Vec::with_capacity(NUM_SAMPLES);

        for i in 0..NUM_SAMPLES {
            let local_before = Utc::now().timestamp_millis();
            let text = client
                .get(format!("{BYBIT_MAINNET_URL}/v5/market/time"))
                .send()
                .await?
                .text()
                .await?;
            let v: Value = serde_json::from_str(&text)?;
            let server_ts = extract_server_time(&v)
                .ok_or_else(|| anyhow!("could not parse server time: {text}"))?;
            skews.push(server_ts - local_before);

            if i < NUM_SAMPLES - 1 {
                sleep(Duration::from_millis(100)).await;
            }
        }

        skews.sort_unstable();
        let adjust = -skews[NUM_SAMPLES / 2];
        self.adjust_ms.store(adjust, Ordering::SeqCst);
        Ok(adjust)
    }

    /// Adds one sample (exchange timestamp - local send time) and re-estimates:
    /// the median once there are 3 or more samples, the mean before that.
    pub async fn add_sample(&self, sample: i64) {
        if sample.abs() >= MAX_SAMPLE_ABS_MS {
            return;
        }

        let mut samples = self.samples.lock().await;
        samples.push(sample);
        if samples.len() > MAX_SAMPLES {
            samples.remove(0);
        }

        let adjust = if samples.len() >= 3 {
            let mut sorted = samples.clone();
            sorted.sort_unstable();
            -sorted[sorted.len() / 2]
        } else {
            let sum: i64 = samples.iter().sum();
            -((sum as f64 / samples.len() as f64).round() as i64)
        };
        self.adjust_ms.store(adjust, Ordering::SeqCst);
    }
}

/// Exchange time in ms from a Bybit response (several formats are in use).
pub fn extract_server_time(v: &Value) -> Option<i64> {
    if let Some(ts) = v.pointer("/result/timeNano").and_then(Value::as_str) {
        return ts.parse::<i64>().ok().map(|n| n / 1_000_000);
    }
    if let Some(ts) = v.pointer("/result/timeSecond").and_then(Value::as_i64) {
        return Some(ts * 1000);
    }
    if let Some(ts) = v.pointer("/result/time").and_then(Value::as_i64) {
        return Some(ts);
    }
    if let Some(ts) = v.get("timeNow").and_then(Value::as_str) {
        return ts.parse::<i64>().ok();
    }
    v.get("time").and_then(Value::as_i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_nanoseconds_first() {
        let v = json!({"result": {"timeSecond": "1700000000", "timeNano": "1700000000123456789"}, "time": 1700000000125i64});
        assert_eq!(extract_server_time(&v), Some(1700000000123));
    }

    #[test]
    fn falls_back_to_top_level_time() {
        let v = json!({"retCode": 0, "result": {}, "time": 1700000000125i64});
        assert_eq!(extract_server_time(&v), Some(1700000000125));
    }

    #[tokio::test]
    async fn median_ignores_outliers() {
        let clock = ServerClock::new(0);
        for s in [12, 10, 11, 900, 13] {
            clock.add_sample(s).await;
        }
        // 900 is dropped, median of [10, 11, 12, 13] by index = 12
        assert_eq!(clock.adjust_ms(), -12);
        assert_eq!(clock.server_to_local(1_000), 988);
        assert_eq!(clock.local_to_server(988), 1_000);
    }
}
