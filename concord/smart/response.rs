// SPDX-License-Identifier: GPL-3.0-or-later
//! vernesong/mihomo component/smart/response.go and exit.go.
use concord_download::{FetchError, FetchErrorKind, FetchHead};
use std::{collections::HashMap, sync::Arc, time::UNIX_EPOCH};
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Action {
    Ignore,
    Reachable,
    Record,
}
#[derive(Debug, Copy, Clone)]
pub struct Verdict {
    pub action: Action,
    pub reason: &'static str,
    pub ttl: std::time::Duration,
    pub control: bool,
    pub unproven: bool,
}
impl Verdict {
    pub fn regional(&self) -> bool {
        matches!(
            self.reason,
            "region unavailable" | "forbidden" | "origin error"
        )
    }
    fn refusal(&self) -> bool {
        self.regional()
            || matches!(
                self.reason,
                "unknown certificate authority" | "certificate hostname mismatch"
            )
    }
}
fn ignore(reason: &'static str) -> Verdict {
    Verdict {
        reason,
        action: Action::Ignore,
        ttl: std::time::Duration::ZERO,
        control: false,
        unproven: false,
    }
}
fn record(ttl: u64, reason: &'static str) -> Verdict {
    record_duration(std::time::Duration::from_secs(ttl), reason)
}
fn record_duration(ttl: std::time::Duration, reason: &'static str) -> Verdict {
    Verdict {
        action: Action::Record,
        ttl: ttl.clamp(
            std::time::Duration::from_secs(60),
            std::time::Duration::from_secs(1800),
        ),
        ..ignore(reason)
    }
}
#[cfg(test)]
pub fn classify(head: &FetchHead, body: &[u8], now: u64) -> Verdict {
    classify_at(head, body, std::time::Duration::from_secs(now))
}
pub fn classify_at(head: &FetchHead, body: &[u8], now: std::time::Duration) -> Verdict {
    let get = |key: &str| head.header(key).unwrap_or("").trim();
    if get("cf-mitigated").eq_ignore_ascii_case("challenge")
        || matches!(
            get("x-amzn-waf-action").to_ascii_lowercase().as_str(),
            "challenge" | "captcha"
        )
    {
        return record(600, "challenge");
    }
    let retry = get("retry-after");
    let after = retry
        .parse::<i64>()
        .ok()
        .filter(|v| *v > 0)
        .map(|v| std::time::Duration::from_secs(v as u64))
        .or_else(|| {
            httpdate::parse_http_date(retry)
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .checked_sub(now)
                .filter(|v| !v.is_zero())
        });
    let ttl = after
        .or_else(|| {
            u64::try_from(get("x-ratelimit-reset").parse::<i64>().ok()?)
                .ok()?
                .checked_sub(now.as_secs())
                .filter(|&v| v > 0)
                .map(std::time::Duration::from_secs)
        })
        .unwrap_or(std::time::Duration::from_secs(600));
    let exhausted = get("x-ratelimit-remaining") == "0";
    if head.status == 429 || head.status == 403 && (after.is_some() || exhausted) {
        return record_duration(ttl, "rate limited");
    }
    if head.status == 200 && exhausted {
        return record_duration(ttl, "quota exhausted");
    }
    let text = String::from_utf8_lossy(body)
        .to_lowercase()
        .replace('_', " ");
    if contains(&text, PHRASES) {
        return record(1800, "region unavailable");
    }
    match head.status {
        403 => record(600, "forbidden"),
        451 => record(1800, "unavailable for legal reasons"),
        421 => ignore("misdirected request"),
        300..=399 => {
            let s = get("location").to_lowercase();
            if contains(&s, LOCATIONS) || contains(&s, GEOGRAPHY) && contains(&s, DENIAL) {
                record(1800, "region unavailable")
            } else {
                ignore("redirect")
            }
        }
        405 | 501 => ignore("method not allowed"),
        500.. if after.is_some() => record_duration(ttl, "overloaded"),
        500..
            if contains(
                &String::from_utf8_lossy(body),
                &["cf-error-details", "cf-error-overview", "cf.errors.css"],
            ) =>
        {
            record(300, "edge error")
        }
        500.. => record(300, "origin error"),
        200.. => Verdict {
            action: Action::Reachable,
            control: head.status < 300,
            ..ignore("answered")
        },
        _ => ignore("unknown status"),
    }
}
fn contains(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}
pub fn error(e: &FetchError) -> Verdict {
    if matches!(e.kind, FetchErrorKind::Timeout) {
        return record(300, "probe timed out");
    }
    if matches!(e.kind, FetchErrorKind::Tls) {
        let msg = e.to_string().to_lowercase();
        if contains(
            &msg,
            &["notvalidforname", "hostname mismatch", "not valid for"],
        ) {
            return record(600, "certificate hostname mismatch");
        }
        if contains(&msg, &["unknownissuer", "unknown authority", "unknown ca"]) {
            return record(600, "unknown certificate authority");
        }
    }
    Verdict {
        unproven: true,
        ..ignore("probe failed")
    }
}
const LIMIT: usize = 4096;
#[derive(Default)]
struct Node {
    at: u64,
    failed: u64,
    pending: Option<u64>,
    unproven: bool,
}
#[derive(Default)]
struct Hold {
    seen: HashMap<Arc<str>, u64>,
    updated: u64,
    until: u64,
    probation: bool,
}
#[derive(Default)]
pub struct Throttle {
    nodes: HashMap<(String, Arc<str>), Node>,
    windows: HashMap<String, (u64, u8)>,
    hosts: HashMap<String, Hold>,
}
impl Throttle {
    pub fn allow(&mut self, site: &str, node: &Arc<str>, now: u64) -> bool {
        let key = (site.to_owned(), node.clone());
        if let Some(n) = self.nodes.get(&key) {
            let gap = if n.failed > 0 && now.saturating_sub(n.failed) < 600 {
                30
            } else {
                120
            };
            if now.saturating_sub(n.at) < gap {
                return false;
            }
        } else if self.nodes.len() >= LIMIT {
            self.nodes.retain(|_, v| now.saturating_sub(v.at) <= 600);
            if self.nodes.len() >= LIMIT {
                return false;
            }
        }
        if self.windows.len() >= LIMIT {
            self.windows.retain(|_, v| now.saturating_sub(v.0) < 60);
            if self.windows.len() >= LIMIT && !self.windows.contains_key(site) {
                return false;
            }
        }
        let w = self.windows.entry(site.into()).or_default();
        if now.saturating_sub(w.0) >= 60 {
            *w = (now, 0)
        }
        if w.1 >= 6 {
            return false;
        }
        w.1 += 1;
        self.nodes.entry(key).or_default().at = now;
        true
    }
    pub fn pending(&mut self, site: &str, node: &Arc<str>, now: u64) {
        if let Some(n) = self.nodes.get_mut(&(site.into(), node.clone())) {
            n.pending = Some(now);
            n.unproven = false;
        }
    }
    pub fn finish(&mut self, site: &str, node: &Arc<str>, verdict: Verdict, now: u64) {
        if let Some(n) = self.nodes.get_mut(&(site.into(), node.clone())) {
            n.pending = None;
            n.unproven = verdict.unproven;
            if verdict.unproven || verdict.action == Action::Record {
                n.failed = now
            }
        }
    }
    pub fn stalled(&mut self, site: &str, node: &Arc<str>, now: u64) -> bool {
        self.nodes
            .get_mut(&(site.into(), node.clone()))
            .is_some_and(|n| {
                std::mem::take(&mut n.unproven)
                    || n.pending.is_some_and(|start| now.saturating_sub(start) > 2)
            })
    }
    pub fn held(&self, host: &str, now: u64) -> bool {
        self.hosts.get(host).is_some_and(|v| v.until > now)
    }
    pub fn backoff(&mut self, host: &str, node: &Arc<str>, v: Verdict, now: u64) -> bool {
        if v.action == Action::Reachable {
            self.hosts.remove(host);
            return false;
        }
        if host.is_empty() || node.is_empty() || !v.refusal() {
            return false;
        }
        if self.hosts.len() >= LIMIT && !self.hosts.contains_key(host) {
            self.hosts
                .retain(|_, h| now.saturating_sub(h.updated) <= 3600);
            if self.hosts.len() >= LIMIT {
                return false;
            }
        }
        let h = self.hosts.entry(host.into()).or_default();
        if h.until > now {
            return true;
        }
        h.updated = now;
        if !h.probation {
            h.seen.retain(|_, at| now.saturating_sub(*at) <= 3600);
            h.seen.insert(node.clone(), now);
            if h.seen.len() < 3 {
                return false;
            }
        }
        h.seen.clear();
        h.probation = !h.probation;
        h.until = now + 1800;
        true
    }
}
#[derive(Default)]
pub struct Bucket {
    last: Option<u64>,
    credit: u64,
}
impl Bucket {
    pub fn take(&mut self, ms: u64) -> bool {
        let elapsed = self.last.map_or(5000, |last| ms.saturating_sub(last));
        self.last = Some(ms);
        self.credit = self.credit.saturating_add(elapsed).min(5000);
        if self.credit < 500 {
            return false;
        }
        self.credit -= 500;
        true
    }
}
const LOCATIONS: &[&str] = &[
    "app-unavailable-in-region",
    "/welcome/unavailable",
    "unavailable-in-region",
    "region-unavailable",
    "not-available-in-your-region",
    "unsupported-region",
];
const GEOGRAPHY: &[&str] = &[
    "region",
    "country",
    "location",
    "geo-block",
    "geoblock",
    "geo-restrict",
    "georestrict",
];
const DENIAL: &[&str] = &[
    "unavailable",
    "not-available",
    "notavailable",
    "unsupported",
    "blocked",
    "restricted",
    "denied",
];
const PHRASES: &[&str] = &[
    "not available in your region",
    "not available in your country",
    "not available in your area",
    "not available in your location",
    "not available in your territory",
    "unavailable in your region",
    "unavailable in your country",
    "not available in this region",
    "not available in this country",
    "not available in the region",
    "unsupported country",
    "unsupported region",
    "region is not supported",
    "country is not supported",
    "not supported in your country",
    "not supported in your region",
    "blocked in your region",
    "blocked in your country",
    "geo-blocked",
    "geoblocked",
    "geo-restricted",
    "georestricted",
    "地区不可用",
    "所在地区不可用",
    "不支持您所在的",
    "您所在的地区",
    "お住まいの地域",
    "お住まいの国",
    "地域ではご利用",
];
