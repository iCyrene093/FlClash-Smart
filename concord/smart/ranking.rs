// SPDX-License-Identifier: GPL-3.0-or-later
//! vernesong/mihomo stats.go and outboundgroup/smart.go.
use super::{
    features::{History, Sample},
    model::{Features, Model},
    weight::{self, ALLOWED},
};
use std::sync::Arc;

pub fn timeout_ms(t: u64) -> u64 {
    if t == 0 {
        5000
    } else {
        t.saturating_mul(5).min(5000)
    }
}
pub fn ema(old: f64, new: f64) -> f64 {
    if old > 0. {
        (old * 2. + new * 4.) / 6.
    } else {
        new
    }
}

pub fn score(
    h: &History,
    s: &Sample,
    now: u64,
    priority: f64,
    model: Option<&Model>,
    features: Option<&Features>,
) -> (f64, bool) {
    if h.success.saturating_add(h.failure) < 2 {
        return (0., false);
    }
    if let (Some(m), Some(f)) = (model, features)
        && let Some(predicted) = m.predict(*f)
    {
        return (predicted * priority, true);
    }
    (weight::traditional(h, s, now, priority), false)
}

#[derive(Default, Copy, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Failure {
    #[serde(default)]
    pub code: u8,
    #[serde(default)]
    answers: u8,
    pub last: u64,
    errors: u32,
    strikes: u8,
    tier: u8,
    pub until: u64,
}
impl Failure {
    pub fn has_traffic_evidence(&self, now: u64) -> bool {
        matches!(self.code, 3..=6) && self.until > now
            || (self.errors > 0 || self.strikes > 0) && now.saturating_sub(self.last) <= 300
    }

    pub fn note(&mut self, code: u8, now: u64, udp: bool, max: u32) -> bool {
        self.record(code, now, udp, max, 0)
    }
    pub fn record(&mut self, code: u8, now: u64, udp: bool, max: u32, given: u64) -> bool {
        let gap = now.saturating_sub(self.last);
        if code == 0 {
            *self = Self::default();
            return false;
        }
        if self.code != 0
            && code > self.code
            && (self.until > now
                || self.answers > 0 && gap <= 14400
                || self.errors > 0 && gap <= 300)
        {
            return false;
        }
        if self.code != code && code != 5 {
            // A late error may start a new count, but must not shorten an
            // exclusion already in force for this member.
            let until = self.until;
            *self = Self::default();
            if code == 3 && until > now {
                self.until = until;
            }
        }
        if gap > 14400 {
            self.answers = 0;
        }

        if gap > 300 {
            self.errors = 0;
            self.strikes = 0;
        }
        if gap > 14400 {
            self.tier = 0;
        }
        let mut ttl = if udp { 180 } else { 86400 };
        match code {
            2 => {
                self.answers = self.answers.saturating_add(1);
                ttl = match self.answers {
                    1 => given,
                    2 => 900,
                    3 => 3600,
                    4 => 14400,
                    _ => 86400,
                };
            }
            3 => {
                self.code = 3;
                self.errors = self.errors.saturating_add(1);
                self.last = now;
                if self.errors < max {
                    return false;
                }
                self.errors = 0;
            }
            4 => {}
            5 => {
                self.strikes = self.strikes.saturating_add(1);
                self.last = now;
                if self.strikes < 2 || self.until > now {
                    return false;
                }
                self.strikes = 0;
                self.tier = self.tier.saturating_add(1);
                if !udp {
                    ttl = match self.tier {
                        1 => 900,
                        2 => 3600,
                        3 => 14400,
                        _ => 86400,
                    }
                }
            }
            6 => ttl = 120,
            _ => return false,
        }
        self.last = now;
        self.code = code;
        self.until = now.saturating_add(ttl);
        matches!(code, 3 | 5)
    }
}
pub fn quality(s: &Sample, h: &History, w: f64) -> u8 {
    if w > 0. && w < ALLOWED {
        4
    } else if s.failed {
        3
    } else if !s.udp
        && s.minutes * 60000. > 4000.
        && s.upload > 0.
        && s.download == 0.
        && (s.port == 443 || s.raw_host.is_empty())
    {
        6
    } else if s.window.is_some() && (s.loss >= 0.1 || (s.loss >= 0.05 && h.ema >= 0.05)) {
        5
    } else {
        0
    }
}

