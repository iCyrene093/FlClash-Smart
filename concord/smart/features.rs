//! Slot order, units, hashes and categories follow vernesong/mihomo's
//! component/smart/lightgbm. Scaling is only applied to the inference copy.
use super::{model::Features, tables};
use std::net::IpAddr;

/// The most a client sends before it waits for the server, in MiB.
const OPENING: f64 = 64. / 1024.;

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Sample {
    pub inner: bool,
    /// A UDP association that sent a query and closed without any reply.
    pub unanswered: bool,
    pub asn_ip: Option<std::net::IpAddr>,
    pub rule_count: usize,
    pub loss: f64,
    pub window: Option<(u64, u64)>,
    pub raw_host: String,
    pub raw_geo: String,
    pub rule: String,
    pub peak: [f64; 2],
    pub host: String,
    pub ip: String,
    pub asn: String,
    pub country: String,
    pub port: u16,
    pub udp: bool,
    pub failed: bool,
    /// How long the opening may stay unanswered, see `Measured::patience`.
    #[serde(skip)]
    pub patience: Option<u64>,
    /// An answered TCP connection that was reset once idle or closed by its client.
    pub reset: bool,
    pub upload: f64,
    pub download: f64,
    pub minutes: f64,
    pub connect_ms: u64,
    pub latency_ms: u64,
    pub exit_country: String,
    pub exit_asn: String,
}

