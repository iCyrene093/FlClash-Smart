// SPDX-License-Identifier: GPL-3.0-or-later
//! Native port of iCyrene093/GoKernelSmart component/smart/weight.go (8bd57989).
use super::features::{History, Sample};

pub const ALLOWED: f64 = 0.4;

pub fn decay(last: u64, now: u64, floor: f64) -> f64 {
    let hours = now.saturating_sub(last / 3600 * 3600) as f64 / 3600.;
    let d = if hours <= 24. {
        1.
    } else if hours <= 72. {
        1. - (hours - 24.) / 48. * 0.2
    } else if hours <= 168. {
        0.8 - (hours - 72.) / 96. * 0.3
    } else if hours <= 720. {
        0.5 - (hours - 168.) / 552. * 0.2
    } else {
        0.1
    };
    d.max(floor)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Web,
    Interactive,
    Streaming,
    Transfer,
}

pub fn scene(s: &Sample, latency: f64) -> Scene {
    let (u, d, m) = (s.upload, s.download, s.minutes);
    let [a, b] = s.peak;
    let total = (u + d) / m;
    if m > 3.
        && ((s.udp
            && latency < 150.
            && u > 0.2
            && d > 0.2
            && a > 200.
            && b > 200.
            && total > 0.1
            && total < 10.)
            || (!s.udp
                && latency < 250.
                && u > 0.1
                && d > 0.1
                && u < 150.
                && d < 150.
                && u / d > 0.2
                && u / d < 5.
                && a > 150.
                && b > 150.
                && total > 0.05
                && total < 15.))
    {
        Scene::Interactive
    } else if (u > 100. || d > 100. || a > 5000.) && m > 0.5 && total > 5. {
        Scene::Transfer
    } else if m > 1.
        && d / u > 3.
        && ((d > 60. && b > 2000. && b / a > 4. && d / m > 5.)
            || (d > 15. && b > 1000. && b / a > 3. && d / m > 2.))
    {
        Scene::Streaming
    } else {
        Scene::Web
    }
}

fn traffic(mb: f64, rate: f64, m: f64, peak: f64, history: f64, duration: f64) -> f64 {
    if mb <= 0. || m <= 0. {
        return 0.;
    }
    let (base, slope, start) = if mb < 0.005 {
        (0.10, 0.05, 0.001)
    } else if mb < 0.01 {
        (0.18, 0.08, 0.005)
    } else if mb < 0.05 {
        (0.35, 0.10, 0.01)
    } else if mb < 0.1 {
        (0.53, 0.15, 0.05)
    } else if mb < 0.5 {
        (0.72, 0.18, 0.1)
    } else if mb < 1. {
        (0.98, 0.15, 0.5)
    } else if mb < 5. {
        (1.18, 0.10, 1.)
    } else if mb < 20. {
        (1.32, 0.08, 5.)
    } else if mb < 100. {
        (1.45, 0.06, 20.)
    } else if mb < 500. {
        (1.56, 0.05, 100.)
    } else if mb < 3000. {
        (1.66, 0.04, 500.)
    } else {
        (1.74, 0.02, 3000.)
    };
    let base = base + slope * (mb / start).log10();
    let bonus = if rate < 20. {
        1. + 0.05 * (rate / 20.)
    } else if rate < 100. {
        1.05 + 0.05 * ((rate - 20.) / 80.)
    } else if rate < 500. {
        1.10 + 0.05 * ((rate - 100.) / 400.)
    } else if rate < 2000. {
        1.15 + 0.05 * ((rate - 500.) / 1500.)
    } else if rate < 5000. {
        1.20 + 0.04 * ((rate - 2000.) / 3000.)
    } else if rate < 20000. {
        1.24 + 0.04 * ((rate - 5000.) / 15000.)
    } else if rate < 100000. {
        (1.28 + 0.03 * (rate / 20000.).log10()).min(1.32)
    } else {
        (1.32 + 0.02 * (rate / 100000.).log10()).min(1.36)
    };
    let speed = mb * 1024. / (m * 60.).max(1.);
    let accel = if speed > 0. && rate / speed > 2. {
        1. + (0.02 * (rate / speed - 2.)).min(0.12)
    } else {
        1.
    };
    let mut combined = bonus * accel;
    if peak > 0. {
        let r = rate / peak;
        combined *= if r < 0.5 {
            0.6 + 0.4 * r
        } else if r < 0.9 {
            0.85 + 0.15 * r
        } else if r > 1.2 {
            1. + (0.02 * (r - 1.2)).min(0.05)
        } else {
            1.
        };
        let low = if history > 0. && duration > 0. {
            0.3 * (history * 1024. / (duration * 60.).max(1.))
        } else {
            10.
        };
        if r < 0.1 && speed < low {
            combined *= 1. - 0.5 * ((duration / m - 1.) / 4.).clamp(0., 1.);
        }
    }
    let per_min = mb / m.max(1.);
    let connection = if m <= 1. {
        1. + 0.06 * (per_min / 25.).min(1.)
    } else if per_min > 5. {
        1. + 0.05 * ((per_min - 5.) / 80.).min(1.)
    } else {
        1.
    };
    (base * combined.min(1.25) * connection).min(1.25)
}