pub struct Entry {
    pub name: Arc<str>,
    pub weight: f64,
    pub last: u64,
    pub factor: f64,
    /// The lowest weight a member that works can have.
    pub floor: f64,
    pub delay: u16,
    pub live: bool,
    pub udp: bool,
    pub excluded: bool,
    pub deferred: bool,
    pub blocked: bool,
}
/// `ALLOWED` for a member whose score carries `factor`. A factor below one only puts the member
/// further back and must not make it look broken.
pub fn floor(factor: f64) -> f64 {
    ALLOWED * factor.min(1.)
}
impl Entry {
    pub fn decayed(&self, now: u64) -> f64 {
        self.weight * weight::decay(self.last, now, 0.4)
    }
}
pub fn historical(nodes: &[Entry], now: u64) -> Vec<(usize, f64)> {
    let mut ranked: Vec<_> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.weight > 0.)
        .map(|(i, n)| (i, n.decayed(now)))
        .collect();
    ranked.sort_unstable_by(|(a, x), (b, y)| {
        y.total_cmp(x).then_with(|| {
            nodes
                .get(*a)
                .map(|n| &n.name)
                .cmp(&nodes.get(*b).map(|n| &n.name))
        })
    });
    ranked
}
// Do not add a probe delay, tolerance or a second priority factor to a learned score.
pub fn order(
    nodes: &[Entry],
    now: u64,
    udp: bool,
    tolerance: u16,
    pin: Option<&[Arc<str>]>,
) -> Vec<usize> {
    let allowed = |n: &Entry| n.live && (!udp || n.udp) && !n.excluded && !n.deferred && !n.blocked;
    let mut out = Vec::with_capacity(nodes.len().min(10));
    if let Some(names) = pin {
        let index: std::collections::HashMap<_, _> = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| allowed(n))
            .map(|(i, n)| (&n.name, i))
            .collect();
        out.extend(
            names
                .iter()
                .filter_map(|name| index.get(name).copied())
                .take(10),
        );
        if !out.is_empty() {
            return out;
        }
    } else {
        for (i, w) in historical(nodes, now) {
            if nodes.get(i).is_some_and(|n| w >= n.floor && allowed(n)) {
                out.push(i);
            }
            if out.len() == 10 {
                return out;
            }
        }
    }
    let less = |i: usize, j: usize| {
        let Some((a, b)) = nodes.get(i).zip(nodes.get(j)) else {
            return false;
        };
        if a.deferred != b.deferred {
            !a.deferred
        } else if a.factor != b.factor {
            a.factor > b.factor
        } else if a.delay.abs_diff(b.delay) <= tolerance {
            i < j
        } else {
            a.delay < b.delay
        }
    };
    let mut cold: Vec<_> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| allowed(n) && pin.map_or(n.weight <= 0., |list| !list.contains(&n.name)))
        .map(|(i, _)| i)
        .collect();
    super::stable::stable(&mut cold, less);
    out.extend(cold.into_iter().take(10 - out.len()));
    if out.is_empty() {
        let mut all: Vec<_> = (0..nodes.len()).collect();
        super::stable::stable(&mut all, less);
        for stage in 0..3 {
            out.extend(
                all.iter()
                    .copied()
                    .filter(|&i| {
                        nodes.get(i).is_some_and(|n| {
                            // Fallback may relax health, never transport support.
                            !n.deferred
                                && (!udp || n.udp)
                                && match stage {
                                    0 => n.live && !n.excluded,
                                    1 => n.live,
                                    _ => true,
                                }
                        })
                    })
                    .take(10),
            );
            if !out.is_empty() {
                break;
            }
        }
    }
    out
}
pub fn mad(delays: &[f64]) -> (bool, bool, f64, u8) {
    let Some(&last) = delays.last() else {
        return (false, false, 0., 0);
    };
    let recent = 3.min(delays.len());
    let mut unstable = delays
        .iter()
        .rev()
        .take(recent)
        .filter(|&&d| d >= 65535.)
        .count()
        * 2
        > recent;
    let mut data: Vec<_> = delays.iter().copied().filter(|&x| x < 65535.).collect();
    if data.is_empty() {
        return (true, true, 0., 0);
    }
    if data.len() < 3 {
        return (last >= 65535., unstable, 0., 0);
    }
    fn median(xs: &mut [f64]) -> f64 {
        xs.sort_unstable_by(f64::total_cmp);
        (xs.get(xs.len() / 2).copied().unwrap_or_default()
            + xs.get((xs.len() - 1) / 2).copied().unwrap_or_default())
            / 2.
    }
    let center = median(&mut data);
    let mut deviations: Vec<_> = data.iter().map(|x| (x - center).abs()).collect();
    let spread = median(&mut deviations);
    let threshold = if spread == 0. {
        let mean = data.iter().sum::<f64>() / data.len() as f64;
        let variance =
            data.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / data.len() as f64;
        mean + 2. * variance.sqrt()
    } else {
        unstable |= center > 0. && 1.4826 * spread / center >= 0.6;
        let k = if data.len() < 10 { 3.5 } else { 2.5 };
        center + k * 1.4826 * spread
    };
    let anomaly = last >= 65535. || delays.iter().rev().take(2).all(|&x| x > threshold);
    let grade = if threshold <= 500. {
        1
    } else if threshold <= 1000. {
        2
    } else if threshold <= 2000. {
        3
    } else {
        4
    };
    (anomaly, unstable, threshold, grade)
}
