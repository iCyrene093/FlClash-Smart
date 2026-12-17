//! Slot order, units, hashes and categories follow vernesong/mihomo's
//! component/smart/lightgbm. Scaling is only applied to the inference copy.
use super::{model::Features, tables};
use std::net::IpAddr;

#[derive(Default)]
pub struct Sample {
    pub peak: [f64; 2],
    pub host: String,
    pub ip: String,
    pub asn: String,
    pub country: String,
    pub port: u16,
    pub udp: bool,
    pub failed: bool,
    pub upload: f64,
    pub download: f64,
    pub minutes: f64,
    pub connect_ms: f64,
    pub latency_ms: f64,
    pub exit_country: String,
    pub exit_asn: String,
}

#[derive(Default, Clone)]
pub struct History {
    pub success: u64,
    pub failure: u64,
    pub last: u64,
    upload: f64,
    download: f64,
    minutes: f64,
    up_max: f64,
    down_max: f64,
    pub weight: Option<f64>,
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
fn country(s: &str) -> u16 {
    if s.is_empty() {
        return 0;
    }
    tables::GEO.iter().find(|(key, _)| *key == s).map_or_else(
        || 1 + s.bytes().fold(0u16, |h, c| (h * 31 + u16::from(c)) % 20),
        |(_, v)| *v,
    )
}
fn asn(s: &str) -> u16 {
    let lower = s.to_lowercase();
    if let Some((_, v)) = tables::ASN.iter().find(|(key, _)| lower.contains(key)) {
        return *v;
    }
    match lower
        .trim_start_matches("as")
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|n| n.parse::<u32>().ok())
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
    match lower.rsplit('.').next() {
        Some("cn") => 110,
        Some("com") => 111,
        Some("net") => 112,
        Some("org") => 113,
        Some("gov") => 114,
        Some("edu") => 115,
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
        _ => 0,
    }
}
impl History {
    pub fn observe(&mut self, s: &Sample, now: u64) -> Features {
        let age = if self.last > 0 {
            now.saturating_sub(self.last)
        } else {
            0
        };
        self.last = now;
        if s.failed {
            self.failure += 1;
        } else {
            self.success += 1;
        }
        let (up, down) = (s.upload, s.download);
        let seconds = (s.minutes * 60.).max(0.001);
        let ur = s.peak[0].max(up * 1024. / seconds);
        let dr = s.peak[1].max(down * 1024. / seconds);
        self.up_max = self.up_max.max(ur);
        self.down_max = self.down_max.max(dr);
        self.upload += up;
        self.download += down;
        self.minutes += s.minutes;
        let a = address(&s.host, &s.ip);
        let p = port(s.port);
        let ratio = if up > down {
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
        // Concord's portable relay exposes failed flows, not TCP retransmission counters.
        let loss = self.failure as f64 / (self.success + self.failure) as f64;
        [
            self.success as f64,
            self.failure as f64,
            s.connect_ms.ln_1p(),
            s.latency_ms.ln_1p(),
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
            (age as f64).ln_1p(),
            f64::from(s.udp),
            f64::from(!s.udp),
            f64::from(s.failed),
            loss,
            f64::from(asn(&s.asn)),
            f64::from(country(&s.country)),
            f64::from(a),
            f64::from(p),
            ratio,
            density,
            f64::from(connection(s.port, a, p)),
            hash(&s.asn, 500),
            hash(&s.host, 1000),
            hash(&s.ip, 10000),
            hash(&s.country, 200),
            f64::from(country(&s.exit_country)),
            hash(&s.exit_asn, 500),
        ]
    }
}