#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct History {
    pub success: u64,
    pub failure: u64,
    pub last: u64,
    // The model consumes the original, combined EMA. Deadlines only learn
    // from successful dials on the same transport. Old snapshots start cold.
    pub dial_ms: [u64; 2],
    pub connect_ms: u64,
    pub latency_ms: u64,
    pub upload: f64,
    pub download: f64,
    pub minutes: f64,
    pub up_max: f64,
    pub down_max: f64,
    pub sent: u64,
    pub retrans: u64,
    pub ema: f64,
    #[serde(skip)]
    pub loss_total: f64,
    pub weights: [f64; 2],
}
fn hash(s: &str, buckets: u32) -> f64 {
    if s.is_empty() {
        return 0.;
    }
    f64::from(
        s.bytes().fold(2166136261u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16777619)
        }) % buckets
            + 1,
    )
}
fn country(s: &str) -> i64 {
    if s.is_empty() {
        return 0;
    }
    tables::GEO.iter().find(|(key, _)| *key == s).map_or_else(
        || {
            1 + s
                .chars()
                .fold(0i64, |h, c| h.wrapping_mul(31).wrapping_add(c as i64))
                % 20
        },
        |(_, v)| i64::from(*v),
    )
}
fn asn(s: &str) -> u16 {
    let lower = s.to_lowercase();
    if let Some((_, v)) = tables::ASN.iter().find(|(key, _)| lower.contains(key)) {
        return *v;
    }
    match lower
        .strip_prefix("as")
        .unwrap_or(&lower)
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|n| n.parse::<u64>().ok())
    {
        None => 0,
        Some(0..=999) => 1,
        Some(1000..=9999) => 2,
        Some(10000..=49999) => 3,
        Some(50000..=149999) => 4,
        _ => 5,
    }
}
fn address(host: &str, ip: &str) -> u16 {
    if host.is_empty() {
        return match ip.parse::<IpAddr>() {
            Err(_) => 0,
            Ok(ip) if ip.is_loopback() => 11,
            Ok(IpAddr::V4(v)) if v.is_private() => 10,
            Ok(IpAddr::V4(v)) if v.is_link_local() => 12,
            Ok(IpAddr::V4(v))
                if v.is_documentation()
                    || v.octets()[0] >= 240
                    || matches!(v.octets(), [100, 64..=127, _, _]) =>
            {
                13
            }
            Ok(IpAddr::V4(_)) => 14,
            Ok(IpAddr::V6(v)) if v.is_unique_local() => 10,
            Ok(IpAddr::V6(v)) if v.is_unicast_link_local() => 12,
            Ok(IpAddr::V6(v))
                if v.is_multicast() || matches!(v.segments(), [0x2001, 0xdb8, ..]) =>
            {
                13
            }
            _ => 15,
        };
    }
    if host.contains('[') || host.parse::<IpAddr>().is_ok() {
        return 1;
    }
    let lower = host.to_lowercase();
    if let Some((_, v)) = tables::DOMAINS.iter().find(|(key, _)| lower.contains(key)) {
        return *v;
    }
    let Some((stem, tld)) = lower.rsplit_once('.') else {
        return 0;
    };
    let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    match Some(tld) {
        Some("cn") => 110,
        Some("com") => 111,
        Some("net") => 112,
        Some("org") => 113,
        Some("gov") => 114,
        Some("edu") => 115,
        _ if !stem.bytes().next_back().is_some_and(valid)
            || tld.is_empty()
            || !tld.bytes().all(valid) =>
        {
            0
        }
        _ => match lower.matches('.').count() {
            0 => 0,
            1 => 3,
            _ => 2,
        },
    }
}
fn port(p: u16) -> u16 {
    if let Some((_, v)) = tables::PORTS.iter().find(|(n, _)| *n == p) {
        return *v;
    }
    if let Some((_, _, v)) = tables::RANGES
        .iter()
        .find(|(a, b, _)| (*a..=*b).contains(&p))
    {
        return *v;
    }
    match p {
        0..=1023 => 8,
        1024..=49151 => 9,
        _ => 10,
    }
}
fn connection(p: u16, a: u16, c: u16) -> u16 {
    match (p, a, c) {
        (_, 104, _) | (_, _, 7) => 7,
        (_, 103, _) | (_, _, 6) => 6,
        (_, 101 | 102, _) | (_, _, 1 | 2) => 3,
        (_, 100, _) => 2,
        (80 | 443, _, _) | (_, _, 103 | 106) => 1,
        (_, _, 112..=115) => 4,
        (20..=22 | 989 | 990, _, _) => 5,
        (10001..=64999, _, _) | (_, _, 3..=5) => 3,
        _ if tables::RANGES
            .iter()
            .any(|(min, max, _)| (*min..=*max).contains(&p)) =>
        {
            3
        }
        _ => 0,
    }
}
impl History {
    pub(super) fn protocol_weight(&self, udp: bool) -> f64 {
        let [tcp, datagram] = self.weights;
        if udp { datagram } else { tcp }
    }
    pub fn cumulative(&self) -> f64 {
        self.loss_total
    }
    fn ratio(&self) -> f64 {
        if self.sent == 0 {
            0.
        } else {
            (self.retrans as f64 / self.sent as f64).min(1.)
        }
    }
    // recordConnectionStats updates counters before inference, last and weights afterwards.
    pub fn observe(&mut self, s: &Sample) {
        let count = if s.failed {
            &mut self.failure
        } else {
            &mut self.success
        };
        const HALF: u64 = i64::MAX as u64 / 2;
        *count = if *count >= HALF { HALF / 2 } else { *count + 1 };
        let [tcp, udp] = &mut self.dial_ms;
        for (old, new) in [
            (
                if s.udp { udp } else { tcp },
                if s.failed { 0 } else { s.connect_ms },
            ),
            (&mut self.connect_ms, s.connect_ms),
            (&mut self.latency_ms, s.latency_ms),
        ] {
            if new > 0 {
                *old = if *old > 0 {
                    ((*old as u128 * 2 + new as u128 * 4) / 6) as u64
                } else {
                    new
                };
            }
        }
        if s.minutes > 0. {
            self.minutes = if self.minutes > 0. {
                (self.minutes + s.minutes) / 2.
            } else {
                s.minutes
            };
        }
        for (old, new) in [
            (&mut self.upload, s.upload),
            (&mut self.download, s.download),
        ] {
            *old += new;
            if *old > 1125899906842624. {
                *old = 562949953421312.;
            }
        }
        self.up_max = self.up_max.max(s.peak[0]);
        self.down_max = self.down_max.max(s.peak[1]);
        if let Some((sent, retrans)) = s.window {
            for (i, value) in [sent, retrans].into_iter().enumerate() {
                let old = if i == 0 {
                    &mut self.sent
                } else {
                    &mut self.retrans
                };
                if old.saturating_add(value) > HALF {
                    self.sent /= 2;
                    self.retrans /= 2;
                } else {
                    *old += value;
                }
            }
            self.ema = super::ranking::ema(self.ema, s.loss);
        }
        self.loss_total = self.ratio();
    }
    pub fn features(&self, s: &Sample, now: u64) -> Features {
        let age = if self.last == 0 {
            0.
        } else {
            now.saturating_sub(self.last) as f64
        };
        let (up, down) = (s.upload, s.download);
        let [ur, dr] = s.peak;
        let a = address(&s.host, &s.ip);
        let p = port(s.port);
        let ratio = if up <= 0. || down <= 0. {
            0.
        } else if up > down {
            down / up
        } else if down > 0. {
            -up / down
        } else {
            0.
        };
        let density = if s.minutes > 0. {
            ((up + down) / s.minutes).ln_1p()
        } else {
            0.
        };
        [
            self.success as f64,
            self.failure as f64,
            (self.connect_ms as f64).ln_1p(),
            (self.latency_ms as f64).ln_1p(),
            up.ln_1p(),
            self.upload.ln_1p(),
            ur.ln_1p(),
            self.up_max.ln_1p(),
            down.ln_1p(),
            self.download.ln_1p(),
            dr.ln_1p(),
            self.down_max.ln_1p(),
            s.minutes.ln_1p(),
            self.minutes.ln_1p(),
            age.ln_1p(),
            f64::from(s.udp),
            f64::from(!s.udp),
            s.loss,
            self.cumulative(),
            f64::from(asn(&s.asn)),
            country(&s.country) as f64,
            f64::from(a),
            f64::from(p),
            ratio,
            density,
            f64::from(connection(s.port, a, p)),
            hash(&s.asn, 500),
            hash(&s.host, 1000),
            hash(&s.ip, 10000),
            hash(&s.country, 200),
            country(&s.exit_country.to_uppercase()) as f64,
            hash(&s.exit_asn, 500),
        ]
    }
}

impl Sample {
    /// Whether a connection that ended without an error should have had a reply by then. Port 443
    /// speaks TLS, where the server always answers. A bare address gets the same patience. On any
    /// other port the opening has to be one that a server answers, and not a body still on its way.
    pub fn unserved(&self, remote_closed: bool) -> bool {
        let waited = self.minutes * 60000.;
        let asked = self
            .patience
            .is_some_and(|ms| (remote_closed || waited > ms as f64) && self.upload <= OPENING);
        !self.udp
            && self.upload > 0.
            && self.download == 0.
            && (asked
                || self.port == 443 && remote_closed
                || waited > 4000. && (self.port == 443 || self.raw_host.is_empty()))
    }
    pub fn eligible(&self) -> bool {
        !self.udp
            && !self.inner
            && !self.raw_host.is_empty()
            && self.port == 443
            && self.download < 0.03
    }
}