pub fn traditional(h: &History, s: &Sample, now: u64, priority: f64) -> f64 {
    if h.success.saturating_add(h.failure) < 2 {
        return 0.;
    }
    let kind = scene(s, h.latency_ms as f64);
    let [
        mut success,
        mut connect,
        mut latency,
        volume,
        duration,
        quality,
        loss,
        floor,
    ]: [f64; 8] = match kind {
        Scene::Web => [0.5, 0.1, 0.4, 0.8, 0.6, 1., 0.3, 0.2],
        Scene::Interactive => [0.6, 0.1, 0.3, 1.2, 1., 1.3, 0.5, 0.3],
        Scene::Streaming => [0.5, 0.2, 0.3, 1.5, 0.8, 1.2, 0.8, 0.2],
        Scene::Transfer => [0.5, 0.2, 0.3, 1.8, 0.7, 0.9, 1., 0.1],
    };
    let age = if h.last > 0 {
        decay(h.last, now, floor)
    } else {
        1.
    };
    let mut ok = h.success as f64 * age;
    let mut bad = h.failure as f64 * age;
    if ok + bad < 1. {
        ok = ok.max(0.5);
        bad = bad.max(0.5);
    }
    let ratio = ok / (ok + bad);
    let time = |ms: u64| {
        if ms != 0 {
            ms as f64
        } else if s.failed {
            2000.
        } else {
            1.
        }
    };
    let ct = time(h.connect_ms);
    let lt = time(h.latency_ms);
    let speed = |ms: f64| ((-ms / 1500.).exp() * age).clamp(0.3, 0.8);
    if s.udp {
        latency = (latency * 1.2).min(0.5);
        success = (success * 1.1).min(0.6);
        connect = 1. - success - latency;
    }
    let base = ratio * success + speed(ct) * connect + speed(lt) * latency;
    let m = s.minutes;
    let up = traffic(s.upload, s.peak[0], m, h.up_max, h.upload, h.minutes);
    let down = traffic(s.download, s.peak[1], m, h.down_max, h.download, h.minutes);
    let traffic = match kind {
        Scene::Streaming => up * 0.2 + down * 0.8,
        Scene::Transfer if s.upload > s.download * 2. => up * 0.7 + down * 0.3,
        _ => up * 0.4 + down * 0.6,
    };
    let span = if m <= 0. {
        0.1
    } else if m <= 1. {
        (0.1 + m.ln_1p() * 0.08).min(0.3)
    } else if m > 10. {
        (0.2 + m.ln_1p() * 0.1).min(0.5)
    } else {
        (0.15 + m.ln_1p() * 0.09).min(0.4)
    };
    let mut bonus: f64 = 0.;
    if lt < 100. {
        bonus += 0.1;
    }
    if ct < 10. {
        bonus += 0.1;
    }
    if matches!(kind, Scene::Streaming | Scene::Transfer) && s.download > 20. {
        bonus += 0.1;
    }
    if kind == Scene::Interactive && lt < 100. && ratio > 0.9 {
        bonus += 0.1;
    }
    let penalty = |x: f64, k: f64| if x > 0. { 1. - (-x * k).exp() } else { 0. };
    let current = penalty(s.loss, 10.);
    let cumul = penalty(h.cumulative(), 50.);
    let ema = penalty(h.ema, 50.);
    let trust = (cumul * 5.).min(1.);
    let improvement = if ema > 0. && ema < cumul {
        ema / cumul
    } else {
        1.
    };
    let lost = trust * current.max(cumul) * improvement + (1. - trust) * current * 0.3;
    base * (1. + traffic * volume + span * duration + bonus.min(0.3) * quality - lost * loss)
        * priority
}
