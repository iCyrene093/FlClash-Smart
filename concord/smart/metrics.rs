// SPDX-License-Identifier: GPL-3.0-or-later
//! See vernesong/mihomo tunnel/statistic/tracker.go, newBucketWindow(10,100).
use concord_common::sync::lock;
use std::{
    sync::{Mutex, OnceLock},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
#[derive(Default)]
pub struct Window {
    buckets: [(u64, u64); 10],
    last: Option<u64>,
    peak: u64,
}
impl Window {
    pub fn push(&mut self, ms: u64, bytes: u64) -> u64 {
        if bytes == 0 {
            return self.peak;
        }
        let slot = ms / 100;
        let Some(bucket) = self.buckets.get_mut((slot % 10) as usize) else {
            return self.peak;
        };
        if bucket.0 != slot {
            *bucket = (slot, 0);
        }
        bucket.1 = bucket.1.saturating_add(bytes);
        if self.last == Some(slot) {
            self.peak = self.peak.max(bucket.1.saturating_mul(10));
        } else {
            self.last = Some(slot);
            self.peak = self
                .buckets
                .iter()
                .filter(|(s, _)| s.saturating_mul(100) >= ms.saturating_sub(1000))
                .map(|(_, b)| b.saturating_mul(10))
                .max()
                .unwrap_or(0);
        }
        self.peak
    }
}
#[derive(Default, Clone, Copy)]
pub struct Measured {
    pub peak: [f64; 2],
    pub latency: u64,
    pub dial_ms: Option<u64>,
    pub window: Option<(u64, u64)>,
    /// Since the last downloaded byte, by the wall clock: a suspended device was idle too.
    pub idle_ms: Option<u64>,
    /// The client had closed its side before the connection failed.
    pub client_closed: bool,
    /// How long the server may take to answer what the client opened with, in milliseconds.
    /// `None` for a protocol that need not answer, or one that was not recognized.
    pub patience: Option<u64>,
}
pub struct Metrics {
    start: Instant,
    first: OnceLock<u64>,
    rates: [Mutex<Window>; 2],
}
impl Default for Metrics {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            first: OnceLock::new(),
            rates: Default::default(),
        }
    }
}
fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
impl Metrics {
    pub fn add(&self, download: bool, bytes: u64) {
        if bytes == 0 {
            return;
        }
        if download {
            self.first
                .get_or_init(|| self.start.elapsed().as_millis() as u64);
        }
        let [up, down] = &self.rates;
        lock(if download { down } else { up }).push(wall_ms(), bytes);
    }
    pub fn finish(&self, window: Option<(u64, u64)>) -> Measured {
        let [_, down] = &self.rates;
        let last = lock(down).last;
        Measured {
            peak: self.rates.each_ref().map(|w| lock(w).peak as f64 / 1024.),
            latency: self.first.get().copied().unwrap_or_default(),
            dial_ms: None,
            window,
            idle_ms: last.map(|slot| wall_ms().saturating_sub(slot.saturating_mul(100))),
            client_closed: false,
            patience: None,
        }
    }
}
